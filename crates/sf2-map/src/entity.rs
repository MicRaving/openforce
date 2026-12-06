// SPDX-License-Identifier: GPL-3.0-or-later
//! The entity prefix and the positioned block that the walk chunks share.
//!
//! A chunk of the loader's walk (`docs/spec/SF2-MAP.md`, SF2-MAP-ENTITIES) is a run of entity
//! records. Each record opens with the category the entity factory `src: 0x0085DD20 [decomp]`
//! switches on — the switch is one lower than the category, which the shipped records pin down:
//! chunk `1007` carries category 1 and reaches the factory's `case 0` figure creator
//! `src: 0x0085D7E0 [decomp]`, chunk `1004` carries category 10 and reaches `case 9`, and chunk
//! `1021` carries category 21 and reaches `case 0x14` (`src: 0x0085D690 [decomp]` →
//! `src: 0x008BCEE0 [decomp]`). The factory asserts for `case 8`, `case 0xB` and `case 0xF`, so no
//! record carries category 9, 12 or 16.
//!
//! The base entity's constructor `src: 0x007EE000 [decomp]` then reads, on the map path (the
//! caller's mode argument is 1, file version 2):
//!
//! ```text
//! u32   category                     the factory's switch input, minus one
//! u32   word                         0 on every shipped record
//! u8    file version                 2; anything else hits
//!                                    `CGdEntity::CGdEntity: mapfile: wrong file version!`
//! u16   aspect count
//!       aspect: u16 type             `CGdAspectFactory::CreateFromStream` `src: 0x0085DF90 [decomp]`
//!               type 1               `CGdAspectNPCTag`, `src: 0x007F1680 [decomp]`: u8 version, a str
//!               type 13              `src: 0x0084DD60 [decomp]`: u8 version, a str
//!               type 6               `CGdAspectLoot`, `src: 0x00835E90 [decomp]`: u8 version 2, a
//!                                    u8 count, then that many 12-byte entries (`SF2-MAP.md` M17)
//!               type 25              `CGdAspectRoam`, `src: 0x008C0210 [decomp]`: u8 version 1,
//!                                    two f32 (`SF2-MAP.md` M18)
//!               type 24              `CGdAspectMerchant`, `src: 0x008345E0 [decomp]`: u8 version 1,
//!                                    a u32, a f32, a u16 count, then that many 22-byte item
//!                                    slots (`SF2-MAP.md` M19)
//!               0, 2, 4, 5, 7…11,   the factory's empty cases: the type word and nothing else
//!               15…21, 26, 27
//! ```
//!
//! A class that derives from `CGdEntityPositioned` reads the positioned block after the aspects.
//! `src: 0x00816D90 [decomp]` reads it on its map path (the caller's mode argument is 1, block
//! version 9), which is the block every shipped walk record carries:
//!
//! ```text
//! u8    version                      9
//! f32   position x, y, z             object +0x19
//! f32   copy x, y, z                 object +0x1c; older map versions copy the position here
//! f32   rotation x, y, z             object +0x1f, +0x20, +0x21; version 1 computes it from a u16
//!                                    angle, the version-9 meaning is open (`SF2-MAP.md` M15)
//! ```
//!
//! A class that derives from `CGdEntity` directly does not read it: the player kit (chunk `1004`,
//! [`crate::PlayerKits`]) goes straight to its own fields after its single aspect.

/// The file version `src: 0x007EE000 [decomp]` accepts on the map path.
pub const ENTITY_FILE_VERSION: u8 = 2;

/// The positioned block's version on the map path — the one every shipped walk record carries.
pub const POSITIONED_VERSION: u8 = 9;

/// The aspect type that carries a name (`CGdAspectNPCTag`, `src: 0x007F1680 [decomp]`).
pub const ASPECT_TAG: u16 = 1;

/// The aspect type that also carries a name, read by `src: 0x0084DD60 [decomp]`.
pub const ASPECT_TEXT: u16 = 13;

/// The aspect version both named aspects carry.
pub const ASPECT_VERSION: u8 = 1;

/// The aspect type that carries a drop list (`CGdAspectLoot`, `src: 0x00835E90 [decomp]`).
pub const ASPECT_LOOT: u16 = 6;

/// The loot version every shipped record carries; the constructor's version 1 is not measured.
pub const LOOT_VERSION: u8 = 2;

/// One loot entry on the stream. The list element is 0x14 B in memory (`src: 0x00835AF0 [decomp]`),
/// so a stream entry does not copy the whole element.
pub const LOOT_ENTRY_BYTES: usize = 12;

/// The aspect type that carries a roam target (`CGdAspectRoam`, `src: 0x008C0210 [decomp]`).
pub const ASPECT_ROAM: u16 = 25;

/// The roam aspect's file version, the only one its constructor accepts on either path.
pub const ROAM_VERSION: u8 = 1;

/// The aspect type that carries a merchant's stock (`CGdAspectMerchant`, `src: 0x008345E0 [decomp]`).
pub const ASPECT_MERCHANT: u16 = 24;

/// The merchant version every shipped record carries.
pub const MERCHANT_VERSION: u8 = 1;

/// One merchant slot on the stream: `CResItemSlot::Load` (`src: 0x0071C4F0 [decomp]`) reads
/// 1 + 4 + 14 + 2 bytes per slot.
pub const MERCHANT_SLOT_BYTES: usize = 22;

/// The aspect type that carries a lever (`CGdAspectLever`, `src: 0x00832580 [decomp]`).
pub const ASPECT_LEVER: u16 = 3;

/// The lever version its constructor knows on either path.
pub const LEVER_VERSION: u8 = 1;

/// The words a lever stores after its flag byte.
pub const LEVER_WORDS: usize = 2;

/// The aspect type that spawns the first worker (`CGdAspectInitialWorkerSpwan`,
/// `src: 0x00853F40 [decomp]`).
pub const ASPECT_WORKER: u16 = 14;

/// The aspect type that carries a portal's target (`CGdAspectPortal`, `src: 0x007EEF50 [decomp]`).
pub const ASPECT_PORTAL: u16 = 22;

/// The portal versions its constructor accepts on the map path.
pub const PORTAL_VERSIONS: [u8; 2] = [1, 2];

/// The strings a portal stores: a map path, an area name and a portal name on every shipped record.
pub const PORTAL_NAMES: usize = 3;

/// The aspect type that carries a travel stone's target (`CGdAspectTravelStone`,
/// `src: 0x0082A110 [decomp]`).
pub const ASPECT_TRAVEL_STONE: u16 = 23;

/// The travel stone version its constructor accepts on the map path.
pub const TRAVEL_STONE_VERSION: u8 = 1;

/// The strings a travel stone stores, in stream order.
pub const TRAVEL_STONE_NAMES: usize = 3;

/// The aspect types whose map case in `src: 0x0085DF90 [decomp]` reads nothing but the type word.
pub const ASPECTS_WITHOUT_BODY: [u16; 18] = [
    0, 2, 4, 5, 7, 8, 9, 10, 11, 15, 16, 17, 18, 19, 20, 21, 26, 27,
];

/// More aspects than a record can carry (the shipped maximum is 11).
const MAX_ASPECTS: usize = 64;

/// A name longer than this is a corrupt length, not content.
const MAX_TEXT_BYTES: u32 = 4096;

/// One aspect of an entity record: its type and the body its map case reads.
#[derive(Debug, Clone, PartialEq)]
pub struct Aspect {
    kind: u16,
    body: AspectBody,
}

/// What an aspect carries after its type word.
#[derive(Debug, Clone, PartialEq)]
pub enum AspectBody {
    /// A type whose map case reads nothing but the type word ([`ASPECTS_WITHOUT_BODY`]).
    Empty,
    /// A name, from [`ASPECT_TAG`] or [`ASPECT_TEXT`].
    Text(String),
    /// [`ASPECT_LOOT`]'s drop list.
    Loot(Loot),
    /// [`ASPECT_ROAM`]'s target position.
    Roam(Roam),
    /// [`ASPECT_MERCHANT`]'s stock list.
    Merchant(Merchant),
    /// [`ASPECT_LEVER`]'s switch.
    Lever(Lever),
    /// [`ASPECT_WORKER`]'s first worker.
    Worker(Worker),
    /// [`ASPECT_PORTAL`]'s target.
    Portal(Portal),
    /// [`ASPECT_TRAVEL_STONE`]'s target.
    TravelStone(TravelStone),
}

impl Aspect {
    /// The aspect's type word, as the factory switches on it.
    #[must_use]
    pub fn kind(&self) -> u16 {
        self.kind
    }

    /// What the aspect carries after its type word.
    #[must_use]
    pub fn body(&self) -> &AspectBody {
        &self.body
    }

    /// The name the aspect carries — `Some` for [`ASPECT_TAG`] and [`ASPECT_TEXT`], `None` for any
    /// other type.
    #[must_use]
    pub fn text(&self) -> Option<&str> {
        match &self.body {
            AspectBody::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The drop list, for an [`ASPECT_LOOT`] aspect.
    #[must_use]
    pub fn loot(&self) -> Option<&Loot> {
        match &self.body {
            AspectBody::Loot(loot) => Some(loot),
            _ => None,
        }
    }

    /// The roam target, for an [`ASPECT_ROAM`] aspect.
    #[must_use]
    pub fn roam(&self) -> Option<&Roam> {
        match &self.body {
            AspectBody::Roam(roam) => Some(roam),
            _ => None,
        }
    }

    /// The stock list, for an [`ASPECT_MERCHANT`] aspect.
    #[must_use]
    pub fn merchant(&self) -> Option<&Merchant> {
        match &self.body {
            AspectBody::Merchant(merchant) => Some(merchant),
            _ => None,
        }
    }

    /// The switch, for an [`ASPECT_LEVER`] aspect.
    #[must_use]
    pub fn lever(&self) -> Option<&Lever> {
        match &self.body {
            AspectBody::Lever(lever) => Some(lever),
            _ => None,
        }
    }

    /// The first worker, for an [`ASPECT_WORKER`] aspect.
    #[must_use]
    pub fn worker(&self) -> Option<&Worker> {
        match &self.body {
            AspectBody::Worker(worker) => Some(worker),
            _ => None,
        }
    }

    /// The target, for an [`ASPECT_PORTAL`] aspect.
    #[must_use]
    pub fn portal(&self) -> Option<&Portal> {
        match &self.body {
            AspectBody::Portal(portal) => Some(portal),
            _ => None,
        }
    }

    /// The target, for an [`ASPECT_TRAVEL_STONE`] aspect.
    #[must_use]
    pub fn travel_stone(&self) -> Option<&TravelStone> {
        match &self.body {
            AspectBody::TravelStone(stone) => Some(stone),
            _ => None,
        }
    }
}

/// A `CGdAspectLoot` list: what an entity drops when it dies.
///
/// The shipped maps carry version 2 — a `u8` count and then that many [`LOOT_ENTRY_BYTES`]-byte
/// entries (`src: 0x00835E90 [decomp]`) — on 515 aspects of chunk `1007`. The constructor
/// reads each entry as five fields (`u8`, `u8`, `u32`, `u16`, `u32`), but no consumer names them
/// yet, so an entry stays the twelve bytes the map stores and its field layout is open
/// (`SF2-MAP.md` M17).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loot {
    version: u8,
    entries: Vec<LootEntry>,
}

impl Loot {
    /// The list's version: [`LOOT_VERSION`] on every shipped record.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The entries, in record order.
    #[must_use]
    pub fn entries(&self) -> &[LootEntry] {
        &self.entries
    }
}

/// One loot entry: the twelve bytes the map stores, unread field by field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LootEntry {
    bytes: [u8; LOOT_ENTRY_BYTES],
}

impl LootEntry {
    /// The entry's twelve bytes, as stored.
    #[must_use]
    pub fn bytes(&self) -> &[u8; LOOT_ENTRY_BYTES] {
        &self.bytes
    }
}

/// A `CGdAspectMerchant`: what a merchant sells, in the 72 aspects of chunk `1007` that carry it.
///
/// `src: 0x008345E0 [decomp]` reads version **1**, a `u32` that is 1 on every shipped aspect, a
/// `f32` that is 1.0 on 69 and 0.8 and 1.3 on the others, a `u16` count and then that many slots.
/// Neither the word nor the float has a named consumer yet (`SF2-MAP.md` M19).
#[derive(Debug, Clone, PartialEq)]
pub struct Merchant {
    version: u8,
    word: u32,
    factor: f32,
    slots: Vec<MerchantSlot>,
}

impl Merchant {
    /// The stock list's version: [`MERCHANT_VERSION`] on every shipped aspect.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The `u32` after the version: 1 on every shipped aspect; open.
    #[must_use]
    pub fn word(&self) -> u32 {
        self.word
    }

    /// The `f32` after the word: 1.0 on 69 aspects, 0.8 on one and 1.3 on two; open.
    #[must_use]
    pub fn factor(&self) -> f32 {
        self.factor
    }

    /// The slots, in record order (1,463 over the corpus).
    #[must_use]
    pub fn slots(&self) -> &[MerchantSlot] {
        &self.slots
    }
}

/// One merchant slot: the 22 bytes `CResItemSlot::Load` reads, whose first byte is the slot
/// version 1 on every shipped slot and whose remaining fields no consumer names yet (M19).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MerchantSlot {
    bytes: [u8; MERCHANT_SLOT_BYTES],
}

impl MerchantSlot {
    /// The slot's 22 bytes, as stored.
    #[must_use]
    pub fn bytes(&self) -> &[u8; MERCHANT_SLOT_BYTES] {
        &self.bytes
    }
}

/// A `CGdAspectRoam`: the two floats `src: 0x008C0210 [decomp]` reads after their version 1.
///
/// Over the 5,535 roam aspects of chunk `1007` they run 120…270, the map's own coordinate range,
/// so the pair is a position rather than a radius. Which axes they are, and what the figure does
/// with the point, is open (`SF2-MAP.md` M18).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Roam {
    version: u8,
    target: [f32; 2],
}

impl Roam {
    /// The aspect's version: [`ROAM_VERSION`].
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The two floats, in the order the record stores them.
    #[must_use]
    pub fn target(&self) -> [f32; 2] {
        self.target
    }
}

/// The entity prefix of one record: category, zero word, file version and the aspects.
#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    category: u32,
    word: u32,
    version: u8,
    aspects: Vec<Aspect>,
}

impl Entity {
    /// Read the prefix, leaving the cursor on the first byte of the class's own fields.
    ///
    /// `category` is the word the chunk's records must start with; every record of a chunk carries
    /// the same one.
    ///
    /// # Errors
    ///
    /// [`EntityError`] names the field that could not be read.
    pub fn read(cursor: &mut Cursor<'_>, category: u32) -> Result<Self, EntityError> {
        let at = cursor.at();
        let found = cursor.u32()?;
        if found != category {
            return Err(EntityError::Category {
                at,
                expected: category,
                found,
            });
        }
        let word = cursor.u32()?;
        let version = cursor.u8()?;
        if version != ENTITY_FILE_VERSION {
            return Err(EntityError::Version(version));
        }
        let count = cursor.u16()?;
        if usize::from(count) > MAX_ASPECTS {
            return Err(EntityError::AspectCount(count));
        }
        let mut aspects = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            aspects.push(cursor.aspect()?);
        }
        Ok(Self {
            category,
            word,
            version,
            aspects,
        })
    }

    /// The category every record of this run starts with.
    #[must_use]
    pub fn category(&self) -> u32 {
        self.category
    }

    /// The word after the category: 0 on every shipped record.
    #[must_use]
    pub fn word(&self) -> u32 {
        self.word
    }

    /// The entity file version: [`ENTITY_FILE_VERSION`] on every record this reader accepts.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The aspects, in record order.
    #[must_use]
    pub fn aspects(&self) -> &[Aspect] {
        &self.aspects
    }

    /// The name of the record's [`ASPECT_TAG`] aspect, when it carries one.
    #[must_use]
    pub fn tag(&self) -> Option<&str> {
        self.aspects
            .iter()
            .find(|aspect| aspect.kind == ASPECT_TAG)
            .and_then(Aspect::text)
    }
}

/// The block `src: 0x00816D90 [decomp]` reads after the aspects on its map path.
#[derive(Debug, Clone, PartialEq)]
pub struct Positioned {
    version: u8,
    position: [f32; 3],
    copy: [f32; 3],
    rotation: [f32; 3],
}

impl Positioned {
    /// Read the block, leaving the cursor on the class's own first field.
    ///
    /// # Errors
    ///
    /// [`EntityError`] names the field that could not be read.
    pub fn read(cursor: &mut Cursor<'_>) -> Result<Self, EntityError> {
        let version = cursor.u8()?;
        if version != POSITIONED_VERSION {
            return Err(EntityError::PositionedVersion(version));
        }
        Ok(Self {
            version,
            position: cursor.vector()?,
            copy: cursor.vector()?,
            rotation: cursor.vector()?,
        })
    }

    /// The block's version: [`POSITIONED_VERSION`].
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The position at object `+0x19`, in map units.
    #[must_use]
    pub fn position(&self) -> [f32; 3] {
        self.position
    }

    /// The second position at object `+0x1c`: a copy of [`Self::position`] on the older map
    /// versions, stored separately from version 9 on.
    #[must_use]
    pub fn copy(&self) -> [f32; 3] {
        self.copy
    }

    /// The three floats at object `+0x1f`…`+0x21`. The version 1 path computes them from a `u16`
    /// angle; what version 9 stores here is open (`SF2-MAP.md` M15).
    #[must_use]
    pub fn rotation(&self) -> [f32; 3] {
        self.rotation
    }
}

/// Everything that can go wrong while reading the shared blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntityError {
    /// The payload ended before a field did.
    Short {
        /// Offset the field starts at.
        at: usize,
        /// Bytes the field wants.
        want: usize,
    },
    /// A record starts with a category the chunk does not carry.
    Category {
        /// Offset the record starts at.
        at: usize,
        /// The category the chunk's records carry.
        expected: u32,
        /// The word found there.
        found: u32,
    },
    /// The entity file version is not [`ENTITY_FILE_VERSION`].
    Version(u8),
    /// An aspect count no record can hold.
    AspectCount(u16),
    /// An aspect type whose map case is not decoded here.
    AspectKind(u16),
    /// A named aspect's own version is not [`ASPECT_VERSION`].
    AspectVersion(u8),
    /// A loot list's version is not [`LOOT_VERSION`].
    LootVersion(u8),
    /// A roam aspect's version is not [`ROAM_VERSION`].
    RoamVersion(u8),
    /// A merchant's version is not [`MERCHANT_VERSION`].
    MerchantVersion(u8),
    /// A body's own version this reader does not walk, for the aspect type that carries it.
    BodyVersion {
        /// The aspect type whose body carries the version.
        kind: u16,
        /// The version found.
        version: u8,
    },
    /// A string length that runs past the payload or exceeds the reader's cap.
    Text {
        /// Offset of the length word.
        at: usize,
    },
    /// The positioned block's version is not [`POSITIONED_VERSION`].
    PositionedVersion(u8),
}

impl std::fmt::Display for EntityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Short { at, want } => write!(f, "{want} B at {at:#x} past the payload"),
            Self::Category {
                at,
                expected,
                found,
            } => write!(
                f,
                "record at {at:#x} has category {found}, this chunk carries {expected}"
            ),
            Self::Version(version) => write!(
                f,
                "entity file version {version}, this reader walks {ENTITY_FILE_VERSION}"
            ),
            Self::AspectCount(count) => write!(f, "{count} aspects, more than a record can hold"),
            Self::AspectKind(kind) => write!(f, "aspect type {kind} has no decoded map body"),
            Self::AspectVersion(version) => {
                write!(
                    f,
                    "aspect version {version}, this reader walks {ASPECT_VERSION}"
                )
            }
            Self::LootVersion(version) => {
                write!(
                    f,
                    "loot version {version}, this reader walks {LOOT_VERSION}"
                )
            }
            Self::RoamVersion(version) => {
                write!(
                    f,
                    "roam version {version}, this reader walks {ROAM_VERSION}"
                )
            }
            Self::MerchantVersion(version) => {
                write!(
                    f,
                    "merchant version {version}, this reader walks {MERCHANT_VERSION}"
                )
            }
            Self::BodyVersion { kind, version } => write!(
                f,
                "aspect type {kind} carries body version {version}, this reader does not walk it"
            ),
            Self::Text { at } => write!(f, "string at {at:#x} runs past the payload"),
            Self::PositionedVersion(version) => write!(
                f,
                "positioned version {version}, this reader walks {POSITIONED_VERSION}"
            ),
        }
    }
}

impl std::error::Error for EntityError {}

/// A `CGdAspectLever`: the switch an entity carries, in the 583 aspects of chunk `1001` that have it.
///
/// `src: 0x00832580 [decomp]` reads version **1**, one byte and two words. What the byte and the two
/// words select is open (`docs/spec/SF2-MAP.md` M25).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lever {
    version: u8,
    flag: u8,
    words: [u32; LEVER_WORDS],
}

impl Lever {
    /// The lever's version: [`LEVER_VERSION`] on every shipped aspect.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The byte after the version: 2 on every shipped aspect.
    #[must_use]
    pub fn flag(&self) -> u8 {
        self.flag
    }

    /// The two words after the flag byte; open (`docs/spec/SF2-MAP.md` M25).
    #[must_use]
    pub fn words(&self) -> [u32; LEVER_WORDS] {
        self.words
    }
}

/// A `CGdAspectInitialWorkerSpwan`: `src: 0x00853F40 [decomp]` reads a version byte, then a `u16`
/// on versions 1 and 3 and a `u32` and a `u16` on version 2. No shipped aspect carries it, so the
/// layout comes from the constructor alone (`docs/spec/SF2-MAP.md` M10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Worker {
    version: u8,
    first: Option<u32>,
    second: u16,
}

impl Worker {
    /// The aspect's own version: 1, 2 or 3.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The word only version 2 stores; `None` on versions 1 and 3.
    #[must_use]
    pub fn first(&self) -> Option<u32> {
        self.first
    }

    /// The `u16` every version stores.
    #[must_use]
    pub fn second(&self) -> u16 {
        self.second
    }
}

/// A `CGdAspectPortal`: `src: 0x007EEF50 [decomp]` reads version **1** or **2**, a `u32`, then three
/// strings. On every one of the 154 shipped aspects the three name a map path, an area and a portal;
/// what the engine does with each is open (`docs/spec/SF2-MAP.md` M25).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Portal {
    version: u8,
    value: u32,
    names: [String; PORTAL_NAMES],
}

impl Portal {
    /// The aspect's own version: 1 or 2.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The word after the version: 0 or 1 on every shipped aspect; open.
    #[must_use]
    pub fn value(&self) -> u32 {
        self.value
    }

    /// The three strings: a map path, an area name and a portal name on every shipped aspect.
    #[must_use]
    pub fn names(&self) -> &[String; PORTAL_NAMES] {
        &self.names
    }
}

/// A `CGdAspectTravelStone`: `src: 0x0082A110 [decomp]` reads version **1** and three strings — a
/// stone name, a journey-stone name and a map name on the 169 shipped aspects. What the engine does
/// with each is open (`docs/spec/SF2-MAP.md` M25).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TravelStone {
    version: u8,
    names: [String; TRAVEL_STONE_NAMES],
}

impl TravelStone {
    /// The aspect's own version: [`TRAVEL_STONE_VERSION`] on every shipped aspect.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The three strings, in stream order.
    #[must_use]
    pub fn names(&self) -> &[String; TRAVEL_STONE_NAMES] {
        &self.names
    }
}

/// A bounded, fallible cursor over a chunk's bytes, shared by the chunks that walk records.
#[derive(Debug, Clone, Copy)]
pub struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    /// Start at the payload's first byte.
    #[must_use]
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    /// The byte offset the next read starts at.
    #[must_use]
    pub fn at(&self) -> usize {
        self.at
    }

    /// The bytes still unread.
    #[must_use]
    pub fn rest(&self) -> &'a [u8] {
        self.data.get(self.at..).unwrap_or(&[])
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], EntityError> {
        let end = self.at.checked_add(len);
        let bytes = end.and_then(|end| self.data.get(self.at..end));
        match (bytes, end) {
            (Some(bytes), Some(end)) => {
                self.at = end;
                Ok(bytes)
            }
            _ => Err(EntityError::Short {
                at: self.at,
                want: len,
            }),
        }
    }

    /// Read one byte.
    ///
    /// # Errors
    ///
    /// [`EntityError::Short`] when the payload ends first.
    pub fn u8(&mut self) -> Result<u8, EntityError> {
        let at = self.at;
        let bytes = self.take(1)?;
        <[u8; 1]>::try_from(bytes)
            .map(u8::from_le_bytes)
            .map_err(|_| EntityError::Short { at, want: 1 })
    }

    /// Read a little-endian `u16`.
    ///
    /// # Errors
    ///
    /// [`EntityError::Short`] when the payload ends first.
    pub fn u16(&mut self) -> Result<u16, EntityError> {
        let at = self.at;
        let bytes = self.take(2)?;
        <[u8; 2]>::try_from(bytes)
            .map(u16::from_le_bytes)
            .map_err(|_| EntityError::Short { at, want: 2 })
    }

    /// Read a little-endian `u32`.
    ///
    /// # Errors
    ///
    /// [`EntityError::Short`] when the payload ends first.
    pub fn u32(&mut self) -> Result<u32, EntityError> {
        let at = self.at;
        let bytes = self.take(4)?;
        <[u8; 4]>::try_from(bytes)
            .map(u32::from_le_bytes)
            .map_err(|_| EntityError::Short { at, want: 4 })
    }

    /// Read a little-endian `f32`.
    ///
    /// # Errors
    ///
    /// [`EntityError::Short`] when the payload ends first.
    pub fn f32(&mut self) -> Result<f32, EntityError> {
        let at = self.at;
        let bytes = self.take(4)?;
        <[u8; 4]>::try_from(bytes)
            .map(f32::from_le_bytes)
            .map_err(|_| EntityError::Short { at, want: 4 })
    }

    /// Read three little-endian floats.
    ///
    /// # Errors
    ///
    /// [`EntityError::Short`] when the payload ends first.
    pub fn vector(&mut self) -> Result<[f32; 3], EntityError> {
        let x = self.f32()?;
        let y = self.f32()?;
        let z = self.f32()?;
        Ok([x, y, z])
    }

    /// Read a `str`: `u32` byte length, that many bytes, no terminator (`src: 0x0044D730 [decomp]`).
    ///
    /// The stream stores **bytes**, and `0x0044D730` copies them into a `std::string` without
    /// checking their encoding. One shipped name needs that: chunk `1006`'s `PrisonGuardTower02`
    /// ends in a Latin-1 `0xb4` byte (`p338_draghlur.map`, SF2-MAP-BUILDINGS). A name that is not
    /// UTF-8 therefore keeps one character per byte (`0x00`…`0xFF` → `U+0000`…`U+00FF`), so no
    /// byte is lost and no code page is guessed.
    ///
    /// # Errors
    ///
    /// [`EntityError::Text`] when the length is out of range, and [`EntityError::Short`] when the
    /// payload ends first.
    pub fn text(&mut self) -> Result<String, EntityError> {
        let at = self.at();
        let len = self.u32()?;
        if len > MAX_TEXT_BYTES {
            return Err(EntityError::Text { at });
        }
        let bytes = self.take(usize::try_from(len).map_err(|_| EntityError::Text { at })?)?;
        Ok(match std::str::from_utf8(bytes) {
            Ok(name) => name.to_owned(),
            Err(_) => bytes.iter().copied().map(char::from).collect(),
        })
    }

    fn aspect(&mut self) -> Result<Aspect, EntityError> {
        let kind = self.u16()?;
        if ASPECTS_WITHOUT_BODY.contains(&kind) {
            return Ok(Aspect {
                kind,
                body: AspectBody::Empty,
            });
        }
        let body = match kind {
            ASPECT_TAG | ASPECT_TEXT => {
                let version = self.u8()?;
                if version != ASPECT_VERSION {
                    return Err(EntityError::AspectVersion(version));
                }
                AspectBody::Text(self.text()?)
            }
            ASPECT_LOOT => AspectBody::Loot(self.loot()?),
            ASPECT_ROAM => AspectBody::Roam(self.roam()?),
            ASPECT_MERCHANT => AspectBody::Merchant(self.merchant()?),
            ASPECT_LEVER => AspectBody::Lever(self.lever()?),
            ASPECT_WORKER => AspectBody::Worker(self.worker()?),
            ASPECT_PORTAL => AspectBody::Portal(self.portal()?),
            ASPECT_TRAVEL_STONE => AspectBody::TravelStone(self.travel_stone()?),
            _ => return Err(EntityError::AspectKind(kind)),
        };
        Ok(Aspect { kind, body })
    }

    fn loot(&mut self) -> Result<Loot, EntityError> {
        let version = self.u8()?;
        if version != LOOT_VERSION {
            return Err(EntityError::LootVersion(version));
        }
        let count = self.u8()?;
        let mut entries = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            let mut bytes = [0u8; LOOT_ENTRY_BYTES];
            for byte in &mut bytes {
                *byte = self.u8()?;
            }
            entries.push(LootEntry { bytes });
        }
        Ok(Loot { version, entries })
    }

    fn merchant(&mut self) -> Result<Merchant, EntityError> {
        let version = self.u8()?;
        if version != MERCHANT_VERSION {
            return Err(EntityError::MerchantVersion(version));
        }
        let word = self.u32()?;
        let factor = self.f32()?;
        let count = self.u16()?;
        let mut slots = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            let mut bytes = [0u8; MERCHANT_SLOT_BYTES];
            for byte in &mut bytes {
                *byte = self.u8()?;
            }
            slots.push(MerchantSlot { bytes });
        }
        Ok(Merchant {
            version,
            word,
            factor,
            slots,
        })
    }

    fn roam(&mut self) -> Result<Roam, EntityError> {
        let version = self.u8()?;
        if version != ROAM_VERSION {
            return Err(EntityError::RoamVersion(version));
        }
        let x = self.f32()?;
        let y = self.f32()?;
        Ok(Roam {
            version,
            target: [x, y],
        })
    }

    fn lever(&mut self) -> Result<Lever, EntityError> {
        let version = self.u8()?;
        if version != LEVER_VERSION {
            return Err(EntityError::BodyVersion {
                kind: ASPECT_LEVER,
                version,
            });
        }
        let flag = self.u8()?;
        let mut words = [0u32; LEVER_WORDS];
        for word in &mut words {
            *word = self.u32()?;
        }
        Ok(Lever {
            version,
            flag,
            words,
        })
    }

    fn worker(&mut self) -> Result<Worker, EntityError> {
        let version = self.u8()?;
        let (first, second) = match version {
            1 | 3 => (None, self.u16()?),
            2 => (Some(self.u32()?), self.u16()?),
            _ => {
                return Err(EntityError::BodyVersion {
                    kind: ASPECT_WORKER,
                    version,
                })
            }
        };
        Ok(Worker {
            version,
            first,
            second,
        })
    }

    fn portal(&mut self) -> Result<Portal, EntityError> {
        let version = self.u8()?;
        if !PORTAL_VERSIONS.contains(&version) {
            return Err(EntityError::BodyVersion {
                kind: ASPECT_PORTAL,
                version,
            });
        }
        let value = self.u32()?;
        let names = [self.text()?, self.text()?, self.text()?];
        Ok(Portal {
            version,
            value,
            names,
        })
    }

    fn travel_stone(&mut self) -> Result<TravelStone, EntityError> {
        let version = self.u8()?;
        if version != TRAVEL_STONE_VERSION {
            return Err(EntityError::BodyVersion {
                kind: ASPECT_TRAVEL_STONE,
                version,
            });
        }
        let names = [self.text()?, self.text()?, self.text()?];
        Ok(TravelStone { version, names })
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

    fn prefix(out: &mut Vec<u8>, category: u32, aspects: &[u16], tag: &str) {
        out.extend_from_slice(&category.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(ENTITY_FILE_VERSION);
        out.extend_from_slice(&u16::try_from(aspects.len()).unwrap().to_le_bytes());
        for (index, kind) in aspects.iter().enumerate() {
            out.extend_from_slice(&kind.to_le_bytes());
            if *kind == ASPECT_TAG {
                out.push(ASPECT_VERSION);
                text(out, tag);
            } else if *kind == ASPECT_TEXT {
                out.push(ASPECT_VERSION);
                text(out, &format!("text{index}"));
            } else if *kind == ASPECT_LOOT {
                out.push(LOOT_VERSION);
                out.push(2);
                for entry in [0x11u8, 0x22] {
                    out.extend_from_slice(&[entry, 2, 100, 0, 0, 0, 1, 0, 0, 0, 0, 0]);
                }
            } else if *kind == ASPECT_ROAM {
                out.push(ROAM_VERSION);
                for value in [120.5f32, 270.0] {
                    out.extend_from_slice(&value.to_le_bytes());
                }
            } else if *kind == ASPECT_LEVER {
                out.push(LEVER_VERSION);
                out.push(2);
                out.extend_from_slice(&7u32.to_le_bytes());
                out.extend_from_slice(&9u32.to_le_bytes());
            } else if *kind == ASPECT_WORKER {
                out.push(2);
                out.extend_from_slice(&5u32.to_le_bytes());
                out.extend_from_slice(&6u16.to_le_bytes());
            } else if *kind == ASPECT_PORTAL {
                out.push(2);
                out.extend_from_slice(&3u32.to_le_bytes());
                text(out, "addon1/map/Campaign/P402_Alluvyan.map");
                text(out, "Alluvyan_Winterlight");
                text(out, "PORTALTOTALLUVYAN");
            } else if *kind == ASPECT_TRAVEL_STONE {
                out.push(TRAVEL_STONE_VERSION);
                text(out, "TS_Headquarter");
                text(out, "JOURNEYSTONEA1_ALHEADQUARTERS");
                text(out, "MAPALLUVYAN");
            } else if *kind == ASPECT_MERCHANT {
                out.push(MERCHANT_VERSION);
                out.extend_from_slice(&1u32.to_le_bytes());
                out.extend_from_slice(&1.0f32.to_le_bytes());
                out.extend_from_slice(&1u16.to_le_bytes());
                let mut slot = [0u8; MERCHANT_SLOT_BYTES];
                slot[0] = MERCHANT_VERSION;
                out.extend_from_slice(&slot);
            }
        }
    }

    fn positioned(out: &mut Vec<u8>) {
        out.push(POSITIONED_VERSION);
        for value in [1.0f32, 2.0, 3.0, 1.0, 2.0, 3.0, 0.0, 0.0, 0.0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }

    #[test]
    fn reads_a_prefix_and_a_positioned_block() {
        let mut bytes = Vec::new();
        prefix(&mut bytes, 21, &[10, 8, ASPECT_TAG], "NoBuildZone1");
        positioned(&mut bytes);
        let mut cursor = Cursor::new(&bytes);
        let entity = Entity::read(&mut cursor, 21).expect("entity");
        assert_eq!(entity.category(), 21);
        assert_eq!(entity.word(), 0);
        assert_eq!(entity.version(), ENTITY_FILE_VERSION);
        assert_eq!(entity.aspects().len(), 3);
        assert_eq!(entity.aspects()[0].kind(), 10);
        assert_eq!(entity.aspects()[0].text(), None);
        assert_eq!(entity.tag(), Some("NoBuildZone1"));
        let placed = Positioned::read(&mut cursor).expect("positioned");
        assert_eq!(placed.version(), POSITIONED_VERSION);
        assert_eq!(placed.position(), [1.0, 2.0, 3.0]);
        assert_eq!(placed.copy(), [1.0, 2.0, 3.0]);
        assert_eq!(placed.rotation(), [0.0, 0.0, 0.0]);
        assert_eq!(cursor.at(), bytes.len());
        assert!(cursor.rest().is_empty());
    }

    #[test]
    fn refuses_a_prefix_or_block_it_did_not_measure() {
        let mut bytes = Vec::new();
        prefix(&mut bytes, 20, &[], "");
        assert_eq!(
            Entity::read(&mut Cursor::new(&bytes), 21),
            Err(EntityError::Category {
                at: 0,
                expected: 21,
                found: 20
            })
        );
        let mut bytes = Vec::new();
        prefix(&mut bytes, 21, &[], "");
        bytes[8] = 1;
        assert_eq!(
            Entity::read(&mut Cursor::new(&bytes), 21),
            Err(EntityError::Version(1))
        );
        let mut bytes = Vec::new();
        prefix(&mut bytes, 21, &[ASPECT_MERCHANT], "");
        // 4 + 4 + 1 + 2 = 11, then the aspect's `u16` type, then the merchant version.
        bytes[13] = 2;
        assert_eq!(
            Entity::read(&mut Cursor::new(&bytes), 21),
            Err(EntityError::MerchantVersion(2))
        );
        let mut bytes = Vec::new();
        prefix(&mut bytes, 21, &[12], "");
        // Type 12 has no map case in `src: 0x0085DF90 [decomp]`.
        assert_eq!(
            Entity::read(&mut Cursor::new(&bytes), 21),
            Err(EntityError::AspectKind(12))
        );
        let mut bytes = Vec::new();
        prefix(&mut bytes, 21, &[ASPECT_LEVER], "");
        // 4 + 4 + 1 + 2 = 11, then the aspect's `u16` type, then the lever version.
        bytes[13] = 2;
        assert_eq!(
            Entity::read(&mut Cursor::new(&bytes), 21),
            Err(EntityError::BodyVersion {
                kind: ASPECT_LEVER,
                version: 2
            })
        );
        let mut bytes = Vec::new();
        prefix(&mut bytes, 21, &[ASPECT_TAG], "tag");
        // 4 + 4 + 1 + 2 = 11, then the aspect's `u16` type, then its version byte.
        bytes[13] = 2;
        assert_eq!(
            Entity::read(&mut Cursor::new(&bytes), 21),
            Err(EntityError::AspectVersion(2))
        );
        let mut bytes = Vec::new();
        prefix(&mut bytes, 21, &[ASPECT_LOOT], "");
        // 4 + 4 + 1 + 2 = 11, then the aspect's `u16` type, then the loot version.
        bytes[13] = 1;
        assert_eq!(
            Entity::read(&mut Cursor::new(&bytes), 21),
            Err(EntityError::LootVersion(1))
        );
        let mut bytes = Vec::new();
        prefix(&mut bytes, 21, &[ASPECT_ROAM], "");
        bytes[13] = 2;
        assert_eq!(
            Entity::read(&mut Cursor::new(&bytes), 21),
            Err(EntityError::RoamVersion(2))
        );
        let mut bytes = Vec::new();
        prefix(&mut bytes, 21, &[], "");
        bytes.push(8);
        let mut cursor = Cursor::new(&bytes);
        Entity::read(&mut cursor, 21).expect("the prefix");
        assert_eq!(
            Positioned::read(&mut cursor),
            Err(EntityError::PositionedVersion(8))
        );
    }

    #[test]
    fn reads_a_loot_and_a_roam_aspect() {
        let mut bytes = Vec::new();
        prefix(&mut bytes, 21, &[ASPECT_LOOT, ASPECT_ROAM], "");
        let entity = Entity::read(&mut Cursor::new(&bytes), 21).expect("entity");
        let loot = entity.aspects()[0].loot().expect("loot");
        assert_eq!(loot.version(), LOOT_VERSION);
        assert_eq!(loot.entries().len(), 2);
        assert_eq!(loot.entries()[0].bytes()[0], 0x11);
        assert_eq!(loot.entries()[1].bytes()[0], 0x22);
        assert_eq!(entity.aspects()[0].text(), None);
        assert!(entity.aspects()[0].roam().is_none());
        let roam = entity.aspects()[1].roam().expect("roam");
        assert_eq!(roam.version(), ROAM_VERSION);
        assert_eq!(roam.target(), [120.5, 270.0]);
        assert!(entity.aspects()[1].loot().is_none());
        assert!(matches!(entity.aspects()[1].body(), AspectBody::Roam(_)));
    }

    #[test]
    fn reads_a_lever_a_worker_a_portal_and_a_travel_stone() {
        let mut bytes = Vec::new();
        prefix(
            &mut bytes,
            3,
            &[
                ASPECT_LEVER,
                ASPECT_WORKER,
                ASPECT_PORTAL,
                ASPECT_TRAVEL_STONE,
            ],
            "",
        );
        let mut cursor = Cursor::new(&bytes);
        let entity = Entity::read(&mut cursor, 3).expect("entity");
        assert_eq!(cursor.at(), bytes.len());
        let lever = entity.aspects()[0].lever().expect("lever");
        assert_eq!(lever.version(), LEVER_VERSION);
        assert_eq!(lever.flag(), 2);
        assert_eq!(lever.words(), [7, 9]);
        assert!(entity.aspects()[0].portal().is_none());
        let worker = entity.aspects()[1].worker().expect("worker");
        assert_eq!(worker.version(), 2);
        assert_eq!(worker.first(), Some(5));
        assert_eq!(worker.second(), 6);
        let portal = entity.aspects()[2].portal().expect("portal");
        assert_eq!(portal.version(), 2);
        assert_eq!(portal.value(), 3);
        assert_eq!(portal.names()[0], "addon1/map/Campaign/P402_Alluvyan.map");
        assert_eq!(portal.names()[2], "PORTALTOTALLUVYAN");
        let stone = entity.aspects()[3].travel_stone().expect("travel stone");
        assert_eq!(stone.version(), TRAVEL_STONE_VERSION);
        assert_eq!(stone.names()[1], "JOURNEYSTONEA1_ALHEADQUARTERS");
        assert!(entity.aspects()[3].lever().is_none());
    }

    #[test]
    fn reads_a_merchant_aspect() {
        let mut bytes = Vec::new();
        prefix(&mut bytes, 21, &[ASPECT_MERCHANT], "");
        let entity = Entity::read(&mut Cursor::new(&bytes), 21).expect("entity");
        let merchant = entity.aspects()[0].merchant().expect("merchant");
        assert_eq!(merchant.version(), MERCHANT_VERSION);
        assert_eq!(merchant.word(), 1);
        assert_eq!(merchant.factor(), 1.0);
        assert_eq!(merchant.slots().len(), 1);
        assert_eq!(merchant.slots()[0].bytes()[0], MERCHANT_VERSION);
        assert!(entity.aspects()[0].loot().is_none());
        assert!(entity.aspects()[0].roam().is_none());
    }

    #[test]
    fn a_cut_prefix_fails_instead_of_panicking() {
        let mut bytes = Vec::new();
        prefix(&mut bytes, 21, &[ASPECT_TAG], "NoBuildZone1");
        positioned(&mut bytes);
        for cut in 0..bytes.len() {
            let mut cursor = Cursor::new(&bytes[..cut]);
            let parsed = Entity::read(&mut cursor, 21).and_then(|_| Positioned::read(&mut cursor));
            assert!(parsed.is_err(), "a payload cut to {cut} B parsed");
        }
    }

    #[test]
    fn a_name_keeps_a_byte_that_is_not_utf8() {
        // One shipped name is not UTF-8: `PrisonGuardTower02` ends in the Latin-1 byte 0xb4 (chunk
        // 1006 of `p338_draghlur.map`). The stream stores bytes, so such a name keeps one character
        // per byte rather than failing.
        let name = b"Tower\xb4";
        let mut bytes = u32::try_from(name.len()).unwrap().to_le_bytes().to_vec();
        bytes.extend_from_slice(name);
        let mut cursor = Cursor::new(&bytes);
        assert_eq!(cursor.text().expect("a name"), "Tower\u{b4}");
    }
}

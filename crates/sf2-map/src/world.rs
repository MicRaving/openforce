// SPDX-License-Identifier: GPL-3.0-or-later
//! The world record — chunk `1000`.
//!
//! Chunk `1000` carries one entity record of category 8, `CGdWorld`: `src: 0x0085DCB0 [decomp]`
//! allocates 0xc7c bytes and hands the stream to the constructor at `src: 0x00805A80 [decomp]`.
//! That constructor's assert strings name its two paths — `CGdWorld::CGdWorld:: cant handle
//! map-version` and `... cant handle savegame-version` — and the map path reads, in order:
//!
//! ```text
//! +0x00  u32   category                    8 on every map (SF2-MAP-ENTITIES)
//! +0x04  u32   version word                0 on every map; the factory reads it only on a tag-2 chunk
//! +0x08  u8    entity version              2 (`src: 0x007EE000`, the map-file branch)
//! +0x09  u16   entity trailing entries     0 on every map; each entry is a `0x0085DF90` stream
//! +0x0B  u8    world version               0x0D (38 maps) or 0x0E (74 maps)
//! +0x0C  u16   width
//! +0x0E  u16   height
//!        str   music[0]                    `base/sound/00_music/…`
//!        str   music[1]
//!        u32   word                        0 (95 maps) or 1 (17 maps); no consumer read here
//!        str   paths[0]                    `base/sound/00_atmoset_…day.xml`
//!        str   paths[1]                    empty on every map
//!        str   paths[2]                    `base/sound/00_atmoset_…night.xml`
//!        str   paths[3]                    empty on every map
//!        u8    terrain slots               32 on every map — the constructor builds a fixed array of
//!                                          0x20 objects of 0x20 bytes at object offset 0x864
//!        32 x { str path, u32 flag }       the map's terrain names; `flag` is 0 or 1
//!        grid  width x height, 1 bit per pixel, rows padded to 32 bits (`src: 0x008021D0`)
//!        grid  width x height, 1 byte per pixel                       (`src: 0x00802180`)
//!        grid  width x height, 1 byte per pixel                       (the same reader)
//!        terrain object, twice             `src: 0x005190C0`, magic 0x0046451D — see below
//!        grass                            `src: 0x008402A0`, `CGdGrass` by its own assert string
//!        one more grid, world version 0x0E only   `src: 0x0086FA30`
//! ```
//!
//! A `str` is `u32` byte length then that many bytes and no terminator (`src: 0x0044D730 [decomp]`
//! reads the length, then the bytes into a `std::string`), so an empty slot is four zero bytes.
//!
//! **Terrain object** (`0x005190C0`), two per record, the second immediately after the first's
//! floats:
//!
//! ```text
//! u32 magic          0x0046451D
//! u32 version        1 or 2 (2 on 110 of the 112 maps)
//! version 2 only: u32 open word (0…1289, mostly 0), u32 zero
//! u32 width, u32 height
//! f32 f32            measured 1.4 x width, 1.4 x height
//! u32 floats         f32 count; 611,669 at 512x512, 305,835 at 512x256, 152,917 at 256x256 —
//!                    that many f32 follow, and the first object's floats end exactly where the
//!                    second object's magic starts
//! ```
//!
//! **Grass** (`0x008402A0`): `u8 version` (4 on every map), `u32 width`, `u32 height`, a 1-bit grid
//! of width x height, then three layers. Each layer is a `str` name (`base/gfx/…/grass_….dds`), a
//! 60-byte parameter block (15 words: the first varies per layer, the rest read as floats), and a
//! grid of its own size — 128x128 on a 512x512 world, 64x64 on a 256x256 one, one byte per cell.
//!
//! **The last object** (`0x0086FA30`) exists only on world version 0x0E: `u32 width`, `u32 height`
//! (always the world's own size), width x height x 2 bytes, then a `u16` that varies (0…9006).
//! Version 0x0D builds the same object from its dimensions instead of the stream, which is why its
//! record stops after the grass layers.
//!
//! Measured on all 112 distinct maps of the retail install: every record parses **and ends exactly
//! on the chunk's last byte** (`crates/sf2-map/tests/corpus.rs`).

use std::error::Error;
use std::fmt;

use crate::terrain::{Terrain, TerrainError, TerrainLevels};

/// The leading word of a world record: the factory's category for `CGdWorld`.
pub const CATEGORY_WORLD: u32 = 8;

/// The world version at record offset `+0x0B`. 0x0D and 0x0E differ in the trailing object: 0x0E
/// reads one more grid from the stream, 0x0D builds it from its dimensions.
pub const WORLD_VERSION_0D: u8 = 0x0D;
/// See [`WORLD_VERSION_0D`].
pub const WORLD_VERSION_0E: u8 = 0x0E;

/// The number of terrain slots the constructor's fixed array holds, and the value every shipped
/// map stores.
pub const TERRAIN_SLOTS: u8 = 32;

/// The magic every terrain object starts with, immediately after the three world grids.
pub const TERRAIN_MAGIC: u32 = 0x0046_451D;

/// The grass version every shipped map carries.
pub const GRASS_VERSION: u8 = 4;

/// The number of grass layers the reader builds.
pub const GRASS_LAYERS: usize = 3;

/// The bytes each grass layer spends on its parameter block before its grid.
pub const GRASS_BLOCK_BYTES: usize = 60;

/// A string longer than this is a corrupt length, not content (the longest shipped path is 76 B).
const MAX_TEXT_BYTES: u32 = 1 << 12;

/// Refuse a grid larger than this before skipping it (the largest shipped grid is 524,288 B).
const MAX_GRID_BYTES: usize = 64 << 20;

/// Everything that can go wrong while reading the record.
#[derive(Debug)]
pub enum WorldError {
    /// The record ended before a field did.
    Short {
        /// Offset the field starts at.
        at: usize,
        /// Bytes the field wants.
        want: usize,
    },
    /// The record does not start with [`CATEGORY_WORLD`].
    Category(u32),
    /// The base entity's map-file prefix carries trailing entries, which no shipped world does.
    EntityEntries(u16),
    /// A world version this reader does not walk.
    Version(u8),
    /// A string length that is out of range or bytes that are not UTF-8.
    Text {
        /// Offset of the length word.
        at: usize,
    },
    /// More terrain slots than the constructor's fixed array can hold.
    TerrainSlots(u8),
    /// A terrain object that does not start with [`TERRAIN_MAGIC`].
    TerrainMagic {
        /// Offset the object starts at.
        at: usize,
        /// The word found there.
        magic: u32,
    },
    /// A terrain object version this reader does not walk.
    TerrainVersion(u32),
    /// A grass version this reader does not walk.
    GrassVersion(u8),
    /// A grid whose dimensions do not multiply into a sensible byte count.
    Grid {
        /// The grid's declared width.
        width: u32,
        /// The grid's declared height.
        height: u32,
    },
    /// The record did not end on the chunk's last byte.
    Residue {
        /// Offset the walk stopped at.
        at: usize,
        /// Bytes left after it.
        len: usize,
    },
}

impl fmt::Display for WorldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Short { at, want } => write!(f, "record ends before {want} B at {at:#x}"),
            Self::Category(category) => {
                write!(f, "record category {category}, a world is {CATEGORY_WORLD}")
            }
            Self::EntityEntries(count) => {
                write!(f, "{count} entity trailing entries, no shipped world carries one")
            }
            Self::Version(version) => write!(
                f,
                "world version {version:#04x}, this reader walks {WORLD_VERSION_0D:#04x} and {WORLD_VERSION_0E:#04x}"
            ),
            Self::Text { at } => write!(f, "string at {at:#x} is out of range or not UTF-8"),
            Self::TerrainSlots(count) => {
                write!(f, "{count} terrain slots, the constructor's array holds {TERRAIN_SLOTS}")
            }
            Self::TerrainMagic { at, magic } => write!(
                f,
                "terrain object at {at:#x} starts with {magic:#010x}, not {TERRAIN_MAGIC:#010x}"
            ),
            Self::TerrainVersion(version) => write!(f, "terrain object version {version}"),
            Self::GrassVersion(version) => {
                write!(f, "grass version {version}, the shipped maps carry {GRASS_VERSION}")
            }
            Self::Grid { width, height } => write!(f, "grid {width}x{height} is out of range"),
            Self::Residue { at, len } => {
                write!(f, "walk stopped at {at:#x} with {len} B left in the record")
            }
        }
    }
}

impl Error for WorldError {}

/// One grid: the dimensions the stream declares, how they are packed and its samples.
///
/// The world carries three of these (1 bit, then two of 1 byte per sample) and the grass object a
/// fourth. The three world grids are named by their consumers: the 1-bit grid is the **derived
/// static-blocking grid** (`src: 0x00805480 [decomp]`), the second byte grid the **material index**
/// and the third the **flag byte** (`docs/spec/SF2-MAP.md` M34, [`crate::Materials`] and
/// [`crate::Flags`]). The grass object's 1-bit grid is still unnamed (M34).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid<'a> {
    width: u32,
    height: u32,
    packed: bool,
    samples: &'a [u8],
}

impl<'a> Grid<'a> {
    /// A grid over these samples, for a unit test that does not want a whole record.
    #[cfg(test)]
    pub(crate) fn from_samples(width: u32, height: u32, packed: bool, samples: &'a [u8]) -> Self {
        Self {
            width,
            height,
            packed,
            samples,
        }
    }

    /// Samples per row.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Rows.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Whether the grid is one bit per sample (rows padded to 32-bit words) rather than one byte.
    #[must_use]
    pub fn packed(&self) -> bool {
        self.packed
    }

    /// The bytes the record spends on the grid's samples, excluding the two dimension words.
    #[must_use]
    pub fn bytes(&self) -> Option<usize> {
        grid_bytes(self.width, self.height, self.packed)
    }

    /// The samples as the record stores them, verbatim.
    #[must_use]
    pub fn data(&self) -> &'a [u8] {
        self.samples
    }

    /// One sample, `None` outside the grid: `0` or `1` for a 1-bit grid, the byte otherwise.
    #[must_use]
    pub fn sample(&self, x: u32, y: u32) -> Option<u8> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let row = y as usize;
        if self.packed {
            let stride = (self.width as usize).checked_add(31)? / 32 * 4;
            let at = row
                .checked_mul(stride)?
                .checked_add((x / 32) as usize * 4)?;
            let word = u32::from_le_bytes(<[u8; 4]>::try_from(self.samples.get(at..at + 4)?).ok()?);
            Some(((word >> (x % 32)) & 1) as u8)
        } else {
            let at = row
                .checked_mul(self.width as usize)?
                .checked_add(x as usize)?;
            self.samples.get(at).copied()
        }
    }
}

/// One terrain slot: the name the map stores and the word beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainSlot<'a> {
    path: &'a str,
    flag: u32,
}

impl<'a> TerrainSlot<'a> {
    /// The terrain name, as the record stores it (`…\terrain_…_01`).
    #[must_use]
    pub fn path(&self) -> &'a str {
        self.path
    }

    /// The word after the name — the slot's **palette flag**: **0 or 1 on every shipped map**.
    ///
    /// `src: 0x00805480 [decomp]` reads it (world `+0x880 + 0x20·slot`, the last word of the 32-byte
    /// slot) while it derives the world's 1-bit blocking grid, and a non-zero flag makes every cell
    /// that names this slot unwalkable (`docs/spec/SF2-MAP.md` M34,
    /// [`WorldRecord::blocks_walking`](crate::WorldRecord::blocks_walking)).
    #[must_use]
    pub fn flag(&self) -> u32 {
        self.flag
    }

    /// Whether this material blocks walking: the palette flag is non-zero (`docs/spec/SF2-MAP.md`
    /// M34).
    #[must_use]
    pub fn unwalkable(&self) -> bool {
        self.flag != 0
    }
}

/// One terrain object (`src: 0x005190C0`): a header and the float block holding the height field
/// and its max pyramid.
///
/// The block is [`Terrain`]'s: level 0 is the height field, level 1 the same size again, and the
/// levels after it halve, each one the maximum of a 2×2 window of the level before
/// (`docs/spec/SF2-MAP.md` SF2-MAP-TERRAIN).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainObject<'a> {
    version: u32,
    open: Option<[u32; 2]>,
    width: u32,
    height: u32,
    extent: [f32; 2],
    floats: u32,
    levels: TerrainLevels,
    block: &'a [u8],
}

impl<'a> TerrainObject<'a> {
    /// The object version: 1 or 2 (2 on 110 of the 112 maps).
    #[must_use]
    pub fn version(&self) -> u32 {
        self.version
    }

    /// The two words version 2 carries between its version and its width, and version 1 does not.
    /// The first varies (0…1289) and the second is 0 on every shipped map; both are open.
    #[must_use]
    pub fn open_words(&self) -> Option<[u32; 2]> {
        self.open
    }

    /// The object's own width; always the world's width on the shipped maps.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The object's own height; always the world's height on the shipped maps.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The two floats after the dimensions: measured 1.4 x width and 1.4 x height.
    #[must_use]
    pub fn extent(&self) -> [f32; 2] {
        self.extent
    }

    /// How many `f32` the object's block holds — the record's count word, and the number of samples
    /// the level table adds up to.
    #[must_use]
    pub fn floats(&self) -> u32 {
        self.floats
    }

    /// The level table: the height field, then its max pyramid.
    #[must_use]
    pub fn levels(&self) -> TerrainLevels {
        self.levels
    }

    /// The object's float block, verbatim.
    #[must_use]
    pub fn block(&self) -> &'a [u8] {
        self.block
    }

    /// The block seen as a height field with its pyramid.
    ///
    /// # Errors
    ///
    /// [`TerrainError::Samples`] cannot happen for a parsed record — the reader checked the count
    /// against the block — but the view re-checks instead of trusting it.
    pub fn terrain(&self) -> Result<Terrain<'a>, TerrainError> {
        Terrain::new(self.levels, self.extent, self.block)
    }
}

/// One grass layer: its texture, its parameter block and its own grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrassLayer<'a> {
    name: &'a str,
    block: &'a [u8],
    width: u32,
    height: u32,
    grid: &'a [u8],
}

impl<'a> GrassLayer<'a> {
    /// The layer's texture path, as the record stores it (`base/gfx/…/grass_….dds`).
    #[must_use]
    pub fn name(&self) -> &'a str {
        self.name
    }

    /// The [`GRASS_BLOCK_BYTES`] words between the name and the grid. The first varies per layer and
    /// the rest read as floats; no consumer names them yet.
    #[must_use]
    pub fn block(&self) -> &'a [u8] {
        self.block
    }

    /// The layer's grid width: 128 on a 512x512 world, 64 on a 256x256 one.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The layer's grid height.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The layer's grid, one byte per cell, verbatim.
    #[must_use]
    pub fn grid(&self) -> &'a [u8] {
        self.grid
    }

    /// One byte of the layer's grid, `None` outside it.
    #[must_use]
    pub fn sample(&self, x: u32, y: u32) -> Option<u8> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let at = (y as usize)
            .checked_mul(self.width as usize)?
            .checked_add(x as usize)?;
        self.grid.get(at).copied()
    }
}

/// The grass object (`src: 0x008402A0`, named `CGdGrass` by its own assert string).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grass<'a> {
    version: u8,
    width: u32,
    height: u32,
    mask: &'a [u8],
    layers: [GrassLayer<'a>; GRASS_LAYERS],
}

impl<'a> Grass<'a> {
    /// The grass version: 4 on every shipped map.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The 1-bit grid's width; always the world's width.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The 1-bit grid's height; always the world's height.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The 1-bit grid before the layers, one bit per cell, rows padded to 32-bit words.
    #[must_use]
    pub fn mask(&self) -> &'a [u8] {
        self.mask
    }

    /// The 1-bit grid's sample at a cell, `None` outside it: where grass may grow, presumably —
    /// **open** (`docs/spec/SF2-MAP.md` M34): no reader of this mask was found, and its next probe
    /// is to scan the `CGdGrass` consumers (`src: 0x008402A0 [decomp]`) for a reference to the mask
    /// array.
    #[must_use]
    pub fn mask_at(&self, x: u32, y: u32) -> Option<bool> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let stride = (self.width as usize).checked_add(31)? / 32 * 4;
        let at = (y as usize)
            .checked_mul(stride)?
            .checked_add((x / 32) as usize * 4)?;
        let word = u32::from_le_bytes(<[u8; 4]>::try_from(self.mask.get(at..at + 4)?).ok()?);
        Some((word >> (x % 32)) & 1 == 1)
    }

    /// The three layers, in record order.
    #[must_use]
    pub fn layers(&self) -> &[GrassLayer<'a>; GRASS_LAYERS] {
        &self.layers
    }
}

/// The object world version 0x0E ends with (`src: 0x0086FA30`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TailGrid<'a> {
    width: u32,
    height: u32,
    samples: &'a [u8],
    trailing: u16,
}

impl<'a> TailGrid<'a> {
    /// The grid's width; always the world's width.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The grid's height; always the world's height.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The `u16` after the grid — 0…9006 over the maps, open.
    #[must_use]
    pub fn trailing(&self) -> u16 {
        self.trailing
    }

    /// The samples as the record stores them: two bytes per cell, verbatim.
    #[must_use]
    pub fn data(&self) -> &'a [u8] {
        self.samples
    }

    /// One cell, little-endian, `None` outside the grid.
    #[must_use]
    pub fn sample(&self, x: u32, y: u32) -> Option<u16> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let at = (y as usize)
            .checked_mul(self.width as usize)?
            .checked_add(x as usize)?
            .checked_mul(2)?;
        let bytes = <[u8; 2]>::try_from(self.samples.get(at..at.checked_add(2)?)?).ok()?;
        Some(u16::from_le_bytes(bytes))
    }
}

/// Chunk `1000`'s whole record, borrowed from the chunk's payload.
///
/// Every shipped map's record parses and [`Self::end`] equals the payload length. Parse it with
/// [`Self::parse`]; every part is available through a method.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldRecord<'a> {
    tag_word: u32,
    entity_version: u8,
    entity_entries: u16,
    version: u8,
    width: u16,
    height: u16,
    music: [&'a str; 2],
    word: u32,
    paths: [&'a str; 4],
    terrain: Vec<TerrainSlot<'a>>,
    grids: [Grid<'a>; 3],
    objects: [TerrainObject<'a>; 2],
    grass: Grass<'a>,
    tail_grid: Option<TailGrid<'a>>,
    end: usize,
}

impl<'a> WorldRecord<'a> {
    /// Walk the record from the first byte of chunk `1000`'s payload.
    ///
    /// Fails rather than guesses: a category, entity prefix, world version, string encoding,
    /// terrain slot count, terrain object, grass version, grid arithmetic or trailing byte that is
    /// not one this reader measured is an error, and so is a record that does not end on the last
    /// byte.
    pub fn parse(raw: &'a [u8]) -> Result<Self, WorldError> {
        let mut cursor = Cursor { data: raw, at: 0 };
        let category = cursor.u32()?;
        if category != CATEGORY_WORLD {
            return Err(WorldError::Category(category));
        }
        let tag_word = cursor.u32()?;
        let entity_version = cursor.u8()?;
        let entity_entries = cursor.u16()?;
        if entity_entries != 0 {
            return Err(WorldError::EntityEntries(entity_entries));
        }
        let version = cursor.u8()?;
        if version != WORLD_VERSION_0D && version != WORLD_VERSION_0E {
            return Err(WorldError::Version(version));
        }
        let width = cursor.u16()?;
        let height = cursor.u16()?;
        let music = [cursor.text()?, cursor.text()?];
        let word = cursor.u32()?;
        let paths = [
            cursor.text()?,
            cursor.text()?,
            cursor.text()?,
            cursor.text()?,
        ];
        let slots = cursor.u8()?;
        if slots > TERRAIN_SLOTS {
            return Err(WorldError::TerrainSlots(slots));
        }
        let mut terrain = Vec::with_capacity(usize::from(slots));
        for _ in 0..slots {
            let path = cursor.text()?;
            let flag = cursor.u32()?;
            terrain.push(TerrainSlot { path, flag });
        }
        let grids = [cursor.grid(true)?, cursor.grid(false)?, cursor.grid(false)?];
        let objects = [cursor.terrain_object()?, cursor.terrain_object()?];
        let grass = cursor.grass()?;
        let tail_grid = if version == WORLD_VERSION_0E {
            let width = cursor.u32()?;
            let height = cursor.u32()?;
            // Two bytes per cell, unlike the three world grids before it.
            let bytes = grid_bytes(width, height, false)
                .and_then(|cells| cells.checked_mul(2))
                .ok_or(WorldError::Grid { width, height })?;
            let samples = cursor.take(bytes)?;
            Some(TailGrid {
                width,
                height,
                samples,
                trailing: cursor.u16()?,
            })
        } else {
            None
        };
        if cursor.at != raw.len() {
            return Err(WorldError::Residue {
                at: cursor.at,
                len: raw.len() - cursor.at,
            });
        }
        Ok(Self {
            tag_word,
            entity_version,
            entity_entries,
            version,
            width,
            height,
            music,
            word,
            paths,
            terrain,
            grids,
            objects,
            grass,
            tail_grid,
            end: cursor.at,
        })
    }

    /// The factory's second word: 0 on every shipped map.
    #[must_use]
    pub fn tag_word(&self) -> u32 {
        self.tag_word
    }

    /// The base entity's map-file version (`+0x08`): 2 on every shipped map.
    #[must_use]
    pub fn entity_version(&self) -> u8 {
        self.entity_version
    }

    /// The base entity's trailing-entry count (`+0x09`): 0 on every shipped map.
    #[must_use]
    pub fn entity_entries(&self) -> u16 {
        self.entity_entries
    }

    /// The world version at `+0x0B`: 0x0D or 0x0E.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The world's width in samples (`+0x0C`); 256 or 512 on the shipped maps.
    #[must_use]
    pub fn width(&self) -> u16 {
        self.width
    }

    /// The world's height in samples (`+0x0E`); 256 or 512 on the shipped maps.
    #[must_use]
    pub fn height(&self) -> u16 {
        self.height
    }

    /// The two paths the record starts with, measured to be `base/sound/00_music/…`.
    #[must_use]
    pub fn music(&self) -> [&'a str; 2] {
        self.music
    }

    /// The word between the music paths and the atmosphere paths: 0 or 1, no consumer read here.
    #[must_use]
    pub fn word(&self) -> u32 {
        self.word
    }

    /// The four path slots after [`Self::word`]; slots 1 and 3 are empty on every shipped map.
    #[must_use]
    pub fn paths(&self) -> [&'a str; 4] {
        self.paths
    }

    /// The 32 terrain slots ([`TERRAIN_SLOTS`] on every shipped map), in record order.
    #[must_use]
    pub fn terrain(&self) -> &[TerrainSlot<'a>] {
        &self.terrain
    }

    /// The three grids that follow the terrain slots, in record order: 1 bit, then two of 1 byte
    /// per sample. All three are the world's own size on every shipped map: the 1-bit grid is the
    /// derived static-blocking grid, the first byte grid the material index and the second the flag
    /// byte ([`crate::Materials`], [`crate::Flags`], SF2-MAP-MATERIAL and M34).
    #[must_use]
    pub fn grids(&self) -> [Grid<'a>; 3] {
        self.grids
    }

    /// The two terrain objects, in record order. The **first** is the height field everything stands
    /// on (`SF2-MAP-TERRAIN`); the second is the copy of the flying heights the engine recomputes
    /// ([`Terrain::flying_height`], `docs/spec/SF2-MAP.md` M35).
    #[must_use]
    pub fn objects(&self) -> [TerrainObject<'a>; 2] {
        self.objects
    }

    /// The height field: the first terrain object's block as a [`Terrain`] view.
    ///
    /// # Errors
    ///
    /// [`TerrainError`] when the block and the level table disagree; no shipped map does.
    pub fn height_grid(&self) -> Result<Terrain<'a>, TerrainError> {
        self.objects[0].terrain()
    }

    /// The grass object.
    #[must_use]
    pub fn grass(&self) -> Grass<'a> {
        self.grass
    }

    /// The grid object world version 0x0E ends with; `None` on 0x0D.
    #[must_use]
    pub fn tail_grid(&self) -> Option<TailGrid<'a>> {
        self.tail_grid
    }

    /// Byte offset the record ends at — the payload's length on every shipped map.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// The bytes a grid of these dimensions occupies, or `None` when the arithmetic does not hold.
fn grid_bytes(width: u32, height: u32, packed: bool) -> Option<usize> {
    let width = usize::try_from(width).ok()?;
    let height = usize::try_from(height).ok()?;
    let row = if packed {
        width.checked_add(31)?.checked_div(32)?.checked_mul(4)?
    } else {
        width
    };
    let total = row.checked_mul(height)?;
    (total <= MAX_GRID_BYTES).then_some(total)
}

/// A bounded, fallible cursor over the chunk's bytes.
struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], WorldError> {
        let short = WorldError::Short {
            at: self.at,
            want: len,
        };
        let end = self.at.checked_add(len).ok_or(short)?;
        let bytes = self.data.get(self.at..end).ok_or(WorldError::Short {
            at: self.at,
            want: len,
        })?;
        self.at = end;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8, WorldError> {
        let bytes = self.take(1)?;
        <[u8; 1]>::try_from(bytes)
            .map(u8::from_le_bytes)
            .map_err(|_| WorldError::Short {
                at: self.at.saturating_sub(1),
                want: 1,
            })
    }

    fn u16(&mut self) -> Result<u16, WorldError> {
        let bytes = self.take(2)?;
        <[u8; 2]>::try_from(bytes)
            .map(u16::from_le_bytes)
            .map_err(|_| WorldError::Short {
                at: self.at.saturating_sub(2),
                want: 2,
            })
    }

    fn u32(&mut self) -> Result<u32, WorldError> {
        let bytes = self.take(4)?;
        <[u8; 4]>::try_from(bytes)
            .map(u32::from_le_bytes)
            .map_err(|_| WorldError::Short {
                at: self.at.saturating_sub(4),
                want: 4,
            })
    }

    fn f32(&mut self) -> Result<f32, WorldError> {
        Ok(f32::from_bits(self.u32()?))
    }

    fn text(&mut self) -> Result<&'a str, WorldError> {
        let at = self.at;
        let len = self.u32()?;
        if len > MAX_TEXT_BYTES {
            return Err(WorldError::Text { at });
        }
        let bytes = self.take(usize::try_from(len).map_err(|_| WorldError::Text { at })?)?;
        std::str::from_utf8(bytes).map_err(|_| WorldError::Text { at })
    }

    fn grid(&mut self, packed: bool) -> Result<Grid<'a>, WorldError> {
        let width = self.u32()?;
        let height = self.u32()?;
        let bytes = grid_bytes(width, height, packed).ok_or(WorldError::Grid { width, height })?;
        let samples = self.take(bytes)?;
        Ok(Grid {
            width,
            height,
            packed,
            samples,
        })
    }

    fn terrain_object(&mut self) -> Result<TerrainObject<'a>, WorldError> {
        let at = self.at;
        let magic = self.u32()?;
        if magic != TERRAIN_MAGIC {
            return Err(WorldError::TerrainMagic { at, magic });
        }
        let version = self.u32()?;
        let open = match version {
            2 => Some([self.u32()?, self.u32()?]),
            1 => None,
            other => return Err(WorldError::TerrainVersion(other)),
        };
        let width = self.u32()?;
        let height = self.u32()?;
        let extent = [self.f32()?, self.f32()?];
        let floats = self.u32()?;
        let bytes = usize::try_from(floats)
            .ok()
            .and_then(|count| count.checked_mul(4))
            .filter(|bytes| *bytes <= MAX_GRID_BYTES)
            .ok_or(WorldError::Grid { width, height })?;
        let block = self.take(bytes)?;
        // The level table is derived from the dimensions; a count that does not match it is not a
        // record this reader can hand out as a height field.
        let levels =
            TerrainLevels::new(width, height).map_err(|_| WorldError::Grid { width, height })?;
        if usize::try_from(floats).ok() != Some(levels.samples()) {
            return Err(WorldError::Grid { width, height });
        }
        Ok(TerrainObject {
            version,
            open,
            width,
            height,
            extent,
            floats,
            levels,
            block,
        })
    }

    fn grass_layer(&mut self) -> Result<GrassLayer<'a>, WorldError> {
        let name = self.text()?;
        let block = self.take(GRASS_BLOCK_BYTES)?;
        let width = self.u32()?;
        let height = self.u32()?;
        let bytes = grid_bytes(width, height, false).ok_or(WorldError::Grid { width, height })?;
        let grid = self.take(bytes)?;
        Ok(GrassLayer {
            name,
            block,
            width,
            height,
            grid,
        })
    }

    fn grass(&mut self) -> Result<Grass<'a>, WorldError> {
        let version = self.u8()?;
        if version != GRASS_VERSION {
            return Err(WorldError::GrassVersion(version));
        }
        let width = self.u32()?;
        let height = self.u32()?;
        let bytes = grid_bytes(width, height, true).ok_or(WorldError::Grid { width, height })?;
        let mask = self.take(bytes)?;
        Ok(Grass {
            version,
            width,
            height,
            mask,
            layers: [
                self.grass_layer()?,
                self.grass_layer()?,
                self.grass_layer()?,
            ],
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

    fn grid(out: &mut Vec<u8>, width: u32, height: u32, packed: bool) {
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        let bytes = grid_bytes(width, height, packed).unwrap();
        out.extend(std::iter::repeat_n(0u8, bytes));
    }

    fn record(world_version: u8, terrain_version: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&CATEGORY_WORLD.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(2);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.push(world_version);
        out.extend_from_slice(&4u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        text(&mut out, "base/sound/00_music/a.mp3");
        text(&mut out, "base/sound/00_music/b.mp3");
        out.extend_from_slice(&1u32.to_le_bytes());
        text(&mut out, "base/sound/00_atmoset_a_day.xml");
        text(&mut out, "");
        text(&mut out, "base/sound/00_atmoset_a_night.xml");
        text(&mut out, "");
        out.push(1);
        text(&mut out, "terrain_a_01");
        out.extend_from_slice(&1u32.to_le_bytes());
        grid(&mut out, 4, 2, true);
        grid(&mut out, 4, 2, false);
        grid(&mut out, 4, 2, false);
        // A 4x2 grid: level 0 and the repeated level 1 of eight samples each, then 2x1 and 1x1.
        let levels = TerrainLevels::new(4, 2).unwrap();
        for _ in 0..2 {
            out.extend_from_slice(&TERRAIN_MAGIC.to_le_bytes());
            out.extend_from_slice(&terrain_version.to_le_bytes());
            if terrain_version == 2 {
                out.extend_from_slice(&7u32.to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
            }
            out.extend_from_slice(&4u32.to_le_bytes());
            out.extend_from_slice(&2u32.to_le_bytes());
            out.extend_from_slice(&5.6f32.to_le_bytes());
            out.extend_from_slice(&2.8f32.to_le_bytes());
            out.extend_from_slice(&u32::try_from(levels.samples()).unwrap().to_le_bytes());
            for index in 0..levels.samples() {
                out.extend_from_slice(&(index as f32).to_le_bytes());
            }
        }
        out.push(GRASS_VERSION);
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend(std::iter::repeat_n(0u8, 4 * 2));
        for layer in ["base/gfx/a.dds", "base/gfx/b.dds", "base/gfx/c.dds"] {
            text(&mut out, layer);
            out.extend(std::iter::repeat_n(0u8, GRASS_BLOCK_BYTES));
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&1u32.to_le_bytes());
            out.push(0);
        }
        if world_version == WORLD_VERSION_0E {
            out.extend_from_slice(&4u32.to_le_bytes());
            out.extend_from_slice(&2u32.to_le_bytes());
            out.extend(std::iter::repeat_n(0u8, 4 * 2 * 2));
            out.extend_from_slice(&9u16.to_le_bytes());
        }
        out
    }

    #[test]
    fn walks_the_whole_record_and_ends_on_the_last_byte() {
        for (world_version, terrain_version) in [
            (WORLD_VERSION_0E, 2),
            (WORLD_VERSION_0D, 2),
            (WORLD_VERSION_0D, 1),
        ] {
            let bytes = record(world_version, terrain_version);
            let record = WorldRecord::parse(&bytes).expect("a record");
            assert_eq!(record.end(), bytes.len());
            assert_eq!(record.version(), world_version);
            assert_eq!(record.tag_word(), 0);
            assert_eq!(record.entity_version(), 2);
            assert_eq!(record.entity_entries(), 0);
            assert_eq!((record.width(), record.height()), (4, 2));
            assert_eq!(record.music()[1], "base/sound/00_music/b.mp3");
            assert_eq!(record.word(), 1);
            assert_eq!(record.paths()[1], "");
            assert_eq!(record.paths()[3], "");
            assert_eq!(record.terrain().len(), 1);
            assert_eq!(record.terrain()[0].path(), "terrain_a_01");
            assert_eq!(record.terrain()[0].flag(), 1);
            let grids = record.grids();
            assert!(grids[0].packed());
            assert_eq!(grids[0].bytes(), Some(2 * 4));
            let objects = record.objects();
            assert_eq!(objects[0].version(), terrain_version);
            assert_eq!(
                objects[0].open_words(),
                (terrain_version == 2).then_some([7, 0])
            );
            assert_eq!((objects[0].width(), objects[0].height()), (4, 2));
            assert_eq!(objects[0].extent(), [5.6, 2.8]);
            assert_eq!(
                objects[0].floats(),
                u32::try_from(TerrainLevels::new(4, 2).unwrap().samples()).unwrap()
            );
            let terrain = objects[0].terrain().expect("a terrain view");
            let sizes: Vec<(u32, u32)> = terrain
                .levels()
                .levels()
                .iter()
                .map(|level| (level.width(), level.height()))
                .collect();
            assert_eq!(sizes, vec![(4, 2), (4, 2), (2, 1), (1, 1)]);
            assert_eq!(terrain.sample(1, 0), Some(1.0));
            assert_eq!(terrain.width(), 4);
            assert_eq!(record.height_grid().expect("the height grid").height(), 2);
            // The second grid is the material map and the third the flag map, both the world's size.
            let materials = record.materials().expect("a material map");
            assert_eq!((materials.width(), materials.height()), (4, 2));
            assert_eq!(materials.index_at(0, 0), Some(0));
            assert!(record.material_at(0, 0).is_some());
            let flags = record.flags().expect("a flag map");
            assert_eq!((flags.width(), flags.height()), (4, 2));
            assert_eq!(flags.byte_at(0, 0), Some(0));
            // The record's single slot is index 0; index 1 names nothing.
            assert_eq!(
                record.material_slot(0).map(TerrainSlot::path),
                Some("terrain_a_01")
            );
            assert!(record.material_slot(1).is_none());
            let grass = record.grass();
            assert_eq!(grass.version(), GRASS_VERSION);
            assert_eq!(grass.layers()[2].name(), "base/gfx/c.dds");
            assert_eq!(grass.layers()[2].width(), 1);
            assert_eq!(grass.layers()[2].block().len(), GRASS_BLOCK_BYTES);
            match record.tail_grid() {
                Some(tail) => {
                    assert_eq!(world_version, WORLD_VERSION_0E);
                    assert_eq!((tail.width(), tail.height()), (4, 2));
                    assert_eq!(tail.trailing(), 9);
                }
                None => assert_eq!(world_version, WORLD_VERSION_0D),
            }
        }
    }

    #[test]
    fn refuses_a_record_it_did_not_measure() {
        let bytes = record(WORLD_VERSION_0E, 2);
        let mut other = bytes.clone();
        other[0] = 7;
        assert!(matches!(
            WorldRecord::parse(&other),
            Err(WorldError::Category(7))
        ));
        let mut version = bytes.clone();
        version[0x0B] = 0x0C;
        assert!(matches!(
            WorldRecord::parse(&version),
            Err(WorldError::Version(0x0C))
        ));
        let mut entries = bytes.clone();
        entries[0x09] = 1;
        assert!(matches!(
            WorldRecord::parse(&entries),
            Err(WorldError::EntityEntries(1))
        ));
        // Losing the trailing grid of a 0x0E record leaves residue, not a silent accept.
        let trimmed = &bytes[..bytes.len() - 10];
        assert!(matches!(
            WorldRecord::parse(trimmed),
            Err(WorldError::Short { .. })
        ));
        // Truncation at any point is an error, never a panic.
        for cut in 0..bytes.len() {
            assert!(WorldRecord::parse(&bytes[..cut]).is_err());
        }
    }
}

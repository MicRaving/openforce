// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-map — the `.map` world document (WP-04a).
//!
//! One ChunkFile **v3** container serves both the game and the editor maps; the spec is
//! `docs/FORMATS.md` §6, including the `[RW]` corrigenda. This crate reads that container,
//! keeps **every chunk's decoded payload verbatim** (`AGENTS.md` section 1, "Original first": preserve what you do
//! not understand) and projects typed views over the parts the format documents.
//!
//! # Shape
//!
//! ```text
//! header   { magic 0xDD72DD12, version 3, fileType 1, firstSessionChunkCount, pad }
//! chunk    descriptor(16 B) + payload, repeated to EOF
//! ```
//!
//! The `firstSessionChunkCount` word is **informational only** — the container is parsed to
//! EOF by [`sf_io::chunkfile::ChunkFile`], and over the 181-map corpus it equals neither the
//! chunk total nor `1 + slot chunks` (see the census in `evidence/wave-c-04a-report.md`).
//!
//! # What is decoded, and what is not
//!
//! Decoded (typed accessors, re-encoded from their values): the tile layer (`0x2`), the
//! height-field rows (`0x6`), the placement families (`0xB`, `0xC`, `0x1D`, `0x1E`, `0x23`), the
//! per-cell scatter grid (`0x1F`) and its scatter table (`0x20`), the flagged-cell lists
//! (`0x2A`, `0x38`), the cell patches (`0x3C`), the region seeds (`0x28`), the start points
//! (`0x37`), the byte and clan lists (`0x2C`, `0x2E`), the map settings (`0x1F40`) and the
//! lightmap raster (`0x35`).
//!
//! **The scatter pair (`0x1F` + `0x20`).** The dense `0x1F` grid's byte at a cell is a
//! **record index** into the `0x20` table: the table is 255 records of **90 bytes**, and a
//! record holds 30 entry **ids** (the `u16` at `record + 2*i`) and 30 entry **weights** (the
//! `u8` at `record + 0x3C + i`). The grid is addressed at the engine's **1024 pitch**, so the
//! map's own cells occupy the `[0, side)` corner of it — over the corpus every non-zero grid
//! byte lies inside that corner. [`MapViews::scatter_record_at`] joins the two.
//! (`evidence/wave-ag-04-mapbytes.md`.)
//!
//! **The lightmap (`0x35`).** The payload closes as a prefix plus a terminal `u32 width,
//! u32 height` tuple plus `width·height·3` RGB bytes; **121 of the 181** corpus maps carry
//! exactly one, and all of them close on **128 × 128 × 3**. The raster does **not** scale with
//! the map (a 256², a 512² and a 1024² map carry the same block), so it is addressed at the
//! map's own scale-down — the frame at which the raster's uniform-colour region and the map's
//! void region agree (mean Jaccard 0.8629), and at no other (0.2398 shuffled, 0.5765
//! transposed, 0.0015 for the competing "it is the land" reading).
//!
//! **The prefix is a list of groups of labelled cells.** It closes as `group*` with
//! `group := u32 n, n × {u16 x, u16 y, u16 text_id}` (two UTF-16 tags per record in v4 chunks) in
//! **121 of 121** payloads with **zero bytes left over**; the third field is a **text id** whose 19
//! corpus values name the avatar races and the maps' sides, all **460** cells lie inside their own
//! map's corner and on land, and **97.6 %** of them are in the map's own `0x37` point list. What a
//! *group* denotes stays `unknown`, and **nothing consumes the chunk yet**.
//! (`evidence/wave-ak-04-mapbytes.md`, `evidence/wave-an-04-mapleft.md`.)
//!
//! **The byte list (`0x2C`) is the atmosphere's weather roulette.** The chunk is in **181 of
//! 181** corpus maps and closes in every one of them as a `u8 count` + `count` values; the
//! framing is attested by **two shipped readers** - the game v1.66 (`0x6AD100`, written at
//! `0x6AD460`) and the Editor v1.52 (`0x0066FAD0`, written at `0x0066FC70`). The map
//! constructor builds the atmosphere at map `+0x84`, the load driver `0x7286F0` loads the chunk
//! into it, and `0x6ACCF0` rolls it: a byte drawn uniformly from `0..100` is reduced by the
//! weights in order and the slot that catches the remainder is returned. That is why the values
//! **always sum to 100** (181 / 181), and the returned index selects one of the atmosphere's
//! ten weather entries in the atmosphere's own update (`0x8791B0`). **Which weather a slot
//! names is `unknown`** (the entries are built from game data); the documented `0x1F40` weather
//! byte is **refuted** as the slot index (114 / 149 even in range, 64 / 149 non-zero). [`ByteList::pick`]
//! is the shipped roulette. (`evidence/wave-ao-04-left.md`, `evidence/wave-al-04-2c.md`.)
//!
//! Kept **opaque and preserved**: the ground block (`0x3`), the map-info block (`0x4`), the
//! 48-byte block (`0x3B`, whose layout is unknown) and any chunk id outside the documented
//! inventory.
//!
//! # Preservation and round-trip
//!
//! [`MapDocument`] retains each chunk's payload, so `to_json` → `from_json` reproduces the
//! document exactly, and [`MapDocument::encode`] writes a container that decodes back to the
//! same payloads. [`MapDocument::encode_from_source`] goes further and re-emits the original
//! stored bytes (original zlib streams included), which is what proves nothing was lost.
//!
//! # Out of scope
//!
//! World *state* — visibility, fog, unexplored territory — belongs to the simulation crate
//! (WP-09). Rendering the lightmap is a renderer obligation (WP-11). Map-save GD lanes are
//! WP-14. This crate reads and writes the document, nothing more.

pub mod base64;
mod cell;
mod census;
mod document;
pub mod ground;
mod ids;
mod json;
mod payload;
pub mod project;
mod views;
mod writer;
pub use cell::PackedCell;
pub use census::{census, MapCensus};
pub use document::{MapChunk, MapDocument, MapHeader, MapNote};
pub use ids::{
    chunk_label, record_size, ChunkKind, CHUNK_BRIDGE_CELLS, CHUNK_BYTE_LIST, CHUNK_CELL_PATCHES,
    CHUNK_CLAN_IDS, CHUNK_CREO, CHUNK_FLAGGED_CELLS, CHUNK_GROUND, CHUNK_LIGHTMAP, CHUNK_MAP_INFO,
    CHUNK_OBJECT, CHUNK_PORTAL, CHUNK_REGION_SEEDS, CHUNK_SCATTER, CHUNK_SCATTER_TABLE,
    CHUNK_SETTINGS, CHUNK_SLOT, CHUNK_SPECIAL, CHUNK_START_POINTS, CHUNK_TILE_LAYER,
    CHUNK_UNKNOWN_3B, CHUNK_WORLD_OBJECT, LEGACY_CHUNK_IDS, MAP_CONTAINER_VERSION, MAP_FILE_TYPE,
};
pub use json::JSON_SCHEMA;
pub use payload::{le_u16, le_u32, le_u8};
pub use views::{
    creo_record_sizes, is_documented, object_record_sizes, record_remainder,
    world_object_record_size, world_object_record_sizes, ByteList, CellPatch, CellPatchState,
    CountedBytes, CreoPlacement, FlaggedCell, Lightmap, LightmapPrefix, MapSettings, MapViews,
    Marker, ObjectPlacement, OpaqueBlock, PortalPlacement, RegionSeed, ScatterGrid, ScatterRecord,
    ScatterTable, SeatSections, SlotColumn, SparseScatterCell, SpecialPlacement, StartPoint,
    TileLayer, UndecodedChunk, WorldObjectPlacement, LIGHTMAP_MAX_SIDE, LOADER_SKIPPED_UNIT_IDS,
    MARKER_GROUP_LIMIT, MARKER_TAG_MAX, SCATTER_ENTRIES, SCATTER_GRID_PITCH, SCATTER_ID_RANGE,
    SCATTER_RECORD_SIZE, SCATTER_TABLE_RECORDS, SCATTER_WEIGHT_OFFSET, SPECIAL_OBJECT_IDS,
};
pub use writer::{
    is_compressed, ChunkEdit, MapEdit, MapWriter, WriteError, WriteReport, COMPRESSED_FLAG,
};

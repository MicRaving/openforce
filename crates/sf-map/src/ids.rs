// SPDX-License-Identifier: GPL-3.0-or-later
//! The documented chunk inventory (`docs/FORMATS.md` §6 plus the `[RW]` corrigenda).
//!
//! The ids are facts; the *sizes* are the documented reader lengths; the kind decides how a
//! chunk is projected ([`crate::views`]) and what stays opaque. Two legacy loaders exist in
//! the engine but no sample carries them — tolerated, never invented: [`LEGACY_CHUNK_IDS`].

/// Container version every `.map` uses.
pub const MAP_CONTAINER_VERSION: u32 = 3;
/// `fileType` in the header, every `.map`.
pub const MAP_FILE_TYPE: u32 = 1;

/// Main map data: `{u16 mapSize, u8, mapSize² heights}`. Sizes observed: 256 / 512 / 1024.
pub const CHUNK_TILE_LAYER: u16 = 0x2;
/// Ground block, read length 3,570 = 255×14 (cell semantics unknown — opaque).
pub const CHUNK_GROUND: u16 = 0x3;
/// Map-info block, read length 63 (opaque).
pub const CHUNK_MAP_INFO: u16 = 0x4;
/// Slot columns, base id; on disk `(slot << 16) | 6`, payload `mapSize × u16`.
pub const CHUNK_SLOT: u16 = 0x6;
/// Spawn/creo: 9 B (v1) / 10 B (v2) / 11 B (v3) `{u16 idLow, u16 idHigh, u16 x, u16 y, u8 a[, u8 b[, u8 c]]}`.
/// The version selects the size; the payload length does not (see `crate::document`).
pub const CHUNK_CREO: u16 = 0xB;
/// Unit/object: 13 B (v4) / 14 B (v5), selected by the chunk version. The leading pair is the
/// placement's map cell; `docs/FORMATS.md` §6's `[RW]` `{cellX, cellY, owner}` reading is
/// contradicted by measurement (ledger `WP9-3`) and the view keeps neutral word names.
pub const CHUNK_OBJECT: u16 = 0xC;
/// World-object placement, 8/12/14/16 B by version (v1–v3, v4, v5, v6); the version selects the
/// record size (`crate::views::world_object_record_size`). Type bands are wide.
pub const CHUNK_WORLD_OBJECT: u16 = 0x1D;
/// Special object: 9 B. The `+4` word is a chunk-2050 `ObjectID` from
/// `views::SPECIAL_OBJECT_IDS` (`0x301`, `0x303`..=`0x309`; `0x302` excluded), not a kind.
pub const CHUNK_SPECIAL: u16 = 0x1E;
/// Per-cell scatter-class index: dense 1024×1024 bytes (v2), sparse v1. The byte is a
/// **record index** into [`CHUNK_SCATTER_TABLE`], at the engine's 1024 pitch.
pub const CHUNK_SCATTER: u16 = 0x1F;
/// The scatter table the grid indexes into: 22,950 B = **255 records × 90 B**; a record holds
/// 30 entry ids (`u16` at `2*i`) and 30 entry weights (`u8` at `0x3C + i`).
pub const CHUNK_SCATTER_TABLE: u16 = 0x20;
/// Portals: 8 B `{u16 idLow, u16 idHigh, u16 x, u16 prop}`.
pub const CHUNK_PORTAL: u16 = 0x23;
/// Flagged cells (bridges/ramps): `{u16, u16}` records.
pub const CHUNK_BRIDGE_CELLS: u16 = 0x2A;
/// Byte list (`u8 count` + count bytes): the **weights of the atmosphere's weather
/// roulette**. The framing is attested by two shipped readers - the game v1.66 (`0x6AD100`,
/// written at `0x6AD460`) and the Editor v1.52 (`0x0066FAD0`, written at `0x0066FC70`) - and
/// over the 181-map corpus it closes in **181 / 181** maps; the values **always sum to 100**,
/// because the consumer (`0x6ACCF0`) rolls a byte uniformly from `0..100` and subtracts the
/// weights until one catches the roll. The selected index picks one of the atmosphere's ten
/// weather entries; **which weather a slot names is `unknown`**, and the `0x1F40` weather byte
/// is refuted as its index by measurement (`evidence/wave-ao-04-left.md`,
/// `evidence/wave-al-04-2c.md`).
pub const CHUNK_BYTE_LIST: u16 = 0x2C;
/// Clan id list (`u8 count` + count bytes).
pub const CHUNK_CLAN_IDS: u16 = 0x2E;
/// Flagged cells: `{u16, u16}` records.
pub const CHUNK_FLAGGED_CELLS: u16 = 0x38;
/// Region seed list: `u8 count` + 7-B records.
pub const CHUNK_REGION_SEEDS: u16 = 0x28;
/// Lightmap: a terminal `u32 w, u32 h` tuple + `w·h·3` RGB bytes, preceded by a **decoded**
/// prefix — a list of groups of `{u16 x, u16 y, u16 text_id}` records, each record carrying two
/// UTF-16 tags in v4. Measured over the 181-map corpus: 121 maps carry it, all of them close on
/// **128 × 128 × 3**, the prefix closes exactly in **121 / 121**
/// (`evidence/wave-an-04-mapleft.md`), and the raster does **not** scale with the map — it is
/// addressed at the map's own scale-down (`evidence/wave-ak-04-mapbytes.md`).
/// **No shipped reader exists in any version**, so nothing consumes it yet.
pub const CHUNK_LIGHTMAP: u16 = 0x35;
/// Map start points: `u32 count` + `{u16, u16, u32}` records.
pub const CHUNK_START_POINTS: u16 = 0x37;
/// Cell-flag patches: 5-B `{u8 v, u16 x, u16 y}` records.
pub const CHUNK_CELL_PATCHES: u16 = 0x3C;
/// 48-B block, 93 occurrences in the corpus; layout unknown → opaque.
pub const CHUNK_UNKNOWN_3B: u16 = 0x3B;
/// Map settings, optional (167/181): v1 u8 / v2 u8,u8 / v3 u8,u8,u16.
pub const CHUNK_SETTINGS: u16 = 0x1F40;

/// Engine loaders exist for these; no sample contains them.
pub const LEGACY_CHUNK_IDS: &[u16] = &[0x14, 0x22, 0x3A];

/// How a chunk is projected. `Opaque` chunks keep their payload verbatim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkKind {
    TileLayer,
    SlotColumn,
    Creo,
    Object,
    WorldObject,
    Special,
    ScatterGrid,
    ScatterTable,
    Portal,
    FlaggedCells,
    CountedBytes,
    RegionSeeds,
    StartPoints,
    CellPatches,
    Settings,
    Lightmap,
    Opaque,
}

/// The kind for a base chunk id (slot chunks carry id 6 in the low word).
pub fn kind_of(base_id: u16) -> Option<ChunkKind> {
    let k = match base_id {
        CHUNK_TILE_LAYER => ChunkKind::TileLayer,
        CHUNK_SLOT => ChunkKind::SlotColumn,
        CHUNK_CREO => ChunkKind::Creo,
        CHUNK_OBJECT => ChunkKind::Object,
        CHUNK_WORLD_OBJECT => ChunkKind::WorldObject,
        CHUNK_SPECIAL => ChunkKind::Special,
        CHUNK_SCATTER => ChunkKind::ScatterGrid,
        CHUNK_SCATTER_TABLE => ChunkKind::ScatterTable,
        CHUNK_PORTAL => ChunkKind::Portal,
        CHUNK_BRIDGE_CELLS | CHUNK_FLAGGED_CELLS => ChunkKind::FlaggedCells,
        CHUNK_BYTE_LIST | CHUNK_CLAN_IDS => ChunkKind::CountedBytes,
        CHUNK_REGION_SEEDS => ChunkKind::RegionSeeds,
        CHUNK_START_POINTS => ChunkKind::StartPoints,
        CHUNK_CELL_PATCHES => ChunkKind::CellPatches,
        CHUNK_SETTINGS => ChunkKind::Settings,
        CHUNK_LIGHTMAP => ChunkKind::Lightmap,
        CHUNK_GROUND | CHUNK_MAP_INFO | CHUNK_UNKNOWN_3B => ChunkKind::Opaque,
        _ => return None,
    };
    Some(k)
}

/// The documented record length for a chunk id, when the format states one.
pub fn record_size(base_id: u16) -> Option<usize> {
    let n = match base_id {
        CHUNK_CREO => 9,    // 10 in v2, 11 in v3 — resolved per chunk, not here
        CHUNK_OBJECT => 13, // 14 in v5 — resolved per chunk
        CHUNK_SPECIAL => 9,
        CHUNK_PORTAL => 8,
        CHUNK_BRIDGE_CELLS | CHUNK_FLAGGED_CELLS => 4,
        CHUNK_REGION_SEEDS => 7,
        CHUNK_START_POINTS => 8,
        CHUNK_CELL_PATCHES => 5,
        CHUNK_GROUND => 3570,
        CHUNK_MAP_INFO => 63,
        CHUNK_UNKNOWN_3B => 48,
        _ => return None,
    };
    Some(n)
}

/// A stable label for a base chunk id (the inventory name, or `hex` when unknown).
pub fn chunk_label(base_id: u16) -> String {
    let name = match base_id {
        CHUNK_TILE_LAYER => "tile layer",
        CHUNK_GROUND => "ground",
        CHUNK_MAP_INFO => "map_info",
        CHUNK_SLOT => "slot",
        CHUNK_CREO => "creo",
        CHUNK_OBJECT => "object",
        CHUNK_WORLD_OBJECT => "world_object",
        CHUNK_SPECIAL => "special",
        CHUNK_SCATTER => "scatter_grid",
        CHUNK_SCATTER_TABLE => "scatter_table",
        CHUNK_PORTAL => "portal",
        CHUNK_BRIDGE_CELLS => "bridge_cells",
        CHUNK_FLAGGED_CELLS => "flagged_cells",
        CHUNK_BYTE_LIST => "byte_list",
        CHUNK_CLAN_IDS => "clan_ids",
        CHUNK_REGION_SEEDS => "region_seeds",
        CHUNK_LIGHTMAP => "lightmap",
        CHUNK_START_POINTS => "start_points",
        CHUNK_CELL_PATCHES => "cell_patches",
        CHUNK_UNKNOWN_3B => "unknown_3b",
        CHUNK_SETTINGS => "settings",
        _ => return format!("0x{base_id:x}"),
    };
    name.to_string()
}

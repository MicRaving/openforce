// SPDX-License-Identifier: GPL-3.0-or-later
//! The engine's **mod-database loader**, re-measured from the golden binary.
//!
//! # Why this table exists
//!
//! The overlay used to compose *every* chunk a mod carried. The engine does not: its mod-DB
//! entry point `Eng_DbLocal_LoadModDatabase` (`0x0064C230`) calls a fixed sequence of loaders,
//! and a chunk id no loader opens is never read from the mod file. That is a behavioural fact,
//! not a policy, so the overlay gates on it.
//!
//! # Read semantics of this table
//!
//! * **Binary:** `SpellForce.exe`, SHA-256 `6e82cf2d…dec44`, 10,035,712 bytes, image base
//!   `0x00400000`.
//! * **The call sequence:** `0x0064C230` is 0x264 bytes long (prologue at `0x0064C230`, `ret 4`
//!   at `0x0064C494`). Between `0x0064C34A` and `0x0064C430` it makes **25 `call` instructions**
//!   to the loader addresses in [`MOD_DB_LOADER_STEPS`], after opening the mod CFF and before
//!   the `Release` at `0x0064C435`.
//! * **The chunk opens:** every callee's first `GetChunk` is a call to `0x007871E0` preceded by
//!   three pushes `version, 0` (subtype), `chunkId`. Each row's `version` was read from that
//!   push, and the subtype is `0` in all 27 opens. `0x0064BE70` makes three such probes
//!   (`0x07F9` v2, `0x07F9` v1, `0x07FA` v1); every other callee makes one or two
//!   (`0x07E0` is opened by two separate loaders, `0x0064D500` and `0x0064A760`).
//! * **25 calls → 27 opens**, which is why the table has 27 rows and 26 unique
//!   `(chunk_id, version)` pairs (`0x07E0` v3 appears twice).
//!
//! # What is measured here, and what is not
//!
//! * **Measured in this table:** the chunk ids, the versions, the subtype `0`, the loader address
//!   and the *width* of the key each loader reads. The width is visible in the loader itself:
//!   `0x0064B810` (item sets) and `0x0064DB90` (XP table) insert through `std::map` helpers whose
//!   comparisons are byte-wide (`mov (%edi),%bl` / `cmp %bl,0xE(%edx)` at `0x0063F689` and
//!   `0x0063F719`); `0x0064C680` and `0x0064CF90` insert through helpers that compare a full
//!   `dword` (`cmp %edi,0x10(%edx)` at `0x0064C6A0`-region / `0x006402F0`); the rest compare a
//!   `word`.
//! * **Corrected against the peer model:** `0x07DE` (`item_spells`) is keyed by a **`u16` at
//!   offset 0**, not the `u32` the `[RW]` loader train lists. `0x0064B8D0` loads the key with
//!   `movzwl -0x1C(%ebp),%esi` (`0x0064B96A`) and compares it as a 16-bit map key
//!   (`cmp %esi,0x10(%ecx)` at `0x0064B980`). Our first-field rule was right for this chunk and
//!   the peer table was not.
//! * **Not measured here:** the record strides are the parsers' business (`sf-data`'s field maps),
//!   and the two `0x07E0` passes' language filter is not modelled by this crate (the overlay
//!   merges by the declared key and keeps every record). The `handle` row is recorded because it
//!   is a real second key field the engine uses; the overlay does not act on it (see the module
//!   doc of [`crate::overlay`]).

/// The kind of key a loader reads from the front of a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoaderKey {
    /// `u8` at offset 0.
    U8,
    /// `u16` at offset 0.
    U16,
    /// `u32` at offset 0.
    U32,
    /// The 50-byte handle field at offset 4, compared by the engine as a NUL-terminated wide
    /// string (`0x0064A760`, the second `0x07E0` pass). Not a record identity on its own.
    Handle,
}

/// One loader call in `Eng_DbLocal_LoadModDatabase`, expanded to one chunk open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoaderStep {
    pub chunk_id: u16,
    /// The version the loader's `GetChunk` asks for.
    pub version: u16,
    /// The key width the loader's insert reads.
    pub key: LoaderKey,
    /// The loader function in the golden image.
    pub loader: u32,
    /// The `[RW]` loader name, kept for cross-reference with `rewrite/docs/61_*` and
    /// `rewrite/src/data/src/mod_cff.cpp`. Names are cited, not invented here.
    pub name: &'static str,
}

/// Every chunk open the engine's mod-database loader performs, in call order
/// (`0x0064C230`, 25 calls at `0x0064C34A`…`0x0064C430`, 27 opens).
pub const MOD_DB_LOADER_STEPS: &[LoaderStep] = &[
    LoaderStep {
        chunk_id: 2002,
        version: 3,
        key: LoaderKey::U16,
        loader: 0x0064_D3D0,
        name: "Eng_DbLocal_LoadSpells",
    },
    LoaderStep {
        chunk_id: 2054,
        version: 5,
        key: LoaderKey::U16,
        loader: 0x0064_D1C0,
        name: "Eng_DbLocal_LoadSpellLines",
    },
    LoaderStep {
        chunk_id: 2003,
        version: 4,
        key: LoaderKey::U16,
        loader: 0x0064_BC00,
        name: "Eng_DbLocal_LoadItems",
    },
    LoaderStep {
        chunk_id: 2017,
        version: 1,
        key: LoaderKey::U16,
        loader: 0x0064_B640,
        name: "Eng_DbLocal_LoadItemConditions",
    },
    LoaderStep {
        chunk_id: 2072,
        version: 1,
        key: LoaderKey::U8,
        loader: 0x0064_B810,
        name: "Eng_DbLocal_LoadItemSets",
    },
    LoaderStep {
        chunk_id: 2004,
        version: 1,
        key: LoaderKey::U16,
        loader: 0x0064_BA30,
        name: "Eng_DbLocal_LoadItemStats",
    },
    LoaderStep {
        chunk_id: 2015,
        version: 2,
        key: LoaderKey::U16,
        loader: 0x0064_BB20,
        name: "Eng_DbLocal_LoadItemWarStats",
    },
    LoaderStep {
        chunk_id: 2013,
        version: 1,
        key: LoaderKey::U16,
        loader: 0x0064_B460,
        name: "Eng_DbLocal_LoadItemChangeLists",
    },
    LoaderStep {
        chunk_id: 2014,
        version: 1,
        key: LoaderKey::U16,
        loader: 0x0064_B8D0,
        name: "Eng_DbLocal_LoadItemSpells",
    },
    LoaderStep {
        chunk_id: 2005,
        version: 9,
        key: LoaderKey::U16,
        loader: 0x0064_A2D0,
        name: "Eng_DbLocal_LoadCreos",
    },
    LoaderStep {
        chunk_id: 2006,
        version: 1,
        key: LoaderKey::U16,
        loader: 0x0064_9E10,
        name: "Eng_DbLocal_LoadCreoAbilities",
    },
    LoaderStep {
        chunk_id: 2067,
        version: 1,
        key: LoaderKey::U16,
        loader: 0x0064_A110,
        name: "Eng_DbLocal_LoadCreoSpells",
    },
    LoaderStep {
        chunk_id: 2016,
        version: 3,
        key: LoaderKey::U16,
        loader: 0x0064_D500,
        name: "Eng_DbLocal_LoadStrings",
    },
    LoaderStep {
        chunk_id: 2016,
        version: 3,
        key: LoaderKey::Handle,
        loader: 0x0064_A760,
        name: "Eng_DbLocal_LoadStringsLanguage",
    },
    LoaderStep {
        chunk_id: 2041,
        version: 2,
        key: LoaderKey::U16,
        loader: 0x0064_BE70,
        name: "Eng_DbLocal_LoadMerchantsAndItems",
    },
    LoaderStep {
        chunk_id: 2041,
        version: 1,
        key: LoaderKey::U16,
        loader: 0x0064_BE70,
        name: "Eng_DbLocal_LoadMerchantsAndItems",
    },
    LoaderStep {
        chunk_id: 2042,
        version: 1,
        key: LoaderKey::U16,
        loader: 0x0064_BE70,
        name: "Eng_DbLocal_LoadMerchantsAndItems",
    },
    LoaderStep {
        chunk_id: 2047,
        version: 1,
        key: LoaderKey::U16,
        loader: 0x0064_BCE0,
        name: "Eng_DbLocal_LoadMerchantModifiers",
    },
    LoaderStep {
        chunk_id: 2065,
        version: 1,
        key: LoaderKey::U16,
        loader: 0x0064_C4A0,
        name: "Eng_DbLocal_LoadObjectLoots",
    },
    LoaderStep {
        chunk_id: 2024,
        version: 8,
        key: LoaderKey::U16,
        loader: 0x0064_D970,
        name: "Eng_DbLocal_LoadUnits",
    },
    LoaderStep {
        chunk_id: 2040,
        version: 1,
        key: LoaderKey::U16,
        loader: 0x0064_D770,
        name: "Eng_DbLocal_LoadUnitLoots",
    },
    LoaderStep {
        chunk_id: 2048,
        version: 3,
        key: LoaderKey::U8,
        loader: 0x0064_DB90,
        name: "Eng_DbLocal_LoadXPTable",
    },
    LoaderStep {
        chunk_id: 2052,
        version: 2,
        key: LoaderKey::U32,
        loader: 0x0064_C680,
        name: "Eng_DbLocal_LoadPlatforms",
    },
    LoaderStep {
        chunk_id: 2053,
        version: 3,
        key: LoaderKey::U16,
        loader: 0x0064_CD80,
        name: "Eng_DbLocal_LoadPortals",
    },
    LoaderStep {
        chunk_id: 2061,
        version: 1,
        key: LoaderKey::U32,
        loader: 0x0064_CF90,
        name: "Eng_DbLocal_LoadQuests",
    },
    LoaderStep {
        chunk_id: 2062,
        version: 1,
        key: LoaderKey::U8,
        loader: 0x0064_9A90,
        name: "Eng_DbLocal_LoadAbilityConditions",
    },
    LoaderStep {
        chunk_id: 2029,
        version: 9,
        key: LoaderKey::U16,
        loader: 0x0064_9CB0,
        name: "Eng_DbLocal_LoadBuildingBases",
    },
];

/// Whether the engine's mod-database loader opens this chunk at this version.
///
/// Subtype is not a parameter because every attested `GetChunk` in the train passes `0`. The
/// overlay does **not** model the subtype gate: `sf_data::Table` does not carry the descriptor's
/// subtype, and no shipped mod chunk uses a non-zero one. That residual is named in
/// `evidence/wave-w-16-merge.md`, not silently dropped.
pub fn opens(chunk_id: u16, version: u16) -> bool {
    MOD_DB_LOADER_STEPS
        .iter()
        .any(|s| s.chunk_id == chunk_id && s.version == version)
}

/// Whether any loader in the train opens this chunk id, at any version.
pub fn opens_id(chunk_id: u16) -> bool {
    MOD_DB_LOADER_STEPS.iter().any(|s| s.chunk_id == chunk_id)
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The variable census: one row per chunk occurrence in a save's whole container tree.
//!
//! `docs/DECISIONS.md` D21c rules that a save may not be refused for being *wide*, and that
//! **every variable must be parsed** with unknown semantics labelled rather than dropped.
//! This module is that sentence as a measurement. A "variable" here is defined once, for
//! every number this module reports:
//!
//! > one **chunk occurrence** in the save's container tree — the file's own chunks, plus every
//! > chunk of every confirmed nested ChunkFile inside a `0x24`-family chunk.
//!
//! That is the unit the format itself is made of: the engine's save writer emits each stored
//! value through its save-stream API into a chunk, and the ChunkFile descriptor is the only
//! self-describing record a save carries. Every row is therefore *parsed* in the strict sense
//! — its id, slot, flags, version, stored length and decoded length are read, and its payload
//! is inflated — and each row is then either *interpreted* (this crate knows what the chunk
//! is) or carried as [`VariableSemantics::Unknown`] with nothing dropped:
//!
//! * [`VariableSemantics`] names the chunks this crate decodes: the save-name and save-info
//!   chunks, the hero block and its extra chunk, the two container roles, and — inside a
//!   container — the map path, the `0x1A/s0` lane, the `0x1A/s1` sector allocator, the `0x34`
//!   region tree, the `0x13` quest chunk, the `0x0010` unit-record stream, the `0x07D7`
//!   `InventoryEquip` table, the `0x0FA2` fog-of-war overlay (container-level only), the
//!   `0x1770` state-machine table (version 13) and — in a player database — the player record
//!   `0x07D0`, the
//!   spell inventory `0x07D8`, the spell book `0x07D9`, the per-character equipment `0x07DA`
//!   and spell memory `0x07DB`, the script variables `0x07F5`, the merchants `0x07F9` and
//!   their goods `0x07FA`. Each name points at the typed view that reads it.
//! * every other chunk keeps its descriptor and payload and is reported as `Unknown`. That is
//!   the honest answer for a chunk whose *id* is known but whose *layout* is not, and it is
//!   what makes "no variable was skipped" checkable instead of asserted.
//!
//! [`VariableCensus::groups`] is the **ranking**: the variables grouped by container role and
//! chunk id, so the report can say where the unknowns are instead of how many there are
//! (`evidence/wave-ak-05-variables.md`).
//!
//! The census never guesses a role from a slot number: a `0x24` container is the player
//! database when it holds the engine's `0x07D0 PlayerMain` or `0x07D7 InventoryEquip` chunk
//! and a map container when it holds a GD lane or a unit-record stream, whichever slot it sits
//! in. Two retail saves were measured with the DB in slot 1 (`evidence/wave-ai-05-savecontract.md`
//! §2), so the slot is demonstrably not the label.
//!
//! Nothing here writes, and nothing here moves the coverage map: an `Unknown` variable is
//! already preserved verbatim by the writer rule.

use sf_io::chunkfile::{nested_container_offset, ChunkDescriptor, ChunkFile};

use crate::gd::{GD_MAIN_CHUNK_ID, GD_MAIN_SLOT, GD_QUEST_CHUNK_ID, GD_UNIT_RECORD_CHUNK_ID};
use crate::gdoffsets::GD_OFFSETS_CHUNK_ID;
use crate::gdraster::GD_UNEXPLORED_CHUNK_ID;
use crate::gdstates::{GD_STATE_MACHINES_CHUNK_ID, GD_STATE_MACHINES_VERSION};
use crate::playerdb::{
    CHUNK_EQUIP_CHAR, CHUNK_INVENTORY_EQUIP, CHUNK_INVENTORY_SPELL, CHUNK_INVENTORY_SPELL_BOOK,
    CHUNK_MERCHANTS, CHUNK_MERCHANT_ITEMS, CHUNK_PLAYER_MAIN, CHUNK_SPELL_MEMORY,
};
use crate::save::{
    SaveFile, CHUNK_CHAR_EXTRA, CHUNK_CHAR_HERO, CHUNK_MAP_INFO, CHUNK_MAP_NESTED, CHUNK_MAP_PATH,
};
use crate::scriptvars::SCRIPT_VARS_CHUNK_ID;

/// How deep in the container tree a variable sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveDepth {
    /// A chunk of the save file itself.
    File,
    /// A chunk of a nested ChunkFile inside a `0x24`-family chunk.
    Container,
}

impl SaveDepth {
    /// The label the report uses.
    pub fn label(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Container => "container",
        }
    }
}

/// What this crate knows about a variable's semantics.
///
/// A named variant is a chunk whose typed view exists in this crate (the doc comment links
/// it); [`VariableSemantics::Unknown`] is a chunk that was read and carried but not
/// interpreted. `Unknown` is a status, not a failure: 71 of the 101 variables of a wide
/// retail map save are one, and 28,879 of the 35,230 variables of the wide retail
/// population are one (`evidence/wave-ak-05-variables.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VariableSemantics {
    /// `0x1C` at file depth: the save name ([`crate::SaveFile::map_name`]).
    SaveName,
    /// `0x2F`: the save-info block ([`crate::MapInfo`]).
    SaveInfo,
    /// `0x1B59`: a char save's hero block ([`crate::charsave::CharSave`]).
    HeroBlock,
    /// `0x1B5A`: `u32 n` + `n` 72-byte records (n = 0 in every retail file; SAVE-01), preserved.
    CharExtra,
    /// A `0x24` container holding the engine's player-DB tables ([`crate::PlayerDb`]).
    PlayerDbContainer,
    /// A `0x24` container holding a map's GD state ([`crate::GdMapView`]).
    MapContainer,
    /// A `0x24` container holding neither inventory (role not interpreted).
    UnlabelledContainer,
    /// Inside a container: `0x1C`, the map path ([`crate::GdMapView::map_path`]).
    MapPath,
    /// Inside a container: `0x1A` slot 0, the GD main lane ([`crate::GdMainLane`]).
    GdMainLane,
    /// Inside a container: `0x1A` slot 1, the sector allocator.
    ///
    /// The engine's sector allocator: it hands out the `Sector` word the main lane's cells
    /// carry (`docs/FORMATS.md` §5.2, the rewrite's wave-J finding). The chunk's internals
    /// are not decoded here.
    GdSectorAllocator,
    /// Inside a container: `0x34`, the map's region tree ([`crate::gdoffsets`]).
    GdOffsets,
    /// Inside a container: `0x13`, the quest state.
    ///
    /// Named by the parent knowledge base's map-save chunk list (`0x13 v1 quests`) and by
    /// the rewrite's own save-game playback note. The chunk's internals are not decoded here.
    GdQuests,
    /// Inside a container: `0x0010`, the unit-record stream ([`crate::gd`] reads its count,
    /// its cell pair, its handle and its `UnitID`, and no other byte).
    UnitRecords,
    /// Inside a container: `0x0FA2`, the fog-of-war overlay **`CDrwUnexplored`**
    /// ([`crate::gdraster::GdUnexplored`]).
    ///
    /// **Interpreted at the container level, not at the pixel level.** The typed view reads
    /// the 30-byte header, the four 1024 × 1024 planes and the five lists; the engine's own
    /// read sites give `plane[1]`/`plane[2]` the roles grey/alpha and `plane[0]` the level
    /// grid. What the level values and the pixels *mean* for the world is **not**
    /// interpreted, the five lists' meaning is unknown, and `plane[3]` is named for its
    /// provenance only (`u8@+0x18`). The `known` count moves here because a typed view now
    /// exists; the overlay's semantics are still not claimed
    /// (`evidence/wave-an-05-fog.md`).
    Unexplored,
    /// Inside a container: `0x1770`, the map's **GD state-machine table**
    /// ([`crate::gdstates::GdStateMachineTable`]).
    ///
    /// The typed view decodes the whole payload — every entry, machine, state, transition,
    /// condition and action — and it **closes exactly** on 681 of the population's 683
    /// chunks. The other two are chunk version 7, an older reader path with a shorter entry
    /// prefix; they are labelled `Unknown`, not claimed, because the version is read from the
    /// descriptor (`evidence/wave-ao-05-states.md` §4).
    ///
    /// **Named, and its record layout established.** The engine's reader (`0x8CFA10`) and
    /// writer (`0x8D1280`) define the framing, the state printer (`0x8EEA30`) names the
    /// states, and each condition/action class name is its RTTI class. What the individual
    /// words *mean* is still not claimed: they are exposed raw.
    GdStateMachines,
    /// Inside a container: `0x07D7`, the `InventoryEquip` table ([`crate::PlayerDb`]).
    InventoryEquip,
    /// Inside a player-DB container: `0x07D0`, the player record.
    ///
    /// The engine's `PlayerMain` chunk: the same hero record the char save's `0x1B59`
    /// carries, in the map save's shorter v5 form ([`crate::charsave::Hero`]).
    PlayerMain,
    /// Inside a player-DB container: `0x07F5`, the script-variable table
    /// ([`crate::scriptvars`]).
    PlayerScriptVars,
    /// Inside a player-DB container: `0x07D8`, the spell inventory.
    InventorySpell,
    /// Inside a player-DB container: `0x07D9`, the spell book.
    InventorySpellBook,
    /// Inside a player-DB container: `0x07DA` (any slot), the per-character equipment.
    EquipChar,
    /// Inside a player-DB container: `0x07DB` (any slot), the per-character spell memory.
    SpellMemory,
    /// Inside a player-DB container: `0x07F9`, the merchant list.
    Merchants,
    /// Inside a player-DB container: `0x07FA`, the merchant inventories.
    MerchantItems,
    /// Read and carried, semantics not interpreted.
    ///
    /// The distinction between this and a named variant matters for the counts: `is_known()`
    /// answers "does a typed view exist", not "do we know what this is", and conflating the
    /// two would inflate the interpreted total by payloads whose layout is still open.
    /// `0x0FA2` left this variant when its container-level view landed ([`Self::Unexplored`]),
    /// and `0x1770` left it when its record layout closed ([`Self::GdStateMachines`]); each
    /// keeps its residual stated in its own doc comment.
    Unknown,
}

impl VariableSemantics {
    /// Whether this crate interprets the chunk (its typed view exists).
    pub fn is_known(self) -> bool {
        self != Self::Unknown
    }

    /// The label the report uses.
    pub fn label(self) -> &'static str {
        match self {
            Self::SaveName => "save_name",
            Self::SaveInfo => "save_info",
            Self::HeroBlock => "hero_block",
            Self::CharExtra => "char_extra",
            Self::PlayerDbContainer => "player_db_container",
            Self::MapContainer => "map_container",
            Self::UnlabelledContainer => "unlabelled_container",
            Self::MapPath => "map_path",
            Self::GdMainLane => "gd_main_lane",
            Self::GdSectorAllocator => "gd_sector_allocator",
            Self::GdOffsets => "gd_offsets",
            Self::GdQuests => "gd_quests",
            Self::UnitRecords => "unit_records",
            Self::Unexplored => "unexplored",
            Self::GdStateMachines => "gd_state_machines",
            Self::InventoryEquip => "inventory_equip",
            Self::PlayerMain => "player_main",
            Self::PlayerScriptVars => "player_script_vars",
            Self::InventorySpell => "inventory_spell",
            Self::InventorySpellBook => "inventory_spell_book",
            Self::EquipChar => "equip_char",
            Self::SpellMemory => "spell_memory",
            Self::Merchants => "merchants",
            Self::MerchantItems => "merchant_items",
            Self::Unknown => "unknown",
        }
    }
}

/// Which container a variable sits in, for the ranking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum VariableGroupRole {
    /// The save file's own chunks.
    File,
    /// The player database container.
    PlayerDb,
    /// A map (GD) container.
    Map,
    /// A container whose role was not interpreted.
    Unlabelled,
}

impl VariableGroupRole {
    /// The label the report uses.
    pub fn label(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::PlayerDb => "player_db",
            Self::Map => "map",
            Self::Unlabelled => "unlabelled",
        }
    }
}

/// One group of variables: a container role and a chunk id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VariableGroup {
    /// Which container the group sits in.
    pub role: VariableGroupRole,
    /// The full v3 id word (slot in the high half).
    pub chunk_id: u32,
    /// The low half of `chunk_id`.
    pub base_id: u16,
    /// The high half of `chunk_id`.
    pub slot: u16,
    /// How many variables the group holds.
    pub variables: usize,
    /// How many of them are still `unknown`.
    pub unknown: usize,
    /// How many decoded bytes the group holds.
    pub decoded_bytes: u64,
}

/// One chunk occurrence, parsed: the descriptor's own fields, the byte counts and the label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveVariable {
    /// Whether this is a file chunk or a chunk of a nested container.
    pub depth: SaveDepth,
    /// The outer chunk the container was found in, for a [`SaveDepth::Container`] row.
    pub container: Option<u32>,
    /// The full v3 id word (slot in the high half).
    pub chunk_id: u32,
    /// High half of `chunk_id`.
    pub slot: u16,
    /// Low half of `chunk_id`.
    pub base_id: u16,
    /// Chunk flags; bit 0 means the stored payload is zlib.
    pub flags: u16,
    /// Chunk format version.
    pub version: u16,
    /// Stored (on-disk) payload length.
    pub stored_bytes: usize,
    /// Decoded (inflated) payload length.
    pub decoded_bytes: usize,
    /// Whether the payload decoded (inflated to its declared size). A container chunk whose
    /// stream does not inflate is a `false` here and a refusal at the container layer, never
    /// a silent zero length.
    pub decoded: bool,
    /// What this crate knows about the chunk.
    pub semantics: VariableSemantics,
}

impl SaveVariable {
    fn from_descriptor(
        depth: SaveDepth,
        container: Option<u32>,
        descriptor: &ChunkDescriptor,
        decoded: Option<usize>,
        semantics: VariableSemantics,
    ) -> Self {
        Self {
            depth,
            container,
            chunk_id: descriptor.id,
            slot: descriptor.slot(),
            base_id: descriptor.base_id(),
            flags: descriptor.flags,
            version: descriptor.version,
            stored_bytes: usize::try_from(descriptor.data_size).unwrap_or(usize::MAX),
            decoded_bytes: decoded.unwrap_or_else(|| {
                usize::try_from(descriptor.decompressed_size).unwrap_or(usize::MAX)
            }),
            decoded: decoded.is_some(),
            semantics,
        }
    }
}

/// The census of one save: the variables, and the containers they were reached through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariableCensus {
    /// Every chunk occurrence, file chunks first (file order), then each container's chunks
    /// in container order.
    pub variables: Vec<SaveVariable>,
    /// How many `0x24`-family chunks held a confirmed nested ChunkFile.
    pub containers: usize,
    /// How many `0x24`-family chunks did **not** hold one. A container that does not parse is
    /// counted here, so it cannot vanish from the census.
    pub unparsed_containers: usize,
}

impl VariableCensus {
    /// Every variable, parsed.
    pub fn total(&self) -> usize {
        self.variables.len()
    }

    /// Variables whose semantics this crate interprets.
    pub fn known(&self) -> usize {
        self.variables
            .iter()
            .filter(|v| v.semantics.is_known())
            .count()
    }

    /// Variables that were parsed and carried but not interpreted (D21c's `unknown`).
    pub fn unknown(&self) -> usize {
        self.total().saturating_sub(self.known())
    }

    /// Variables whose payload did not decode. Zero on every retail save measured; a
    /// non-zero value is a corrupt stream, not a wide file.
    pub fn undecoded(&self) -> usize {
        self.variables.iter().filter(|v| !v.decoded).count()
    }

    /// The container roles this save carries, in the order they occur, with their chunk
    /// counts: `(role, chunk count)`. A role that repeats (eight map containers) repeats here.
    pub fn containers_by_role(&self) -> Vec<(VariableSemantics, usize)> {
        let mut out: Vec<(VariableSemantics, usize)> = Vec::new();
        for variable in self
            .variables
            .iter()
            .filter(|v| v.depth == SaveDepth::File && v.base_id == CHUNK_MAP_NESTED)
        {
            let role = variable.semantics;
            out.push((role, self.inner_count(variable.chunk_id)));
        }
        out
    }

    /// The variables grouped by container role and chunk id, biggest group first.
    ///
    /// This is the ranking the evidence file quotes: where the un-interpreted variables
    /// actually sit. The order is by variable count, then by chunk id, so the ranking is
    /// deterministic and two runs of the census agree byte for byte.
    pub fn groups(&self) -> Vec<VariableGroup> {
        let mut roles: Vec<(u32, VariableGroupRole)> = Vec::new();
        for variable in self
            .variables
            .iter()
            .filter(|v| v.depth == SaveDepth::File && v.base_id == CHUNK_MAP_NESTED)
        {
            roles.push((variable.chunk_id, group_role(variable.semantics)));
        }
        let mut out: Vec<VariableGroup> = Vec::new();
        for variable in &self.variables {
            let role = match variable.depth {
                SaveDepth::File => VariableGroupRole::File,
                SaveDepth::Container => roles
                    .iter()
                    .find(|(id, _)| Some(*id) == variable.container)
                    .map(|(_, role)| *role)
                    .unwrap_or(VariableGroupRole::Unlabelled),
            };
            match out
                .iter_mut()
                .find(|g| g.role == role && g.chunk_id == variable.chunk_id)
            {
                Some(group) => {
                    group.variables += 1;
                    group.decoded_bytes += variable.decoded_bytes as u64;
                    if !variable.semantics.is_known() {
                        group.unknown += 1;
                    }
                }
                None => out.push(VariableGroup {
                    role,
                    chunk_id: variable.chunk_id,
                    base_id: variable.base_id,
                    slot: variable.slot,
                    variables: 1,
                    unknown: usize::from(!variable.semantics.is_known()),
                    decoded_bytes: variable.decoded_bytes as u64,
                }),
            }
        }
        out.sort_by(|a, b| {
            b.variables
                .cmp(&a.variables)
                .then_with(|| a.role.cmp(&b.role))
                .then_with(|| a.chunk_id.cmp(&b.chunk_id))
        });
        out
    }

    /// How many groups hold at least one `unknown` variable.
    pub fn unknown_groups(&self) -> usize {
        self.groups().iter().filter(|g| g.unknown > 0).count()
    }

    fn inner_count(&self, container: u32) -> usize {
        self.variables
            .iter()
            .filter(|v| v.container == Some(container))
            .count()
    }
}

/// The ranking role of a container, from the role the census gave it.
fn group_role(role: VariableSemantics) -> VariableGroupRole {
    match role {
        VariableSemantics::PlayerDbContainer => VariableGroupRole::PlayerDb,
        VariableSemantics::MapContainer => VariableGroupRole::Map,
        _ => VariableGroupRole::Unlabelled,
    }
}

/// Census one parsed save.
pub fn census(save: &SaveFile) -> VariableCensus {
    let mut variables = Vec::new();
    let mut containers = 0usize;
    let mut unparsed_containers = 0usize;
    // Container roles are decided before the file rows are stamped, because a `0x24` row's
    // label depends on what its inner container holds.
    let mut roles: Vec<(u32, Option<VariableSemantics>)> = Vec::new();
    for chunk in save.chunks.iter().filter(|c| c.base_id == CHUNK_MAP_NESTED) {
        let role = nested(&chunk.payload).map(|(_, container)| container_role(&container));
        match role {
            Some(_) => containers = containers.saturating_add(1),
            None => unparsed_containers = unparsed_containers.saturating_add(1),
        }
        roles.push((chunk.id, role));
    }
    for chunk in &save.chunks {
        let semantics = file_semantics(chunk.base_id, &roles, chunk.id);
        variables.push(SaveVariable {
            depth: SaveDepth::File,
            container: None,
            chunk_id: chunk.id,
            slot: chunk.slot,
            base_id: chunk.base_id,
            flags: chunk.flags,
            version: chunk.version,
            stored_bytes: usize::try_from(chunk.data_size).unwrap_or(usize::MAX),
            decoded_bytes: chunk.payload.len(),
            decoded: true,
            semantics,
        });
    }
    for chunk in save.chunks.iter().filter(|c| c.base_id == CHUNK_MAP_NESTED) {
        let Some((at, container)) = nested(&chunk.payload) else {
            continue;
        };
        let Some(inner) = chunk.payload.get(at..) else {
            continue;
        };
        let role = container_role(&container);
        for (index, descriptor) in container.chunks().iter().enumerate() {
            let decoded = container.payload_at(index, inner).ok().map(|p| p.len());
            variables.push(SaveVariable::from_descriptor(
                SaveDepth::Container,
                Some(chunk.id),
                descriptor,
                decoded,
                inner_semantics(role, descriptor),
            ));
        }
    }
    VariableCensus {
        variables,
        containers,
        unparsed_containers,
    }
}

/// A confirmed nested container inside a `0x24` payload: where it starts and the parsed
/// container. `None` when the payload carries none (the caller counts it, never drops it).
fn nested(payload: &[u8]) -> Option<(usize, ChunkFile)> {
    let at = nested_container_offset(payload)?;
    let inner = payload.get(at..)?;
    let container = ChunkFile::parse(inner).ok()?;
    Some((at, container))
}

/// A file-depth chunk's semantics.
fn file_semantics(
    base_id: u16,
    roles: &[(u32, Option<VariableSemantics>)],
    chunk_id: u32,
) -> VariableSemantics {
    let base = u32::from(base_id);
    if base == CHUNK_CHAR_HERO {
        return VariableSemantics::HeroBlock;
    }
    if base == CHUNK_CHAR_EXTRA {
        return VariableSemantics::CharExtra;
    }
    if base == CHUNK_MAP_INFO {
        return VariableSemantics::SaveInfo;
    }
    // The same id in a save file is the save name (`0x1C`); inside a container it is the map
    // path, which `inner_semantics` labels.
    if base_id == CHUNK_MAP_PATH {
        return VariableSemantics::SaveName;
    }
    if base_id == CHUNK_MAP_NESTED {
        return roles
            .iter()
            .find(|(id, _)| *id == chunk_id)
            .and_then(|(_, role)| *role)
            .unwrap_or(VariableSemantics::Unknown);
    }
    VariableSemantics::Unknown
}

/// A container-depth chunk's semantics.
///
/// The role of the container decides how a chunk id is read: the player database's ids are
/// the engine's SFCFF chunk ids (so `0x07D8` is the spell inventory in *any* slot), while a
/// map container's ids are the GD lane family's own. Everything the evidence does not name
/// stays [`VariableSemantics::Unknown`] with its descriptor and payload carried.
fn inner_semantics(role: VariableSemantics, descriptor: &ChunkDescriptor) -> VariableSemantics {
    let (base, slot) = (descriptor.base_id(), descriptor.slot());
    match (base, slot) {
        (CHUNK_MAP_PATH, 0) => return VariableSemantics::MapPath,
        (GD_MAIN_CHUNK_ID, GD_MAIN_SLOT) => return VariableSemantics::GdMainLane,
        (GD_MAIN_CHUNK_ID, 1) => return VariableSemantics::GdSectorAllocator,
        (GD_OFFSETS_CHUNK_ID, _) => return VariableSemantics::GdOffsets,
        (GD_QUEST_CHUNK_ID, _) => return VariableSemantics::GdQuests,
        (GD_UNIT_RECORD_CHUNK_ID, _) => return VariableSemantics::UnitRecords,
        (GD_UNEXPLORED_CHUNK_ID, _) => return VariableSemantics::Unexplored,
        (GD_STATE_MACHINES_CHUNK_ID, _) => {
            // Only version 13 is the layout this crate decodes. The two version-7 chunks of
            // the wide population are a different reader path, so they stay `Unknown`
            // instead of being called interpreted (`evidence/wave-ao-05-states.md`).
            if descriptor.version == GD_STATE_MACHINES_VERSION {
                return VariableSemantics::GdStateMachines;
            }
        }
        (CHUNK_INVENTORY_EQUIP, 0) => return VariableSemantics::InventoryEquip,
        _ => {}
    }
    if role == VariableSemantics::PlayerDbContainer {
        match base {
            CHUNK_PLAYER_MAIN => return VariableSemantics::PlayerMain,
            CHUNK_INVENTORY_SPELL => return VariableSemantics::InventorySpell,
            CHUNK_INVENTORY_SPELL_BOOK => return VariableSemantics::InventorySpellBook,
            CHUNK_EQUIP_CHAR => return VariableSemantics::EquipChar,
            CHUNK_SPELL_MEMORY => return VariableSemantics::SpellMemory,
            SCRIPT_VARS_CHUNK_ID => return VariableSemantics::PlayerScriptVars,
            CHUNK_MERCHANTS => return VariableSemantics::Merchants,
            CHUNK_MERCHANT_ITEMS => return VariableSemantics::MerchantItems,
            _ => {}
        }
    }
    VariableSemantics::Unknown
}

/// What a nested container is, decided on the chunk ids it holds — never on the slot number,
/// which the retail population demonstrably does not use as a role label.
fn container_role(container: &ChunkFile) -> VariableSemantics {
    let has = |id: u16| container.chunks().iter().any(|d| d.base_id() == id);
    if has(CHUNK_PLAYER_MAIN) || has(CHUNK_INVENTORY_EQUIP) {
        VariableSemantics::PlayerDbContainer
    } else if has(GD_MAIN_CHUNK_ID) || has(GD_UNIT_RECORD_CHUNK_ID) {
        VariableSemantics::MapContainer
    } else {
        VariableSemantics::UnlabelledContainer
    }
}

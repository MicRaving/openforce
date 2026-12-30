// SPDX-License-Identifier: GPL-3.0-or-later
//! The per-map platform dump (CAMPAIGN-01-08/-09, SAVE-01-T8).
//!
//! The engine writes one dump per visited map to `save\temp\<map stem>.sav` when the player
//! leaves it and overlays that dump on the fresh `.map` when the player comes back. OpenForce
//! keeps the same thing in memory for the session and in its own saves: a [`PlatformDump`] is the
//! map's dynamic state in the engine's chunk form - the figure stream, the cell array, the clock
//! and random stream, the buildings, the RTS players/slots/queues, the deposits and the strategy
//! AI - plus the parts OpenForce owns: the host's script state machines and the fog.
//!
//! **Capture.** A dump is built the way a fresh save's platform dump is built (`fresh::dump_chunks`)
//! and then corrected from the live world: the building table from the world's records (so a
//! building placed after the map was built is in it), the queues, and the figures without the
//! player's avatar - the avatar is the player database and is recreated on arrival
//! (CAMPAIGN-01-10/-12).
//!
//! **Restore.** The caller builds the map from its `.map` (terrain and placements) and then
//! [`apply`] overlays the dump in the engine's order (SAVE-01-09): cells, clock, figures,
//! buildings, RTS state, deposits, AI. The avatar is not in the dump; the caller places it from
//! the carried player state at the arrival cell. The script machines and the fog are restored by
//! the app, which owns the script host and the view.
//!
//! **Storage.** A dump is a self-describing byte image ([`PlatformDump::encode`]). Saves carry the
//! set in an OpenForce-owned trailer after the engine's list in outer chunk `0x1B5A`; the engine
//! reads the list's own count and never asks for the trailer's bytes (SAVE-01-T8, owner check
//! pending like the AI trailer of SAVE-01-T7). A save that is loaded and resaved unchanged keeps
//! the source's payload word for word.

use std::io::{Read, Write};

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;

use sf_data::Database;
use sf_game::fog::FogOfWar;
use sf_game::savegame::{self, FigureStream};
use sf_game::World;
use sf_map::MapDocument;
use sf_save::gdstates::{GdStateMachineTable, GD_STATE_MACHINES_VERSION};
use sf_save::scriptvars::ScriptVarTable;
use sf_save::{Dump, SaveChunk, SaveFile};

use crate::fresh::{self, ChunkOut, FreshInputs, FreshSpec};
use crate::scripts::{encode_script_vars, QuestBook, ScriptChunks};
use crate::{rtssave, SaveGameError};

/// The dump image version this module writes. Version 2 tags the fog section with the version of
/// the fog image inside it ([`FOG_IMAGE_VERSION`]); version 1 dumps (saves written before) still
/// read, with the fog section taken as image version 1.
pub const PLATFORM_DUMP_VERSION: u16 = 2;
/// The oldest dump image version still read.
pub const PLATFORM_DUMP_VERSION_MIN: u16 = 1;
/// The version of `FogOfWar::encode`'s image as a dump carries it: the run-length states followed
/// by the lit and timer planes (planes optional). A fog image of another version is dropped with
/// a reported issue, never parsed as this one.
pub const FOG_IMAGE_VERSION: u16 = 1;
/// The outer save chunk the trailer follows (SAVE-01-03: `u32 n` + `n x 72` bytes).
pub const TRAILER_CHUNK: u16 = 0x1B5A;
/// The trailer's magic and version (the bytes after the engine's list).
pub const TRAILER_MAGIC: [u8; 4] = *b"OFD1";
/// Version 1 holds the dumps; version 2 adds the world extras image after them (`extras`).
pub const TRAILER_VERSION: u16 = 2;
/// The oldest trailer version still read.
const TRAILER_VERSION_MIN: u16 = 1;
/// A bound on the inflated trailer before allocating (the real set is a few MB per map).
const MAX_TRAILER_BYTES: usize = 256 << 20;
/// A bound on the dumps one trailer may hold.
const MAX_DUMPS: usize = 4096;
/// A bound on the chunks one dump may hold.
const MAX_CHUNKS: usize = 1024;
/// A bound on one chunk payload (a cell array of 4096 x 4096 cells is 80 MB).
const MAX_CHUNK_BYTES: usize = 96 << 20;

/// One chunk of a platform dump, in the engine's form: the id, its slot, the version the payload
/// is written at, and the decoded payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DumpChunk {
    pub id: u16,
    pub slot: u16,
    pub version: u16,
    /// Shared: the session and the application each keep the visited maps' dumps, and a clone
    /// of one holds the same bytes (PERF-01-93).
    pub payload: std::sync::Arc<Vec<u8>>,
}

impl DumpChunk {
    fn of(c: ChunkOut) -> Self {
        Self {
            id: c.id,
            slot: c.slot,
            version: c.version,
            payload: c.payload.into(),
        }
    }
}

/// A map's dynamic state, captured when the player leaves it (CAMPAIGN-01-08/-09).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformDump {
    /// [`PLATFORM_DUMP_VERSION`].
    pub version: u16,
    /// The map file's stem (`000_Greyfell`), the key a revisit looks the dump up by.
    pub stem: String,
    /// `GameData.cff` table 2052's platform number (Greyfell 63, Liannon 1).
    pub platform: u32,
    /// The map path the dump names (`map\Campaign\000_Greyfell.map`).
    pub map_path: String,
    /// The engine chunks [`apply`] reads.
    pub chunks: Vec<DumpChunk>,
    /// The host's script state at the capture (`0x1770` machines; the variables and the quest
    /// book are the player database's and ride in the carried player state).
    /// Shared: a clone of the dump (the session's and the application's copies) holds the one
    /// set of parsed tables (PERF-01-107).
    pub scripts: Option<std::sync::Arc<ScriptChunks>>,
    /// What the player had seen of the map (FOG-01).
    pub fog: Option<FogOfWar>,
    /// Each chest's items by object handle (LOOT-01-9).
    pub chests: Vec<(u16, Vec<u16>)>,
    /// Each corpse's items by figure handle.
    pub corpses: Vec<(u16, Vec<u16>)>,
}

/// Everything a capture reads besides the world.
pub struct Capture<'a> {
    pub world: &'a World,
    pub doc: &'a MapDocument,
    /// `GameData.cff`, for the object and building tables.
    pub database: Option<&'a Database>,
    /// The player's name (the hero block the figure defaults come from).
    pub player: &'a str,
    /// The map path as the dump spells it (`map\Campaign\000_Greyfell.map`).
    pub map_path: &'a str,
    /// Table 2052's platform number.
    pub platform: u32,
    /// The avatar figure, left out of the figure stream (the player carries it).
    pub avatar: Option<u16>,
    /// The host's script state, when it could be exported.
    pub scripts: Option<ScriptChunks>,
    pub fog: Option<FogOfWar>,
}

/// The map file's stem from a dump map path (`map\Campaign\000_Greyfell.map` -> `000_Greyfell`).
pub fn map_stem(map_path: &str) -> String {
    let file = map_path.rsplit(['\\', '/']).next().unwrap_or(map_path);
    let file = file.strip_suffix(".map").unwrap_or(file);
    let file = file.strip_suffix(".MAP").unwrap_or(file);
    file.to_string()
}

impl PlatformDump {
    /// The first chunk with this `(id, slot)`.
    pub fn chunk(&self, id: u16, slot: u16) -> Option<&DumpChunk> {
        self.chunks.iter().find(|c| c.id == id && c.slot == slot)
    }

    /// The script state a revisit restores: this map's machine table with the player database's
    /// live variables and quest book. The map host's own run state (the pump blob, a global
    /// variable) comes from the dump. `pump_var` is the name the script host stores it under.
    pub fn script_chunks(&self, player: &ScriptChunks, pump_var: &str) -> Option<ScriptChunks> {
        let map = self.scripts.as_ref()?;
        let mut vars = player.vars.clone();
        if let Some(pump) = map.vars.rows.iter().find(|r| r.name == pump_var) {
            // The host's run state is one global row; a stale copy of the player's rows in the
            // dump is not used (the live database wins).
            vars.rows.retain(|r| r.name != pump_var);
            vars.rows.push(pump.clone());
        }
        vars.rows
            .sort_by(|a, b| (a.player, &a.name).cmp(&(b.player, &b.name)));
        Some(ScriptChunks {
            machines: map.machines.clone(),
            vars,
            quests: player.quests.clone(),
        })
    }

    /// The effects the scripts had started on a map the original wrote (SAVE-01-T60), for the
    /// script host to go on with. Empty for a dump of ours: its host state holds them.
    pub fn script_effects(&self, world: &World) -> Vec<crate::ScriptEffect> {
        if self.chunk(crate::extras::DUMP_CHUNK, 0).is_some() {
            return Vec::new();
        }
        crate::retailstate::script_effects(&self.engine_dump(), world)
    }

    /// What the player had selected on a map the original wrote (SAVE-01-T61): chunk `0x1388` v2
    /// of the map's engine file. `None` for a dump of ours (it carries our extras) and one
    /// without the chunk.
    pub fn picked_selection(&self, world: &World, player: u16) -> Option<crate::Selected> {
        if self.chunk(crate::extras::DUMP_CHUNK, 0).is_some() {
            return None;
        }
        crate::retailselect::selection(&self.engine_dump(), world, player)
    }

    /// The six control groups of a map the original wrote (SAVE-01-T61), chunk `0x1389` v1 slots
    /// 2..=7; `None` for a dump of ours.
    pub fn picked_groups(&self, world: &World, player: u16) -> Option<Vec<Vec<u16>>> {
        if self.chunk(crate::extras::DUMP_CHUNK, 0).is_some() {
            return None;
        }
        Some(crate::retailselect::groups(
            &self.engine_dump(),
            world,
            player,
        ))
    }

    /// The dump as the engine's [`Dump`] view, for the modules that read chunks (`rtssave`, the
    /// AI). Only the fields those readers use are filled in.
    fn engine_dump(&self) -> Dump {
        Dump {
            outer_index: 0,
            file_name: format!("{}.sav", self.stem),
            chunks: self
                .chunks
                .iter()
                .map(|c| SaveChunk {
                    id: (u32::from(c.slot) << 16) | u32::from(c.id),
                    slot: c.slot,
                    base_id: c.id,
                    flags: 0,
                    data_size: u32::try_from(c.payload.len()).unwrap_or(u32::MAX),
                    version: c.version,
                    decompressed_size: 0,
                    payload_offset: 0,
                    payload: c.payload.to_vec(),
                })
                .collect(),
        }
    }

    /// The byte image a save's trailer carries.
    pub fn encode(&self) -> Result<Vec<u8>, SaveGameError> {
        let mut w = Writer::default();
        w.u16(self.version);
        w.wstr(&self.stem)?;
        w.u32(self.platform);
        w.wstr(&self.map_path)?;
        w.u32(u32::try_from(self.chunks.len()).map_err(|_| image("too many chunks"))?);
        for c in &self.chunks {
            w.u16(c.id).u16(c.slot).u16(c.version);
            w.bytes32(&c.payload)?;
        }
        match &self.scripts {
            Some(s) => {
                w.u8(1);
                let machines = s.machines.encode();
                let vars = encode_script_vars(&s.vars);
                let quests = s.quests.encode();
                w.bytes32(&machines)?;
                w.bytes32(&vars)?;
                w.bytes32(&quests)?;
            }
            None => {
                w.u8(0);
            }
        }
        match &self.fog {
            Some(fog) if self.version >= 2 => {
                w.u8(2);
                w.u16(FOG_IMAGE_VERSION);
                w.bytes32(&fog.encode())?;
            }
            Some(fog) => {
                w.u8(1);
                w.bytes32(&fog.encode())?;
            }
            None => {
                w.u8(0);
            }
        }
        write_lists(&mut w, &self.chests)?;
        write_lists(&mut w, &self.corpses)?;
        Ok(w.0)
    }

    /// The inverse of [`PlatformDump::encode`].
    pub fn decode(bytes: &[u8]) -> Result<Self, SaveGameError> {
        Self::decode_with(bytes, None)
    }

    /// [`PlatformDump::decode`] that keeps what decodes: the header and the engine chunks are
    /// required, but a script, fog or list section that does not read is dropped, one entry in
    /// the returned issues says which (REVISIT-001: one changed section must not cost a map its
    /// whole dump). `Err` only for a dump that is unusable altogether.
    pub fn decode_lossy(bytes: &[u8]) -> Result<(Self, Vec<String>), SaveGameError> {
        let mut issues = Vec::new();
        let dump = Self::decode_with(bytes, Some(&mut issues))?;
        Ok((dump, issues))
    }

    /// The decoder: strict without `issues`, lossy with it.
    fn decode_with(
        bytes: &[u8],
        mut issues: Option<&mut Vec<String>>,
    ) -> Result<Self, SaveGameError> {
        // A failing optional section: an error when strict, an issue and a default when lossy.
        fn keep<T: Default>(
            issues: &mut Option<&mut Vec<String>>,
            what: &str,
            got: Result<T, SaveGameError>,
        ) -> Result<T, SaveGameError> {
            match (got, issues.as_deref_mut()) {
                (Ok(v), _) => Ok(v),
                (Err(e), None) => Err(e),
                (Err(e), Some(list)) => {
                    list.push(format!("{what}: {e}"));
                    Ok(T::default())
                }
            }
        }
        let mut r = Reader { bytes, at: 0 };
        let version = r.u16().ok_or_else(|| image("no version word"))?;
        if !(PLATFORM_DUMP_VERSION_MIN..=PLATFORM_DUMP_VERSION).contains(&version) {
            return Err(image(&format!(
                "dump version {version}, this build reads {PLATFORM_DUMP_VERSION_MIN} to {PLATFORM_DUMP_VERSION}"
            )));
        }
        let stem = r.wstr().ok_or_else(|| image("no map stem"))?;
        let platform = r.u32().ok_or_else(|| image("no platform"))?;
        let map_path = r.wstr().ok_or_else(|| image("no map path"))?;
        let count = r.u32().ok_or_else(|| image("no chunk count"))? as usize;
        if count > MAX_CHUNKS {
            return Err(image(&format!("{count} chunks is above the bound")));
        }
        let mut chunks = Vec::with_capacity(count);
        for _ in 0..count {
            let id = r.u16().ok_or_else(|| image("chunk id cut short"))?;
            let slot = r.u16().ok_or_else(|| image("chunk slot cut short"))?;
            let version = r.u16().ok_or_else(|| image("chunk version cut short"))?;
            let payload = r
                .bytes32()
                .ok_or_else(|| image("chunk payload cut short"))?;
            chunks.push(DumpChunk {
                id,
                slot,
                version,
                payload: payload.into(),
            });
        }
        // The sections after the chunks. Each one that fails to read is dropped on its own when
        // lossy; a framing error (a length that runs past the image) ends the sections.
        let mut scripts = None;
        let mut fog = None;
        let mut chests = Vec::new();
        let mut corpses = Vec::new();
        let tail = (|| -> Result<(), SaveGameError> {
            let flag = r.u8().ok_or_else(|| image("no script flag"))?;
            match flag {
                0 => {}
                1 => {
                    let machines = r.bytes32().ok_or_else(|| image("machines cut short"))?;
                    let vars = r.bytes32().ok_or_else(|| image("vars cut short"))?;
                    let quests = r.bytes32().ok_or_else(|| image("quests cut short"))?;
                    scripts = keep(
                        &mut issues,
                        "the script state",
                        decode_scripts(&machines, &vars, &quests).map(Some),
                    )?;
                }
                other => return Err(image(&format!("script flag {other}"))),
            }
            match r.u8().ok_or_else(|| image("no fog flag"))? {
                0 => {}
                flag @ (1 | 2) => {
                    let image_version = if flag == 2 {
                        r.u16().ok_or_else(|| image("no fog image version"))?
                    } else {
                        1
                    };
                    let bytes = r.bytes32().ok_or_else(|| image("fog cut short"))?;
                    let read = if image_version == FOG_IMAGE_VERSION {
                        FogOfWar::decode(&bytes)
                            .map(Some)
                            .ok_or_else(|| image("the fog section is not a map"))
                    } else {
                        Err(image(&format!(
                            "fog image version {image_version}, this build reads {FOG_IMAGE_VERSION}"
                        )))
                    };
                    fog = keep(&mut issues, "the explored map", read)?;
                }
                other => return Err(image(&format!("fog flag {other}"))),
            }
            chests = read_lists(&mut r)?;
            corpses = read_lists(&mut r)?;
            if r.at != bytes.len() {
                return Err(image("bytes follow the dump"));
            }
            Ok(())
        })();
        if let Err(e) = tail {
            match issues {
                None => return Err(e),
                Some(list) => list.push(format!("the rest of the dump: {e}")),
            }
        }
        Ok(Self {
            version,
            stem,
            platform,
            map_path,
            chunks,
            scripts: scripts.map(std::sync::Arc::new),
            fog,
            chests,
            corpses,
        })
    }
}

fn image(what: &str) -> SaveGameError {
    SaveGameError::Chunk(format!("platform dump: {what}"))
}

fn decode_scripts(
    machines: &[u8],
    vars: &[u8],
    quests: &[u8],
) -> Result<ScriptChunks, SaveGameError> {
    let machines = GdStateMachineTable::decode(machines, GD_STATE_MACHINES_VERSION)
        .map_err(|e| image(&format!("state machines: {e}")))?;
    let vars =
        ScriptVarTable::decode(vars).map_err(|e| image(&format!("script variables: {e}")))?;
    let quests = QuestBook::decode(quests)?;
    Ok(ScriptChunks {
        machines,
        vars,
        quests,
    })
}

fn write_lists(w: &mut Writer, lists: &[(u16, Vec<u16>)]) -> Result<(), SaveGameError> {
    w.u32(u32::try_from(lists.len()).map_err(|_| image("too many list entries"))?);
    for (handle, items) in lists {
        w.u16(*handle);
        w.u16(u16::try_from(items.len()).map_err(|_| image("too many items in a list"))?);
        for item in items {
            w.u16(*item);
        }
    }
    Ok(())
}

fn read_lists(r: &mut Reader<'_>) -> Result<Vec<(u16, Vec<u16>)>, SaveGameError> {
    let count = r.u32().ok_or_else(|| image("no list count"))? as usize;
    if count > 1 << 16 {
        return Err(image("a list count is above the bound"));
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let handle = r.u16().ok_or_else(|| image("a list handle is cut short"))?;
        let n = usize::from(r.u16().ok_or_else(|| image("an item count is cut short"))?);
        let mut items = Vec::with_capacity(n);
        for _ in 0..n {
            items.push(r.u16().ok_or_else(|| image("an item is cut short"))?);
        }
        out.push((handle, items));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// capture
// ---------------------------------------------------------------------------------------------

/// Capture a map's dynamic state (CAMPAIGN-01-08): the dump chunks `fresh::dump_chunks` builds
/// from the live world, with the live buildings and the RTS queues, the figures without the
/// avatar, and the parts OpenForce owns.
///
/// For a map being left the caller has run `World::leave_map` first: whatever does not stay on the
/// map is out of the world by then, and a figure the pass handed to owner 0 is in the dump although
/// the scripts marked it `NotPersistant` (CAMPAIGN-01-24).
pub fn capture(input: Capture<'_>) -> Result<PlatformDump, SaveGameError> {
    let stem = map_stem(input.map_path);
    if stem.is_empty() {
        return Err(image("the map path names no file"));
    }
    let spec = FreshSpec {
        player: input.player.to_string(),
        map_path: input.map_path.to_string(),
        label: String::new(),
        timestamp: 0,
        avatar: input.avatar,
    };
    let fresh = FreshInputs {
        world: input.world,
        doc: input.doc,
        database: input.database,
        spec: &spec,
    };
    let mut chunks: Vec<DumpChunk> = fresh::dump_chunks(&fresh)?
        .into_iter()
        .map(DumpChunk::of)
        .collect();
    // The building table from the live records (a building placed after the map was built is not
    // in the map's `0x0B` list). The map's own records are part of `world.rts.records` once
    // `init_rts` ran.
    //
    // The live table is the state even when it is empty: a map whose last building fell has no
    // buildings, and the map's original list must not be written back (REVISIT-003). Only a world
    // that never had its RTS state set up (no catalog, no record) keeps the map's chunk.
    if rts_records_live(input.world) {
        let live_max = input.world.rts.records.keys().copied().max().unwrap_or(0);
        // The header word is the floor of the highest index ever used: the map's, when higher.
        let map_max = chunks
            .iter()
            .find(|c| c.id == 0x0A && c.slot == 0)
            .and_then(|c| rtssave::read_buildings(&c.payload).ok())
            .map_or(0, |(max_used, _)| max_used);
        set_chunk(
            &mut chunks,
            0x0A,
            0,
            11,
            rtssave::write_buildings(live_max.max(map_max), &input.world.rts.records),
        );
    }
    // The production queues of the monuments (fresh writes them empty).
    set_chunk(&mut chunks, 0x21, 0, 2, rtssave::write_queues(input.world));
    // The avatar is the player database, never part of the map's dump (CAMPAIGN-01-12).
    let left: Vec<u16> = input.avatar.into_iter().collect();
    if !left.is_empty() {
        if let Some(c) = chunks.iter_mut().find(|c| c.id == 0x10 && c.slot == 0) {
            if let Ok(mut stream) = FigureStream::parse(&c.payload) {
                for handle in &left {
                    stream.records.remove(handle);
                }
                c.payload = stream
                    .to_bytes()
                    .map_err(|e| image(&format!("figures: {e}")))?
                    .into();
            }
        }
    }
    // The formation chunk names members, so a figure the dump leaves out leaves the chunk too; the
    // respawn requests and order queues follow (r42; an empty image is no chunk).
    filter_formations(&mut chunks, &left);
    let image = crate::extras::capture_dump_without(input.world, &left);
    if !image.is_empty() {
        set_chunk(
            &mut chunks,
            crate::extras::DUMP_CHUNK,
            0,
            crate::extras::VERSION,
            image,
        );
    }
    let chests = input
        .world
        .loot
        .chests()
        .map(|(handle, items)| (handle, items.to_vec()))
        .collect();
    let corpses = input
        .world
        .loot
        .corpses()
        .map(|(handle, items)| (handle, items.to_vec()))
        .collect();
    Ok(PlatformDump {
        version: PLATFORM_DUMP_VERSION,
        stem,
        platform: input.platform,
        map_path: input.map_path.to_string(),
        chunks,
        scripts: input.scripts.map(std::sync::Arc::new),
        fog: input.fog,
        chests,
        corpses,
    })
}

/// The slots among `leaving` (figure slot, the unit it was made as) that still hold that figure,
/// living: a slot whose figure is gone or is another unit now (the slot was reused) is not one of
/// them. A dead one stays on the map with its corpse: the engine's loop takes the flag's figures
/// only while `flags & 10` is 0 (0x007270C0, CAMPAIGN-01-24).
pub fn not_kept_slots(world: &World, leaving: &[(u16, u16)]) -> Vec<u16> {
    leaving
        .iter()
        .filter(|(slot, unit)| {
            world.figure(*slot).is_some_and(|f| {
                let down = sf_game::figure::figure_flags::DEAD
                    | sf_game::figure::figure_flags::RESERVED_ONLY;
                !f.is_free() && f.unit_id == *unit && f.flags & down == 0
            })
        })
        .map(|(slot, _)| *slot)
        .collect()
}

/// The building table (`0x0A`, version 11) of the trailer's dump of the save's own current map,
/// when that dump was captured at the save's clock (REVISIT-004). Saves written before the live
/// building table went into the engine chunk (SAVE-01-R5, round 70) hold the map's original
/// building list there, so a burnt hut stood again after the load; the trailer of the same save
/// holds the live capture. The capture is the same instant as the engine chunks exactly when its
/// clock chunk reads the same step. `None` for a save with no trailer dump of the current map or
/// one captured at another time, which loads as before.
pub fn current_map_buildings(
    dumps: &[PlatformDump],
    map_path: &str,
    engine_step: u32,
) -> Option<Vec<u8>> {
    let stem = map_stem(map_path);
    let dump = dumps.iter().find(|d| d.stem.eq_ignore_ascii_case(&stem))?;
    let clock = dump.chunk(0x09, 0).filter(|c| c.version == 3)?;
    let (_, step) = savegame::read_clock(&clock.payload).ok()?;
    if step != engine_step {
        return None;
    }
    let chunk = dump.chunk(0x0A, 0).filter(|c| c.version == 11)?;
    Some(chunk.payload.to_vec())
}
/// Whether the world's building table is the live one: its RTS state was set up (`init_rts` gives
/// it the catalog and a record per building the map places) or it holds records. Then an empty
/// table means "no building stands", not "unknown, take the map's list" (REVISIT-003; the engine's
/// writer 0x006C7F10 walks the live records, SAVE-01-T10). The world has no flag of its own for
/// this, so the catalog stands for it.
pub(crate) fn rts_records_live(world: &World) -> bool {
    world.rts.catalog.is_some() || !world.rts.records.is_empty()
}
/// Drop the members a dump leaves out from its formation chunk (chunk `0x0E`, SAVE-01-R10): a
/// formation that loses all its members leaves the chunk, as if the world had never held it. A
/// payload this reader does not decode is carried as it is, like every other chunk it does not
/// read.
fn filter_formations(chunks: &mut Vec<DumpChunk>, left: &[u16]) {
    if left.is_empty() {
        return;
    }
    let Some(at) = chunks
        .iter()
        .position(|c| c.id == crate::CHUNK_FORMATIONS && c.slot == 0)
    else {
        return;
    };
    let version = chunks.get(at).map_or(0, |c| c.version);
    let Some(chunk) = chunks.get(at) else {
        return;
    };
    let Ok(mut table) = sf_game::savegame::FormationTable::decode(&chunk.payload, version) else {
        return;
    };
    for f in &mut table.formations {
        f.members.retain(|member, _| !left.contains(member));
    }
    table.formations.retain(|f| !f.members.is_empty());
    if table.formations.is_empty() {
        chunks.remove(at);
        return;
    }
    if let Ok(payload) = table.encode(version) {
        if let Some(c) = chunks.get_mut(at) {
            c.payload = payload.into();
        }
    }
}

fn set_chunk(chunks: &mut Vec<DumpChunk>, id: u16, slot: u16, version: u16, payload: Vec<u8>) {
    match chunks.iter_mut().find(|c| c.id == id && c.slot == slot) {
        Some(c) => {
            c.version = version;
            c.payload = payload.into();
        }
        None => chunks.push(DumpChunk {
            id,
            slot,
            version,
            payload: payload.into(),
        }),
    }
}

// ---------------------------------------------------------------------------------------------
// restore
// ---------------------------------------------------------------------------------------------

/// Overlay a dump on a world built from its `.map` (SAVE-01-09): the cell array, the clock and
/// random stream, the figures (replacing the map's placement), the building table, the RTS state
/// (players, slots, queues, deposits), the strategy AI and the loot. The avatar is not in the
/// dump; the caller places it from the carried player state.
///
/// `Err` means the dump could not be applied at all (the world may be half changed: build it
/// again). `Ok` holds one line per part that did not restore while the others did (REVISIT-006);
/// the caller must show them, an empty list is a complete restore.
pub fn apply(world: &mut World, dump: &PlatformDump) -> Result<Vec<String>, SaveGameError> {
    if !(PLATFORM_DUMP_VERSION_MIN..=PLATFORM_DUMP_VERSION).contains(&dump.version) {
        return Err(image(&format!(
            "dump version {} is not read, this build reads {} to {}",
            dump.version, PLATFORM_DUMP_VERSION_MIN, PLATFORM_DUMP_VERSION
        )));
    }
    let need = |id: u16, slot: u16, version: u16| -> Result<&DumpChunk, SaveGameError> {
        let c = dump
            .chunk(id, slot)
            .ok_or_else(|| image(&format!("no chunk 0x{id:02X} slot {slot}")))?;
        if c.version != version {
            return Err(image(&format!(
                "chunk 0x{id:02X} slot {slot} is version {}, version {version} is read",
                c.version
            )));
        }
        Ok(c)
    };
    savegame::read_cells(&mut world.grid, &need(0x1A, 0, 6)?.payload)
        .map_err(|e| image(&format!("cells: {e}")))?;
    world.rebuild_quads();
    // The work marks come back with the cell array (RTS-01-23).
    world.adopt_loaded_marks();
    let (rng, step) = savegame::read_clock(&need(0x09, 0, 3)?.payload)
        .map_err(|e| image(&format!("clock: {e}")))?;
    world.rng = rng;
    world.tick = u64::from(step);
    world.weather_roll = dump
        .chunk(crate::CHUNK_WEATHER, 0)
        .and_then(|c| c.payload.get(crate::WEATHER_ROLL_AT).copied())
        .unwrap_or(rng.words().0 as u8);
    // The weather scheduler's step words, when the chunk is readable (RENDER-03-19). The chunk
    // carries neither the map's roulette (chunk `0x2C`) nor the slot, so the world keeps its own.
    if let Some(c) = dump.chunk(crate::CHUNK_WEATHER, 0) {
        if let Ok((scheduler, roll)) = sf_game::savegame::read_weather(&c.payload) {
            savegame::apply_weather(&mut world.weather, &scheduler);
            world.weather_roll = roll;
        }
    }
    // The map's own population goes: the dump's figure table is the map's (SAVE-01-11).
    world.clear_figures();
    let stream = FigureStream::parse(&need(0x10, 0, 27)?.payload)
        .map_err(|e| image(&format!("figures: {e}")))?;
    savegame::apply_figures(world, stream).map_err(|e| image(&format!("figures: {e}")))?;
    // The delayed-event queue (chunk 0x27 v1, loader 0x006EF990): the records resume
    // their countdowns where the dump took them, as in a save load.
    if let Some(c) = dump
        .chunk(crate::CHUNK_DELAYED, 0)
        .filter(|c| c.version == 1)
    {
        world.set_delayed_events(savegame::read_delayed(&c.payload));
    }
    // The script conditions read the building table (SCRIPT-01-T3); the RTS records below are
    // the full ones.
    if let Some(c) = dump.chunk(0x0A, 0).filter(|c| c.version == 11) {
        world.buildings = sf_game::buildings::Buildings::from_save_chunk(&c.payload)
            .map_err(|e| image(&format!("buildings: {e}")))?;
    }
    let view = dump.engine_dump();
    // The dump's chest rows and store are the state (LOOT-01-10): the world's fresh roll from
    // the map gave every chest its mark and some items, and `set_chest_items` never removes a
    // mark, so clear them before the object table restores the dumped marks and the chest store
    // below restores the dumped contents (a looted chest stays dark, a placed empty one glows).
    world.loot.clear_chests();
    // The RTS records are independent of the rest of the dump (figures, machines' world, chests,
    // corpses, extras): one the reader refuses is reported and the rest is still restored,
    // never the whole map dropped silently (r67: a short player table did exactly that).
    // Each part the RTS reader refuses is named and the parts after it still restore (the
    // objects and gates, deposits, fields, workers, REVISIT-006); the caller shows the list.
    let mut problems = rtssave::apply_collecting(&view, world);
    // A map the original wrote says what was running in its own chunks; a dump of ours says it in
    // its extras chunk (SAVE-01-T60).
    let from_the_original = dump.chunk(crate::extras::DUMP_CHUNK, 0).is_none();
    if from_the_original {
        problems.extend(crate::retailstate::restore(&view, world));
    }
    // The formations (chunk 0x0E, 0x0070FB25), after the figures they name. The engine's loader
    // takes versions 4 and 3 and ignores other ones.
    if let Some(c) = dump
        .chunk(crate::CHUNK_FORMATIONS, 0)
        .filter(|c| c.version == 4 || c.version == 3)
    {
        match sf_game::savegame::FormationTable::decode(&c.payload, c.version) {
            Ok(table) => table.apply(world),
            Err(e) => problems.push(format!("the formations: {e}")),
        }
    }
    // After the figures and their clan bytes are in (SAVE-01-T7).
    let _ = crate::aisave::read(&view, world);
    for (handle, items) in &dump.chests {
        world.loot.set_chest_items(*handle, items.clone());
    }
    for (handle, items) in &dump.corpses {
        world.loot.set_corpse_items(*handle, items.clone());
    }
    // The controller's own stream is not in the chunks; a loaded game seeds it from the clock
    // (SAVE-01-T4).
    world.loot.rng = sf_game::loot::loot_stream(step as u16);
    // Workers' job records name their objects; the extra worker data follows from them (the
    // save's x-data is not needed for the gather chain).
    world.adopt_loaded_workers();
    // After the figures: the formations name them, the order queues hang on them.
    if let Some(c) = dump.chunk(crate::extras::DUMP_CHUNK, 0) {
        if let Err(e) = crate::extras::apply(world, &c.payload) {
            problems.push(format!("the respawns, formations and order queues: {e}"));
        }
    }
    // A figure whose unit knows spells but whose book the dump did not carry still reads its
    // unit's spells (r63, item 6). Books the dump restored are kept.
    world.learn_unit_spells();
    // After the dump's effect records: a finished building without its standing effect gets it
    // (EFFECT-02-10).
    world.start_standing_effects();
    Ok(problems)
}

// ---------------------------------------------------------------------------------------------
// the save trailer
// ---------------------------------------------------------------------------------------------

/// The dumps of the maps a retail save carries besides its current one (O5-4, SAVE-01-T53).
///
/// The engine writes the whole `save\temp\` folder of the game into a save: one `<map stem>.sav`
/// file per map the player has left, each holding the same engine chunks the current map's dump
/// holds, and the player database (`DB.sav`). OpenForce's own saves repeat the visited maps in
/// the `0x1B5A` trailer instead; a save that holds a map in the trailer takes that one (it is
/// OpenForce's later capture), every other engine file becomes a [`PlatformDump`] here: the
/// engine chunks as they are, the map's state machines from `0x1770` with the player database's
/// variables and quest book, the platform number the machines run on, and the chests and corpses
/// the player database's loot store holds for that platform. The fog is not read (the engine's
/// `0x0FA2` of a map the player left is the plane of the moment it was left; REVISIT-009).
/// Anything that does not read is left out of that map and named in `issues`.
pub fn retail_dumps(
    source: &SaveFile,
    current: &str,
    have: &[PlatformDump],
    issues: &mut Vec<String>,
) -> Vec<PlatformDump> {
    let db_name = crate::lootsave::db_dump_name(source);
    let db = db_name.as_ref().and_then(|n| source.dump(n).ok());
    let player = crate::scripts::player_tables_of(source);
    let read = |name: &str, issues: &mut Vec<String>| -> Option<PlatformDump> {
        if name.eq_ignore_ascii_case(current)
            || db_name
                .as_ref()
                .is_some_and(|d| d.eq_ignore_ascii_case(name))
        {
            return None;
        }
        let stem = name
            .strip_suffix(".sav")
            .or_else(|| name.strip_suffix(".SAV"))
            .unwrap_or(name)
            .to_string();
        if have.iter().any(|d| d.stem.eq_ignore_ascii_case(&stem)) {
            return None;
        }
        let Ok(dump) = source.dump(name) else {
            return None;
        };
        let Some(map_path) = dump
            .chunk(crate::CHUNK_MAP_PATH, 0)
            .and_then(|c| crate::read_wstr(&c.payload).ok())
        else {
            issues.push(format!("{stem}: the saved map has no map path (0x1C)"));
            return None;
        };
        let platform = crate::lootsave::platform_of(&dump);
        let scripts = match (dump.chunk(0x1770, 0), &player) {
            (Some(table), Ok((vars, quests))) => {
                match GdStateMachineTable::decode(&table.payload, table.version) {
                    Ok(machines) => Some(ScriptChunks {
                        machines,
                        vars: vars.clone(),
                        quests: quests.clone(),
                    }),
                    Err(e) => {
                        issues.push(format!("{stem}: the script machines (0x1770): {e}"));
                        None
                    }
                }
            }
            (None, _) => None,
            (Some(_), Err(e)) => {
                issues.push(format!("{stem}: the player's script state: {e}"));
                None
            }
        };
        let (chests, corpses) = match (&db, platform) {
            (Some(db), Some(p)) => crate::lootsave::store_loot_of(db, p),
            _ => (Vec::new(), Vec::new()),
        };
        let chunks = dump
            .chunks
            .into_iter()
            .map(|c| DumpChunk {
                id: c.base_id,
                slot: c.slot,
                version: c.version,
                payload: c.payload.into(),
            })
            .collect();
        Some(PlatformDump {
            version: PLATFORM_DUMP_VERSION,
            stem,
            platform: platform.unwrap_or(0),
            map_path,
            chunks,
            scripts: scripts.map(std::sync::Arc::new),
            fog: None,
            chests,
            corpses,
        })
    };
    // Each map the player left is inflated and read on a thread of its own
    // (PERF-01-99); the dumps and their issues are put together in the save's order.
    let names = source.dump_names();
    let read = &read;
    let results: Vec<(Option<PlatformDump>, Vec<String>)> = std::thread::scope(|scope| {
        let jobs: Vec<_> = names
            .iter()
            .map(|name| {
                scope.spawn(move || {
                    let mut said = Vec::new();
                    let dump = read(name, &mut said);
                    (dump, said)
                })
            })
            .collect();
        jobs.into_iter()
            .zip(&names)
            .map(|(job, name)| {
                job.join()
                    .unwrap_or_else(|_| (None, vec![format!("{name}: the saved map was not read")]))
            })
            .collect()
    });
    let mut out = Vec::new();
    for (dump, said) in results {
        issues.extend(said);
        out.extend(dump);
    }
    out
}

/// The length of the engine's list part of an outer `0x1B5A` payload: `u32 n`, then `n x 72`.
pub fn engine_list_len(payload: &[u8]) -> Option<usize> {
    let n = u32::from_le_bytes(payload.get(..4)?.try_into().ok()?) as usize;
    n.checked_mul(72)?
        .checked_add(4)
        .filter(|len| *len <= payload.len())
}

/// The dumps a save's outer `0x1B5A` payload carries after the engine's list. An empty list for a
/// payload that holds only the engine's part; `Err` for trailing bytes that are not our trailer.
pub fn read_trailer(payload: &[u8]) -> Result<Vec<PlatformDump>, SaveGameError> {
    read_trailer_parts(payload).map(|(dumps, _)| dumps)
}

/// [`read_trailer`] with the world extras image (empty for a version 1 trailer or none).
pub fn read_trailer_parts(payload: &[u8]) -> Result<(Vec<PlatformDump>, Vec<u8>), SaveGameError> {
    let Some((version, body)) = inflate_trailer(payload)? else {
        return Ok((Vec::new(), Vec::new()));
    };
    let mut r = Reader {
        bytes: &body,
        at: 0,
    };
    let count = r.u32().ok_or_else(|| image("no dump count"))? as usize;
    if count > MAX_DUMPS {
        return Err(image(&format!("{count} dumps is above the bound")));
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let len = r.u32().ok_or_else(|| image("no dump length"))? as usize;
        if len > MAX_CHUNK_BYTES * MAX_CHUNKS {
            return Err(image("a dump is above the size bound"));
        }
        let bytes = r.take(len).ok_or_else(|| image("a dump is cut short"))?;
        out.push(PlatformDump::decode(bytes)?);
    }
    let extras = if version >= 2 {
        r.bytes32()
            .ok_or_else(|| image("the extras image is cut short"))?
    } else {
        Vec::new()
    };
    if r.at != body.len() {
        return Err(image("bytes follow the dumps"));
    }
    Ok((out, extras))
}

/// What a save's trailer gave back when everything that reads is kept ([`read_trailer_lossy`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrailerRead {
    /// The dumps that decoded (a dump with a dropped section is among them).
    pub dumps: Vec<PlatformDump>,
    /// The world extras image, empty when none or when it did not read.
    pub extras: Vec<u8>,
    /// One line per piece of state that was lost, for the player: a whole trailer, a whole dump,
    /// or one section of one. Empty for a trailer that read completely or a save without one.
    pub issues: Vec<String>,
}

/// [`read_trailer_parts`] that never loses more than it must (REVISIT-001): each dump is length
/// framed, so one that does not decode costs only itself, and a dump whose script, fog or list
/// section does not read keeps its chunks. Everything dropped is named in
/// [`TrailerRead::issues`]; a map whose dump is gone rebuilds from its `.map` and its init
/// scripts on the next visit, which the player must be told.
pub fn read_trailer_lossy(payload: &[u8]) -> TrailerRead {
    let mut out = TrailerRead::default();
    let (version, body) = match inflate_trailer(payload) {
        Ok(Some(found)) => found,
        Ok(None) => return out,
        Err(e) => {
            out.issues.push(format!(
                "the visited maps' saved state could not be read, every map visited before this one starts over: {e}"
            ));
            return out;
        }
    };
    let mut r = Reader {
        bytes: &body,
        at: 0,
    };
    let Some(count) = r.u32().map(|n| n as usize).filter(|n| *n <= MAX_DUMPS) else {
        out.issues
            .push("the dump list of the visited maps is damaged; every map visited before this one starts over".into());
        return out;
    };
    let mut framed = true;
    for index in 0..count {
        let Some(bytes) = r
            .u32()
            .map(|n| n as usize)
            .filter(|n| *n <= MAX_CHUNK_BYTES * MAX_CHUNKS)
            .and_then(|n| r.take(n))
        else {
            let lost = count - index;
            out.issues.push(format!(
                "the saved state of {lost} visited map(s) is cut short and was lost; they start over"
            ));
            framed = false;
            break;
        };
        match PlatformDump::decode_lossy(bytes) {
            Ok((dump, issues)) => {
                for issue in issues {
                    out.issues.push(format!("{}: {issue}", dump.stem));
                }
                out.dumps.push(dump);
            }
            Err(e) => out.issues.push(format!(
                "the saved state of visited map #{} is unreadable and was lost, the map starts over: {e}",
                index + 1
            )),
        }
    }
    if framed && version >= 2 {
        match r.bytes32() {
            Some(extras) => out.extras = extras,
            None => out.issues.push(
                "the respawn, formation and order state of the world is cut short and was lost"
                    .into(),
            ),
        }
    }
    out
}

/// The inflated trailer body and its version; `None` for a payload that holds only the engine's
/// list.
fn inflate_trailer(payload: &[u8]) -> Result<Option<(u16, Vec<u8>)>, SaveGameError> {
    let at = engine_list_len(payload).ok_or_else(|| image("the 0x1B5A list is cut short"))?;
    if at == payload.len() {
        return Ok(None);
    }
    let rest = payload.get(at..).unwrap_or(&[]);
    if rest.get(..4) != Some(&TRAILER_MAGIC) {
        return Err(image(
            "the 0x1B5A payload has trailing bytes that are not our trailer",
        ));
    }
    let version = u16::from_le_bytes([
        *rest.get(4).ok_or_else(|| image("no trailer version"))?,
        *rest.get(5).ok_or_else(|| image("no trailer version"))?,
    ]);
    if !(TRAILER_VERSION_MIN..=TRAILER_VERSION).contains(&version) {
        return Err(image(&format!(
            "trailer version {version}, this build reads {TRAILER_VERSION_MIN} to {TRAILER_VERSION}"
        )));
    }
    let inflated = u32::from_le_bytes(
        rest.get(6..10)
            .ok_or_else(|| image("no trailer size"))?
            .try_into()
            .map_err(|_| image("trailer size"))?,
    ) as usize;
    if inflated > MAX_TRAILER_BYTES {
        return Err(image("the trailer is above the size bound"));
    }
    let compressed = rest.get(10..).ok_or_else(|| image("no trailer bytes"))?;
    let mut body = Vec::with_capacity(inflated.min(1 << 20));
    ZlibDecoder::new(compressed)
        .take(u64::try_from(inflated).unwrap_or(u64::MAX))
        .read_to_end(&mut body)
        .map_err(|e| image(&format!("trailer zlib: {e}")))?;
    if body.len() != inflated {
        return Err(image(&format!(
            "the trailer inflated to {} bytes, not {inflated}",
            body.len()
        )));
    }
    Ok(Some((version, body)))
}

/// The outer `0x1B5A` payload with the dumps appended after the engine's list. No dumps means
/// exactly the engine's bytes, so a save that never visited a second map is unchanged.
pub fn write_outer_payload(
    engine: &[u8],
    dumps: &[PlatformDump],
) -> Result<Vec<u8>, SaveGameError> {
    write_outer_payload_with(engine, dumps, &[])
}

/// [`write_outer_payload`] with the world extras image ([`crate::extras`]); no dumps and no image
/// means exactly the engine's bytes, an image alone writes a version 2 trailer.
pub fn write_outer_payload_with(
    engine: &[u8],
    dumps: &[PlatformDump],
    extras: &[u8],
) -> Result<Vec<u8>, SaveGameError> {
    if engine_list_len(engine).is_none() {
        return Err(image("the 0x1B5A list is cut short"));
    }
    if dumps.is_empty() && extras.is_empty() {
        return Ok(engine.to_vec());
    }
    let mut body = Vec::new();
    body.extend_from_slice(
        &u32::try_from(dumps.len())
            .map_err(|_| image("too many dumps"))?
            .to_le_bytes(),
    );
    for dump in dumps {
        let bytes = dump.encode()?;
        body.extend_from_slice(
            &u32::try_from(bytes.len())
                .map_err(|_| image("a dump is above 4 GiB"))?
                .to_le_bytes(),
        );
        body.extend_from_slice(&bytes);
    }
    let version = if extras.is_empty() {
        TRAILER_VERSION_MIN
    } else {
        body.extend_from_slice(
            &u32::try_from(extras.len())
                .map_err(|_| image("the extras image is above 4 GiB"))?
                .to_le_bytes(),
        );
        body.extend_from_slice(extras);
        TRAILER_VERSION
    };
    if body.len() > MAX_TRAILER_BYTES {
        return Err(image("the trailer is above the size bound"));
    }
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&body)
        .map_err(|e| image(&format!("trailer zlib: {e}")))?;
    let compressed = enc
        .finish()
        .map_err(|e| image(&format!("trailer zlib: {e}")))?;
    let mut out = engine.to_vec();
    out.extend_from_slice(&TRAILER_MAGIC);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(
        &u32::try_from(body.len())
            .map_err(|_| image("the trailer is above 4 GiB"))?
            .to_le_bytes(),
    );
    out.extend_from_slice(&compressed);
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// byte helpers
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn bytes32(&mut self, bytes: &[u8]) -> Result<&mut Self, SaveGameError> {
        self.u32(u32::try_from(bytes.len()).map_err(|_| image("a field is above 4 GiB"))?);
        self.0.extend_from_slice(bytes);
        Ok(self)
    }
    /// A saved string: `u32` UTF-16 unit count, then the units.
    fn wstr(&mut self, text: &str) -> Result<&mut Self, SaveGameError> {
        let units: Vec<u16> = text.encode_utf16().collect();
        self.u32(u32::try_from(units.len()).map_err(|_| image("a string is above 4 GiB"))?);
        for unit in units {
            self.u16(unit);
        }
        Ok(self)
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let out = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(out)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }
    fn u16(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_le_bytes([*b.first()?, *b.get(1)?]))
    }
    fn u32(&mut self) -> Option<u32> {
        let b = self.take(4)?;
        Some(u32::from_le_bytes([
            *b.first()?,
            *b.get(1)?,
            *b.get(2)?,
            *b.get(3)?,
        ]))
    }
    fn bytes32(&mut self) -> Option<Vec<u8>> {
        let n = self.u32()? as usize;
        if n > MAX_CHUNK_BYTES {
            return None;
        }
        self.take(n).map(<[u8]>::to_vec)
    }
    fn wstr(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        if n > 1 << 20 {
            return None;
        }
        let units = self.take(n.checked_mul(2)?)?;
        let units: Vec<u16> = units
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| {
                u16::from_le_bytes([
                    b.first().copied().unwrap_or(0),
                    b.get(1).copied().unwrap_or(0),
                ])
            })
            .collect();
        Some(String::from_utf16_lossy(&units))
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn dump(stem: &str, platform: u32) -> PlatformDump {
        PlatformDump {
            version: PLATFORM_DUMP_VERSION,
            stem: stem.to_string(),
            platform,
            map_path: format!("map\\Campaign\\{stem}.map"),
            chunks: vec![
                DumpChunk {
                    id: 0x09,
                    slot: 0,
                    version: 3,
                    payload: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 0, 0].into(),
                },
                DumpChunk {
                    id: 0x10,
                    slot: 0,
                    version: 27,
                    payload: vec![0; 6].into(),
                },
            ],
            scripts: None,
            fog: Some(FogOfWar::new(8)),
            chests: vec![(7, vec![100, 101]), (9, Vec::new())],
            corpses: vec![(11, vec![42])],
        }
    }

    #[test]
    fn a_dump_image_round_trips() {
        let dump = dump("000_Greyfell", 63);
        let bytes = dump.encode().unwrap();
        assert_eq!(PlatformDump::decode(&bytes).unwrap(), dump);
        assert!(PlatformDump::decode(&bytes[..bytes.len() - 1]).is_err());
        let mut long = bytes;
        long.push(0);
        assert!(PlatformDump::decode(&long).is_err());
    }

    #[test]
    fn the_trailer_follows_the_engine_list_and_round_trips() {
        let engine = vec![0u8; 4];
        let dumps = vec![dump("000_Greyfell", 63), dump("001_liannon", 1)];
        let payload = write_outer_payload(&engine, &dumps).unwrap();
        assert_eq!(engine_list_len(&payload), Some(4));
        assert_eq!(read_trailer(&payload).unwrap(), dumps);
        // No dumps: the engine's bytes alone.
        assert_eq!(write_outer_payload(&engine, &[]).unwrap(), engine);
        assert_eq!(read_trailer(&engine).unwrap(), Vec::new());
        // A retail payload with 0 records and no trailer yields no dumps.
        assert_eq!(read_trailer(&[0, 0, 0, 0]).unwrap(), Vec::new());
        // Trailing bytes that are not the trailer are refused by name, not guessed at.
        assert!(read_trailer(&[0, 0, 0, 0, 1, 2, 3]).is_err());
    }

    /// The byte offset of a dump image's fog flag: where an encoding without fog first differs
    /// from one with it.
    fn fog_flag_at(with: &PlatformDump) -> usize {
        let mut without = with.clone();
        without.fog = None;
        let (a, b) = (with.encode().unwrap(), without.encode().unwrap());
        a.iter().zip(&b).position(|(x, y)| x != y).unwrap()
    }

    #[test]
    fn a_dump_written_before_the_fog_version_still_reads() {
        // A save from before this change: dump image version 1, the fog flag 1 and no image
        // version word.
        let mut old = dump("000_Greyfell", 63);
        old.version = 1;
        let bytes = old.encode().unwrap();
        let at = fog_flag_at(&old);
        assert_eq!(bytes[at], 1, "the old layout");
        assert_eq!(PlatformDump::decode(&bytes).unwrap(), old);
        // The current writer tags the image.
        let new = dump("000_Greyfell", 63);
        let bytes = new.encode().unwrap();
        assert_eq!(bytes[fog_flag_at(&new)], 2);
        assert_eq!(PlatformDump::decode(&bytes).unwrap(), new);
        // Applying accepts both versions' dumps (the version gate is a range).
        assert!((PLATFORM_DUMP_VERSION_MIN..=PLATFORM_DUMP_VERSION).contains(&old.version));
    }

    #[test]
    fn a_fog_section_that_does_not_read_costs_only_the_fog() {
        let d = dump("000_Greyfell", 63);
        let at = fog_flag_at(&d);
        // (a) a fog image of a version this build does not know.
        let mut other = d.encode().unwrap();
        other[at + 1] = 9;
        assert!(PlatformDump::decode(&other).is_err(), "strict stays strict");
        let (kept, issues) = PlatformDump::decode_lossy(&other).unwrap();
        assert_eq!(kept.fog, None);
        assert_eq!(
            (kept.chunks, kept.chests, kept.corpses),
            (d.chunks.clone(), d.chests.clone(), d.corpses.clone())
        );
        assert_eq!(issues.len(), 1);
        assert!(issues[0].contains("fog image version 9"), "{issues:?}");
        // (b) an image that is not a map: its side word is zero.
        let mut broken = d.encode().unwrap();
        broken[at + 3 + 4] = 0;
        broken[at + 3 + 5] = 0;
        let (kept, issues) = PlatformDump::decode_lossy(&broken).unwrap();
        assert_eq!(kept.fog, None);
        assert_eq!(kept.chests, d.chests);
        assert!(issues[0].contains("explored map"), "{issues:?}");
        // (c) a clean dump reports nothing.
        let (clean, none) = PlatformDump::decode_lossy(&d.encode().unwrap()).unwrap();
        assert_eq!(clean, d);
        assert!(none.is_empty());
    }

    #[test]
    fn one_dump_that_does_not_read_costs_only_that_map() {
        let engine = vec![0u8; 4];
        let good_a = dump("000_Greyfell", 63);
        let mut bad = dump("001_liannon", 1);
        bad.version = 99;
        let good_b = dump("002_eloni", 2);
        let extras = vec![7, 7, 7];
        let payload =
            write_outer_payload_with(&engine, &[good_a.clone(), bad, good_b.clone()], &extras)
                .unwrap();
        // The strict reader loses all three; the lossy one loses the one.
        assert!(read_trailer_parts(&payload).is_err());
        let read = read_trailer_lossy(&payload);
        assert_eq!(read.dumps, vec![good_a, good_b]);
        assert_eq!(read.extras, extras, "the extras behind the dumps are kept");
        assert_eq!(read.issues.len(), 1, "{:?}", read.issues);
        assert!(read.issues[0].contains("#2"), "{:?}", read.issues);
        // A clean trailer and a save without one report nothing.
        let clean = write_outer_payload(&engine, &[dump("000_Greyfell", 63)]).unwrap();
        assert!(read_trailer_lossy(&clean).issues.is_empty());
        assert_eq!(read_trailer_lossy(&engine), TrailerRead::default());
    }

    #[test]
    fn a_damaged_trailer_is_reported_not_swallowed() {
        let engine = vec![0u8; 4];
        let payload = write_outer_payload(&engine, &[dump("000_Greyfell", 63)]).unwrap();
        // Cut inside the compressed body.
        let cut = &payload[..payload.len() - 6];
        assert!(read_trailer_parts(cut).is_err());
        let read = read_trailer_lossy(cut);
        assert!(read.dumps.is_empty());
        assert_eq!(read.issues.len(), 1, "{:?}", read.issues);
        // A trailer version of a newer build.
        let mut newer = payload.clone();
        newer[engine.len() + 4] = 9;
        let read = read_trailer_lossy(&newer);
        assert!(read.dumps.is_empty() && read.issues.len() == 1);
    }

    #[test]
    fn the_engine_list_length_is_read_from_its_count() {
        let mut payload = vec![1, 0, 0, 0];
        payload.extend_from_slice(&[0u8; 72]);
        assert_eq!(engine_list_len(&payload), Some(76));
        payload.push(9);
        assert_eq!(engine_list_len(&payload), Some(76));
        assert_eq!(engine_list_len(&payload[..40]), None);
    }

    #[test]
    fn the_map_stem_is_the_dump_key() {
        assert_eq!(map_stem("map\\Campaign\\000_Greyfell.map"), "000_Greyfell");
        assert_eq!(map_stem("map/campaign/001_liannon.map"), "001_liannon");
        assert_eq!(map_stem("001_liannon"), "001_liannon");
    }
}

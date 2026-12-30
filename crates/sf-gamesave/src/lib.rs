// SPDX-License-Identifier: GPL-3.0-or-later
//! `sf-gamesave` - an `sf_game::World` to and from a retail savegame (SAVE-01-T2).
//!
//! Loading follows the engine (SAVE-01-09): the retail `.map` builds the world first, then the
//! save's platform dump overlays the dynamic state - the cell array (`0x1A/s0`), the figures
//! (`0x10`, with their stored quad routes), the formations (`0x0E`, FORMATION-01-02), the clock
//! and random stream (`0x09`), the object table (`0x12`, [`objsave`]) and the strategy AI (`0x31`,
//! [`aisave`]). Saving writes those chunks from the live world into the source save and copies
//! every other byte as it was (D13, D21c): a [`SaveSession`] keeps the source save and the figure
//! bytes the world does not model, so `load -> save` with nothing changed is the original file,
//! byte for byte.
//!
//! The codecs for the chunk payloads live in `sf_game::savegame`; the container work (finding the
//! dump, recompressing only what changed) is `sf_save::SaveFile::write_with_edits`. This crate is
//! the glue, at layer 4 because `sf-game` may not depend on `sf-save`.

pub mod aisave;
pub mod camera;
pub mod charbook;
pub mod dbpages;
pub mod depositsave;
pub mod extras;
pub mod figrecord;
pub mod fresh;
pub mod herosave;
pub mod lootsave;
pub mod modstate;
pub mod objsave;
pub mod platform;
pub mod retailselect;
mod retailstate;
pub use retailselect::Selected;
pub use retailstate::{ScriptEffect, ScriptEffectAt};
pub mod rtssave;
mod statssave;
mod upgradesave;

use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::Path;

use sf_game::footprint::FootprintCatalog;
use sf_game::savegame::{self, Carry, FigureStream, SaveCodecError};
use sf_game::{JobTable, MapGrid, World};
use sf_map::MapDocument;
use sf_save::wstr::WStr;
use sf_save::{ChunkEdit, DumpEdit, SaveEdits, SaveFile};

pub mod scripts;

/// Append `values` to a fog section as runs `{u8 value, u16 count}` (a run above 65,535 splits).
fn push_runs(out: &mut Vec<u8>, values: &[u8]) {
    let mut at = 0;
    while let Some(&value) = values.get(at) {
        let mut n = 0usize;
        while values.get(at + n) == Some(&value) && n < usize::from(u16::MAX) {
            n += 1;
        }
        out.push(value);
        out.extend_from_slice(&(n as u16).to_le_bytes());
        at += n;
    }
}
/// Chunk ids of the dump (slot 0 unless noted).
const CHUNK_MAP_PATH: u16 = 0x1C;
const CHUNK_CELLS: u16 = 0x1A;
const CHUNK_FIGURES: u16 = 0x10;
const CHUNK_CLOCK: u16 = 0x09;
/// The delayed-event queue (0x006E0120's vector; loader 0x006EF990).
const CHUNK_DELAYED: u16 = 0x27;
/// The weather scheduler: `{last roll step, next roll step, 600, 1800, roll byte}`.
pub(crate) const CHUNK_WEATHER: u16 = 0x2B;
/// The roll byte's offset in [`CHUNK_WEATHER`].
pub(crate) const WEATHER_ROLL_AT: usize = 16;
const CHUNK_BUILDINGS: u16 = 0x0A;
/// The resource data (the objects' and figures' x-data packets), SAVE-01-13.
const CHUNK_XDATA: u16 = 0x18;
/// The formation table (FORMATION-01-02; save 0x007106CD, load 0x0070FB25).
pub const CHUNK_FORMATIONS: u16 = 0x0E;

/// The figure chunk version this reader and writer handle (`0x1B`, SAVE-01-11).
pub const FIGURE_CHUNK_VERSION: u16 = 27;
/// The cell array version (SAVE-01-10).
pub const CELL_CHUNK_VERSION: u16 = 6;
/// The clock chunk version (SAVE-01-14).
pub const CLOCK_CHUNK_VERSION: u16 = 3;
/// The formation chunk version the engine's writer emits (0x007106CD); the loader also reads
/// version 3, whose payload has no pace byte.
pub const FORMATION_CHUNK_VERSION: u16 = sf_game::savegame::FORMATION_CHUNK_VERSION;

/// Why a save could not be loaded or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveGameError {
    /// The file is not a readable save (container, names, chunk set).
    Container(String),
    /// The map named by the dump could not be found or built.
    Map(String),
    /// A chunk payload does not have the layout this version reads.
    Chunk(String),
}

impl std::fmt::Display for SaveGameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveGameError::Container(m) => write!(f, "save container: {m}"),
            SaveGameError::Map(m) => write!(f, "map: {m}"),
            SaveGameError::Chunk(m) => write!(f, "save chunk: {m}"),
        }
    }
}

impl std::error::Error for SaveGameError {}

fn container(e: impl std::fmt::Display) -> SaveGameError {
    SaveGameError::Container(e.to_string())
}

fn chunk(what: &str, e: SaveCodecError) -> SaveGameError {
    SaveGameError::Chunk(format!("{what}: {e}"))
}

/// What loading needs from the installation: the job table, the optional footprint catalogue (the
/// grid is only exact with it) and a way to read a map by the path the dump names.
pub struct LoadContext<'a> {
    pub jobs: JobTable,
    pub footprints: Option<&'a FootprintCatalog>,
    /// The bytes of the `.map` file for a path as the dump spells it
    /// (`map\Campaign\000_Greyfell.map`), or `None` when it cannot be found.
    pub map_bytes: &'a dyn Fn(&str) -> Option<Vec<u8>>,
}

/// A loaded save: the source file and what the world does not model. Hand it the world to write
/// the save back.
/// What a save writes into the save-info chunk about itself: the label (`QUICKSAVE`,
/// `AUTOSAVE` or the typed name), the time, the avatar's level, and - when the caller has the
/// avatar - the three words the load dialog shows from the figure: bit 11 of its flags (the sex,
/// FIG-STAT-12), the head word and the sixteen equipment ids (SAVE-01-04, writer `0x005BA720`).
#[derive(Clone, Debug)]
pub struct SaveStamp {
    pub label: String,
    pub timestamp: u32,
    pub level: u8,
    /// The avatar figure's words for `0x2F`; `None` leaves the source save's as they are.
    pub avatar: Option<AvatarStamp>,
}

/// The avatar words `0x2F` carries beside the level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AvatarStamp {
    /// Bit 11 (`0x800`, FEMALE) of the figure's flags, as the one byte `0x2F` holds.
    pub flag_bit: bool,
    /// The figure's word at record `+180` (the head, SAVE-01-17).
    pub head: u16,
    /// The figure's sixteen equipment slot item ids (record `+148`).
    pub equipment: [u16; 16],
}

impl AvatarStamp {
    /// The avatar words of a figure.
    pub fn of(figure: &sf_game::Figure) -> Self {
        Self {
            flag_bit: figure.has_flag(sf_game::figure::figure_flags::FEMALE),
            head: figure.head,
            equipment: figure.equipment,
        }
    }
}

/// The end of the saved string at `at` (a `u32` unit count, then the UTF-16 units).
fn wstr_end(bytes: &[u8], at: usize) -> Option<usize> {
    let count = u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?);
    let end = at
        .checked_add(4)?
        .checked_add(usize::try_from(count).ok()?.checked_mul(2)?)?;
    (end <= bytes.len()).then_some(end)
}

#[derive(Clone, Debug)]
pub struct SaveSession {
    source: SaveFile,
    dump: String,
    map_path: String,
    carry: Carry,
    loot: lootsave::LootCarry,
    ai: aisave::AiCarry,
    heroes: herosave::HeroCarry,
    /// Every visited map's dump, held once: the platform dumps of the maps visited before the
    /// save's current one (`0x1B5A`'s OpenForce trailer, SAVE-01-T8; the first
    /// `trailer_len`), then the maps the engine's own files carry (`<stem>.sav` beside the
    /// current map's dump), read for the maps the trailer does not hold (O5-4,
    /// [`platform::retail_dumps`]). The engine files stay in the source's engine slots, so a
    /// save never copies them into the trailer.
    all_dumps: Vec<platform::PlatformDump>,
    /// How many of `all_dumps` came from the trailer.
    trailer_len: usize,
    /// The world extras image the save was loaded with (`0x1B5A` trailer version 2, [`extras`]).
    extras: Vec<u8>,
    /// The prologue game's created hero the save carries (extras image version 11, PLAY-01-17):
    /// the application's own record, empty for a save without one.
    prologue: Vec<u8>,
    /// The computer seats' decision state the save carries (extras image version 14,
    /// SAVE-01-T19): the application's own record, empty for a save without one.
    seats: Vec<u8>,
    /// The player's control groups the save carries (extras image version 16, SAVE-01-T50): the
    /// application's own record, empty for a save without one.
    groups: Vec<u8>,
    /// The camera's save block the current map's dump carried at load (chunk `0xFA1`, CAM-01-10),
    /// verbatim: the raw bytes, so a resave can keep them untouched.
    camera: Option<Vec<u8>>,
    /// The database client's three command streams (chunk `0x816`, SAVE-01 Q2): the dump's own
    /// buffers, read as data at load and written back unchanged unless the host changed them.
    commands: Option<sf_save::commandstreams::CommandStreams>,
    /// The player database's goods page (`0x7FE`) and fifteen-byte page (`0x814`), read as rows
    /// ([`dbpages::DbPages`]).
    pages: dbpages::DbPages,
    /// The mods and the rules hash the save recorded (`extras::TuningRecord`); `None` for the
    /// shipped rules with no mods. The app compares it with its own rules and warns.
    tuning: Option<extras::TuningRecord>,
    /// State the load lost: a visited map's dump or one of its sections that did not decode
    /// ([`platform::read_trailer_lossy`]). The app shows these to the player; empty for a save
    /// that read completely.
    issues: Vec<String>,
    /// The building table of the trailer's capture of the current map, when it is the same instant
    /// as the engine chunks and so replaces the chunk's (a save from before the live table went
    /// into it; [platform::current_map_buildings], REVISIT-004).
    building_override: Option<Vec<u8>>,
    /// Whether [`SaveSession::apply_rts`] took the save's running state over into the world
    /// (falling buildings, spells, deliveries, building hits, effect records; SAVE-01-T60). Set
    /// only there, never inferred from the world being empty: a world played on until every spell
    /// and effect ended is empty too. A save therefore knows whether an empty running state must
    /// override the source's engine chunks or whether the world never took them over (a raw load).
    /// Not part of the world hash or any image.
    running_taken_over: Cell<bool>,
}

impl SaveSession {
    /// What the load could not restore (REVISIT-001), one line each. A map named here starts
    /// over, or lacks the named part, on its next visit.
    pub fn load_issues(&self) -> &[String] {
        &self.issues
    }

    /// Add what [`SaveSession::apply_rts`] had to end to the load's report.
    pub fn add_load_issues(&mut self, lines: Vec<String>) {
        self.issues.extend(lines);
    }

    /// The tuning the save recorded, for the app to compare with its own rules.
    pub fn saved_tuning(&self) -> Option<&extras::TuningRecord> {
        self.tuning.as_ref()
    }

    /// The database client's three command streams (chunk `0x816`, SAVE-01 Q2) as the dump holds
    /// them; `None` when the dump carries none or one that does not decode.
    pub fn command_streams(&self) -> Option<&sf_save::commandstreams::CommandStreams> {
        self.commands.as_ref()
    }

    /// Replace the command streams a save writes (a host that records its own database commands,
    /// or a test that changes a stream's ring words). A save then writes them as data; an
    /// unchanged model writes nothing, so an untouched resave stays the source file.
    pub fn set_command_streams(&mut self, streams: sf_save::commandstreams::CommandStreams) {
        self.commands = Some(streams);
    }

    /// The player database's goods page (`0x7FE`) and fifteen-byte page (`0x814`), as rows.
    pub fn db_pages(&self) -> &dbpages::DbPages {
        &self.pages
    }

    /// Replace the player database's two data pages a save writes.
    pub fn set_db_pages(&mut self, pages: dbpages::DbPages) {
        self.pages = pages;
    }

    /// The prologue game's created hero the save carries (SAVE-01-T17): the application's own
    /// record of its `AvatarChoice`, empty when the save has none (a save from before the record,
    /// a game without a prologue, or a campaign started without the tutorial).
    pub fn prologue_hero(&self) -> &[u8] {
        &self.prologue
    }

    /// The computer seats' decision state the save carries (SAVE-01-T19), as the application
    /// wrote it: empty when the save has none (a save from before the record, a campaign, or a
    /// game without a computer seat). The application decodes it into its seats
    /// (`sf_ai::brain::save`); it never becomes part of the world.
    pub fn saved_seats(&self) -> &[u8] {
        &self.seats
    }

    /// The player's control groups the save carries (SAVE-01-T50), as the application wrote
    /// them: empty when the save has none (a save from before version 16, or no group set).
    pub fn saved_groups(&self) -> &[u8] {
        &self.groups
    }

    /// The camera block the save's current map dump carried (chunk `0xFA1`, CAM-01-10), verbatim:
    /// the view the original's camera saved, for [`camera::CameraSave::decode`]. `None` for a dump
    /// without the chunk (an OpenForce save from before the live view was written still carries
    /// the default block, so this is a hand-made or cut dump).
    pub fn camera_block(&self) -> Option<&[u8]> {
        self.camera.as_deref()
    }

    /// The platform dump (file name) this session loaded.
    pub fn dump_name(&self) -> &str {
        &self.dump
    }

    /// The map path the dump names.
    pub fn map_path(&self) -> &str {
        &self.map_path
    }

    /// The parsed source save.
    pub fn source(&self) -> &SaveFile {
        &self.source
    }

    /// What the world does not model, kept from the load.
    pub fn carry(&self) -> &Carry {
        &self.carry
    }

    /// Read the save's RTS state (buildings, goods, rune power, monument owners) into a world
    /// whose RTS part `World::init_rts` set up from the map (RTS-01-14). For a save of the original
    /// this also takes over what was running in it, so the spell rows must be in; the answer is one
    /// line for each thing that had to be ended because this build does not run it (SAVE-01-T60).
    pub fn apply_rts(&self, world: &mut World) -> Result<Vec<String>, SaveGameError> {
        let mut dump = self.source.dump(&self.dump).map_err(container)?;
        if let Some(buildings) = &self.building_override {
            if let Some(c) = dump
                .chunks
                .iter_mut()
                .find(|c| c.base_id == 0x0A && c.slot == 0)
            {
                c.data_size = u32::try_from(buildings.len()).unwrap_or(u32::MAX);
                c.payload = buildings.clone();
            }
        }
        let result = rtssave::apply(&dump, world);
        // The RTS state the world extras image carries (SAVE-01-T16): `load` applied the image
        // before the app built the map's RTS state (`init_rts` replaces it), so the RTS parts are
        // put in again here, after the save's own RTS chunks. The other parts of the image are
        // already in and setting them again changes nothing.
        let mut ended = Vec::new();
        if result.is_ok() {
            extras::apply_rts_parts(world, &self.extras)?;
            if self.is_the_originals() {
                ended = retailstate::restore(&dump, world);
            }
            // The buildings are in: any finished one without its standing effect gets it
            // (EFFECT-02-10; a save written before the map's mindbreakers started theirs).
            world.start_standing_effects();
            // PATH-01-14: a **retail** save has its node graph in chunk `0x34` - the engine's
            // own in-place table (`0x00723AB0` loads the freed-node pairs and then the records)
            // - because its image carries none. Reading it keeps the node numbers its stored
            // routes name instead of a rebuilt tree's. Both kinds of save have chunk `0x1B5A`,
            // but a save of ours always names at least one platform dump in its trailer, so
            // its chunk `0x34` - the source's bytes in a resave - is not read here.
            if self.is_the_originals() {
                if let Some(c) = dump.chunk(0x34, 0).filter(|c| c.version == 1) {
                    if !extras::restore_engine_tree(world, &c.payload) {
                        // A table that does not fit the cells: the built graph stands, as for
                        // any save without one.
                        eprintln!(
                            "spellforce: save: chunk 0x34's node table does not fit the map; \
                             the built graph stands"
                        );
                    }
                }
            }
            self.running_taken_over.set(true);
        }
        result.map(|()| ended)
    }

    /// The effects the scripts had started in a save of the original (SAVE-01-T60), for the script
    /// host to go on with. Empty for a save of ours: its host state holds them.
    pub fn script_effects(&self, world: &World) -> Vec<ScriptEffect> {
        if !self.is_the_originals() {
            return Vec::new();
        }
        self.source
            .dump(&self.dump)
            .map(|dump| retailstate::script_effects(&dump, world))
            .unwrap_or_default()
    }

    /// What the player had selected when the original wrote a save (SAVE-01-T61, chunk `0x1388`
    /// v2): the figures, a building, a map object or nothing. `None` for a save of ours (its
    /// selection is not saved yet) and for a dump without the chunk. `player` is the local
    /// player's id; entries of another owner are dropped from a list of more than one.
    pub fn saved_selection(&self, world: &World, player: u16) -> Option<Selected> {
        let dump = self.source.dump(&self.dump).ok()?;
        if self.is_the_originals() {
            return retailselect::selection(&dump, world, player);
        }
        // A save of ours writes the engine's own selection chunk since extras image version 29
        // (SAVE-01-T61); an older own save selects the avatar at a load, as before.
        let version = self
            .extras
            .get(..2)
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map_or(0, u16::from_le_bytes);
        if version < 29 {
            return None;
        }
        retailselect::selection(&dump, world, player)
    }

    /// The six control groups of a save of the original (chunk `0x1389` v1, slots 2..=7, in key
    /// order 1..=6; SAVE-01-T61), each only the player's live figures. `None` for a save of ours:
    /// its groups are the trailer record (`saved_groups`).
    pub fn saved_control_groups(&self, world: &World, player: u16) -> Option<Vec<Vec<u16>>> {
        if !self.is_the_originals() {
            return None;
        }
        let dump = self.source.dump(&self.dump).ok()?;
        Some(retailselect::groups(&dump, world, player))
    }

    /// Whether the world still holds exactly the running state the current map dump's engine
    /// chunks carry (the falling buildings, the spell slots and effect records, the unit figures'
    /// action slots and their recast stamps; SAVE-01-T60). An unchanged resave then leaves that
    /// state out of the extras image (`Skip`). `None` for a save of ours.
    pub fn running_is_in(&self, world: &World) -> Option<bool> {
        if !self.is_the_originals() {
            return None;
        }
        let dump = self.source.dump(&self.dump).ok()?;
        Some(retailstate::running(&dump, world).is_in(world))
    }

    /// Whether the original wrote the save: it has neither a platform dump of ours nor an extras
    /// image, so the engine's own chunks are the state (a save of ours keeps its source's bytes
    /// in the chunks it does not write).
    fn is_the_originals(&self) -> bool {
        self.trailer_dumps().is_empty() && self.extras.is_empty()
    }

    /// What the load read of the strategy AI's chunk (SAVE-01-T7).
    pub fn ai(&self) -> &aisave::AiCarry {
        &self.ai
    }

    /// What the load read of the loot parts of the player database (SAVE-01-T4).
    pub fn loot(&self) -> &lootsave::LootCarry {
        &self.loot
    }

    /// What the load read of the rune board and the hero records (HERO-01-10).
    pub fn heroes(&self) -> &herosave::HeroCarry {
        &self.heroes
    }

    /// The trailer's dumps ([`SaveSession::dumps`] begins with them).
    fn trailer_dumps(&self) -> &[platform::PlatformDump] {
        self.all_dumps.get(..self.trailer_len).unwrap_or_default()
    }

    /// The dumps read from the engine's own files ([`SaveSession::dumps`] ends with them).
    fn retail(&self) -> &[platform::PlatformDump] {
        self.all_dumps.get(self.trailer_len..).unwrap_or_default()
    }

    /// The platform dumps the save carries for the maps visited before its current one
    /// (`0x1B5A`'s OpenForce trailer, CAMPAIGN-01-09, SAVE-01-T8, and a retail save's own
    /// per-map files, O5-4 / SAVE-01-T53).
    pub fn dumps(&self) -> &[platform::PlatformDump] {
        &self.all_dumps
    }

    /// The explored map the engine's own fog chunk `0x0FA2` holds (SAVE-01-T40). A retail save has
    /// no OpenForce trailer, and its fog lives only here, on two of the four 1024 x 1024 byte
    /// planes (pitch 1024, row by row, the map in the top-left corner):
    ///
    /// * plane 0, the lit level: non-zero where a figure sees or the soft rim reaches, `0xFF` in
    ///   sight now;
    /// * plane 1, the grey of the texture the 3-D view is lit with: 0 over the ground the player
    ///   has never seen, 255 over the ground it has (in sight or remembered - the engine's fade
    ///   leaves a remembered cell bright in this plane, not at plane 0's `0x3F`).
    ///
    /// A cell is explored when either plane says so, in sight where plane 0 is `0xFF`; plane 3 is
    /// the decay timer. A map whose fog is switched off has the whole texture at 255: that is no
    /// explored map but a map with no fog, so a chunk with more than 97 in 100 cells explored
    /// gives `None`, as does one the player's own figures (`own_cells`, the cells they stand on)
    /// do not stand on - at least nine in ten must, as the engine's own sight makes them. `None`
    /// too for a chunk that does not decode, a map larger than the plane, no lit cell at all
    /// (OpenForce's fresh save writes the chunk all unexplored and keeps the real grid in its
    /// extras, which wins).
    pub fn engine_fog(
        &self,
        side: u16,
        own_cells: &[(u16, u16)],
    ) -> Option<sf_game::fog::FogOfWar> {
        use sf_save::gdraster::{GdUnexplored, GD_UNEXPLORED_PLANE_SIDE as PITCH};
        let side_us = usize::from(side);
        if side == 0 || side_us > PITCH {
            return None;
        }
        let dump = self.source.dump(&self.dump).ok()?;
        let chunk = dump.chunk(sf_save::gdraster::GD_UNEXPLORED_CHUNK_ID, 0)?;
        let raster = GdUnexplored::decode(&chunk.payload).ok()?;
        let (level, grey, timer) = (raster.level(), raster.grey(), raster.fourth());
        let mut lit = Vec::with_capacity(side_us * side_us);
        let mut ticks = Vec::with_capacity(side_us * side_us);
        let mut explored = vec![false; side_us * side_us];
        for y in 0..side_us {
            for x in 0..side_us {
                let l = *level.get(y * PITCH + x)?;
                let seen_once = *grey.get(y * PITCH + x)? != 0;
                lit.push(l);
                ticks.push(*timer.get(y * PITCH + x)?);
                if let Some(e) = explored.get_mut(y * side_us + x) {
                    *e = l != 0 || seen_once;
                }
            }
        }
        if lit.iter().all(|l| *l == 0) {
            return None;
        }
        let total = explored.len();
        if explored.iter().filter(|e| **e).count() * 100 > total * 97 {
            return None;
        }
        let standing: Vec<bool> = own_cells
            .iter()
            .filter(|c| **c != (0, 0))
            .map(|&(x, y)| {
                x < side
                    && y < side
                    && explored
                        .get(usize::from(y) * side_us + usize::from(x))
                        .copied()
                        .unwrap_or(false)
            })
            .collect();
        let on = standing.iter().filter(|b| **b).count();
        if !standing.is_empty() && on * 10 < standing.len() * 9 {
            return None;
        }
        // The section `FogOfWar::decode` reads: the states, then the two planes and the pending
        // ticks.
        let states: Vec<u8> = lit
            .iter()
            .zip(&explored)
            .map(|(l, e)| match (*l, *e) {
                (0xFF, _) => 2,
                (_, true) => 1,
                _ => 0,
            })
            .collect();
        let mut out = Vec::new();
        out.extend_from_slice(&side.to_le_bytes());
        push_runs(&mut out, &states);
        out.push(b'L');
        push_runs(&mut out, &lit);
        push_runs(&mut out, &ticks);
        out.extend_from_slice(&0u16.to_le_bytes());
        sf_game::fog::FogOfWar::decode(&out)
    }

    /// What [`SaveSession::engine_fog`] weighs, for the survey of retail saves (REVISIT-009):
    /// `(explored cells, lit cells, map cells, own figures standing on explored ground, own
    /// figures counted)`. `None` when the chunk is missing or does not decode.
    pub fn engine_fog_report(
        &self,
        side: u16,
        own_cells: &[(u16, u16)],
    ) -> Option<(usize, usize, usize, usize, usize)> {
        use sf_save::gdraster::{GdUnexplored, GD_UNEXPLORED_PLANE_SIDE as PITCH};
        let side_us = usize::from(side);
        if side == 0 || side_us > PITCH {
            return None;
        }
        let dump = self.source.dump(&self.dump).ok()?;
        let chunk = dump.chunk(sf_save::gdraster::GD_UNEXPLORED_CHUNK_ID, 0)?;
        let raster = GdUnexplored::decode(&chunk.payload).ok()?;
        let (level, grey) = (raster.level(), raster.grey());
        let at = |x: usize, y: usize| -> Option<(bool, bool)> {
            Some((
                *level.get(y * PITCH + x)? != 0,
                *grey.get(y * PITCH + x)? != 0,
            ))
        };
        let (mut explored, mut lit) = (0usize, 0usize);
        for y in 0..side_us {
            for x in 0..side_us {
                let (l, g) = at(x, y)?;
                lit += usize::from(l);
                explored += usize::from(l || g);
            }
        }
        let own: Vec<&(u16, u16)> = own_cells.iter().filter(|c| **c != (0, 0)).collect();
        let on = own
            .iter()
            .filter(|c| {
                let (x, y) = (usize::from(c.0), usize::from(c.1));
                x < side_us && y < side_us && at(x, y).is_some_and(|(l, g)| l || g)
            })
            .count();
        Some((explored, lit, side_us * side_us, on, own.len()))
    }

    /// Write the world into the source save: the cell array, the figure stream and the clock and
    /// random stream are written from the world; every other byte is the source's. A world that
    /// has not changed since [`load`] writes the source file itself.
    pub fn save(&self, world: &World) -> Result<Vec<u8>, SaveGameError> {
        self.write(world, Vec::new(), &self.all_dumps, None)
    }

    /// [`SaveSession::save`] with the script chunks and the platform dumps of the maps visited
    /// besides the current one. The dumps go into the `0x1B5A` trailer; passing the dumps the
    /// save was loaded with keeps the source's trailer bytes.
    pub fn save_with_state(
        &self,
        world: &World,
        chunks: Option<&scripts::ScriptChunks>,
        platforms: &[platform::PlatformDump],
    ) -> Result<Vec<u8>, SaveGameError> {
        self.save_with_frame(world, chunks, platforms, None)
    }

    /// [SaveSession::save_with_state] that also replaces the save-info chunk's screenshot with
    /// rame (128 x 128 BGR, resh::FRAME_BYTES bytes) when one is given, so a resave carries
    /// the view it was made from and not the source save's (SAVE-01-FRAME).
    pub fn save_with_frame(
        &self,
        world: &World,
        chunks: Option<&scripts::ScriptChunks>,
        platforms: &[platform::PlatformDump],
        frame: Option<&[u8]>,
    ) -> Result<Vec<u8>, SaveGameError> {
        self.save_with_info(world, chunks, platforms, frame, None)
    }

    /// [`SaveSession::save_with_frame`] that also writes the save-info chunk's label, time and
    /// avatar level (`stamp`), so a loaded game saved under a typed name is that save, not its
    /// source's label (SAVE-01-T11: the window save and the quicksave are this one writer).
    pub fn save_with_info(
        &self,
        world: &World,
        chunks: Option<&scripts::ScriptChunks>,
        platforms: &[platform::PlatformDump],
        frame: Option<&[u8]>,
        stamp: Option<&SaveStamp>,
    ) -> Result<Vec<u8>, SaveGameError> {
        self.save_with_info_and_prologue(world, chunks, platforms, frame, stamp, None, None, None)
    }

    /// [`SaveSession::save_with_info`] that also writes the prologue game's created hero
    /// (`prologue`: the application's own record of its `AvatarChoice`, SAVE-01-T17) and the
    /// running match's computer seats (`seats`: the application's record of their decision state,
    /// SAVE-01-T19). `None` keeps the record the save was loaded with, so a game that never had a
    /// prologue or a seat writes none and a save from before either record loads as it did.
    #[allow(clippy::too_many_arguments)]
    pub fn save_with_info_and_prologue(
        &self,
        world: &World,
        chunks: Option<&scripts::ScriptChunks>,
        platforms: &[platform::PlatformDump],
        frame: Option<&[u8]>,
        stamp: Option<&SaveStamp>,
        prologue: Option<&[u8]>,
        seats: Option<&[u8]>,
        groups: Option<&[u8]>,
    ) -> Result<Vec<u8>, SaveGameError> {
        let extra = match chunks {
            Some(chunks) => self.script_edits(chunks)?,
            None => Vec::new(),
        };
        self.write_framed(
            world, extra, platforms, frame, stamp, prologue, seats, groups, None, None,
        )
    }

    /// [`SaveSession::save_with_info_and_prologue`] that also writes the live camera view into the
    /// current map dump's chunk `0xFA1` (CAM-01-10). The block is written only when the view
    /// differs from the one the source dump records: a block of a camera mode this port does not
    /// model, or one that already holds this view, stays byte for byte, so an unchanged resave is
    /// the source file.
    #[allow(clippy::too_many_arguments)]
    pub fn save_with_camera(
        &self,
        world: &World,
        chunks: Option<&scripts::ScriptChunks>,
        platforms: &[platform::PlatformDump],
        frame: Option<&[u8]>,
        stamp: Option<&SaveStamp>,
        prologue: Option<&[u8]>,
        seats: Option<&[u8]>,
        groups: Option<&[u8]>,
        camera: Option<&camera::CameraSave>,
        ui: Option<&retailselect::UiChunks>,
    ) -> Result<Vec<u8>, SaveGameError> {
        let extra = match chunks {
            Some(chunks) => self.script_edits(chunks)?,
            None => Vec::new(),
        };
        self.write_framed(
            world, extra, platforms, frame, stamp, prologue, seats, groups, camera, ui,
        )
    }

    /// The save-info chunk with its screenshot and head (level, label, time) replaced, or None
    /// when neither is asked for or the source has no usable save-info chunk.
    fn frame_edit(
        &self,
        frame: Option<&[u8]>,
        stamp: Option<&SaveStamp>,
    ) -> Option<sf_save::ChunkEdit> {
        let frame = frame.filter(|f| f.len() == fresh::FRAME_BYTES);
        if frame.is_none() && stamp.is_none() {
            return None;
        }
        let info = self.source.map_info()?;
        let chunk = self.source.chunk(0x2F, 0)?;
        let mut payload = chunk.payload.clone();
        let mut frame_at = info.gd_state_at;
        if let Some(stamp) = stamp {
            // `u8 level`, `wstr map`, `wstr label`, `u32 time`, then the rest as it was.
            let map_end = wstr_end(&payload, 1)?;
            let label_end = wstr_end(&payload, map_end)?;
            let rest_from = label_end.checked_add(4)?;
            let mut head = vec![stamp.level];
            head.extend_from_slice(payload.get(1..map_end)?);
            let units: Vec<u16> = stamp.label.encode_utf16().collect();
            head.extend_from_slice(&u32::try_from(units.len()).ok()?.to_le_bytes());
            for u in units {
                head.extend_from_slice(&u.to_le_bytes());
            }
            head.extend_from_slice(&stamp.timestamp.to_le_bytes());
            let tail = payload.get(rest_from..)?;
            let new_len = head.len();
            frame_at = frame_at.checked_sub(rest_from)?.checked_add(new_len)?;
            head.extend_from_slice(tail);
            payload = head;
            // The avatar's own words (SAVE-01-04, writer `0x005BA720`): bit 11 of its flags, the
            // head word at record `+180`, then the sixteen equipment ids. The level and the
            // equipment are what the original's load list shows, so a save written after play
            // must not keep the source's. They lie after the label, so they move with it.
            if let Some(avatar) = stamp.avatar {
                let moved = |at: usize| -> Option<usize> {
                    at.checked_sub(rest_from)?.checked_add(new_len)
                };
                let flag_at = moved(info.equipment_at.checked_sub(4)?)?;
                if let Some(b) = payload.get_mut(flag_at) {
                    *b = u8::from(avatar.flag_bit);
                }
                let word_at = moved(info.equipment_at.checked_sub(2)?)?;
                if let Some(w) = payload.get_mut(word_at..word_at + 2) {
                    w.copy_from_slice(&avatar.head.to_le_bytes());
                }
                for (slot, item) in avatar.equipment.iter().enumerate() {
                    let at = moved(info.equipment_at.checked_add(slot.checked_mul(2)?)?)?;
                    if let Some(w) = payload.get_mut(at..at + 2) {
                        w.copy_from_slice(&item.to_le_bytes());
                    }
                }
            }
        }
        if let Some(frame) = frame {
            payload.truncate(frame_at.checked_sub(8)?);
            payload.extend_from_slice(&128u32.to_le_bytes());
            payload.extend_from_slice(&128u32.to_le_bytes());
            payload.extend_from_slice(frame);
        }
        Some(sf_save::ChunkEdit {
            id: chunk.id,
            payload,
        })
    }

    /// [`SaveSession::save`] with further chunk edits (other dumps, or more chunks of the main
    /// dump) merged into the one write: [`scripts`] adds the script chunks this way.
    pub(crate) fn write(
        &self,
        world: &World,
        extra: Vec<DumpEdit>,
        platforms: &[platform::PlatformDump],
        prologue: Option<&[u8]>,
    ) -> Result<Vec<u8>, SaveGameError> {
        self.write_framed(
            world, extra, platforms, None, None, prologue, None, None, None, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn write_framed(
        &self,
        world: &World,
        extra: Vec<DumpEdit>,
        platforms: &[platform::PlatformDump],
        frame: Option<&[u8]>,
        stamp: Option<&SaveStamp>,
        prologue: Option<&[u8]>,
        seats: Option<&[u8]>,
        groups: Option<&[u8]>,
        camera: Option<&camera::CameraSave>,
        ui: Option<&retailselect::UiChunks>,
    ) -> Result<Vec<u8>, SaveGameError> {
        let dump = self.source.dump(&self.dump).map_err(container)?;
        let find = |base: u16, version: u16| -> Result<&sf_save::SaveChunk, SaveGameError> {
            let c = dump.chunk(base, 0).ok_or_else(|| {
                SaveGameError::Chunk(format!("the dump has no chunk 0x{base:02X}"))
            })?;
            if c.version != version {
                return Err(SaveGameError::Chunk(format!(
                    "chunk 0x{base:02X} is version {}, version {version} is written",
                    c.version
                )));
            }
            Ok(c)
        };
        let cells = find(CHUNK_CELLS, CELL_CHUNK_VERSION)?;
        let figures = find(CHUNK_FIGURES, FIGURE_CHUNK_VERSION)?;
        let clock = find(CHUNK_CLOCK, CLOCK_CHUNK_VERSION)?;

        let step = u32::try_from(world.tick)
            .map_err(|_| SaveGameError::Chunk(format!("tick {} does not fit u32", world.tick)))?;
        let mut stream = savegame::collect_figures(world, &self.carry);
        // The workers' x-data keys: a figure the world made after the load has none in the
        // source, so the save gives it the pool's next id and its packet is added below
        // (F4-14: the first save of a free game lost every worker's chain progress).
        let source_xdata = dump
            .chunk(CHUNK_XDATA, 0)
            .filter(|c| c.version == 3)
            .map(|c| c.payload.as_slice());
        let known: BTreeSet<u16> = self.carry.figures.keys().copied().collect();
        let added_xdata =
            rtssave::assign_worker_keys(&mut stream, source_xdata, Some(&known), 0, world);
        // A corpse's meat left rides in its x-data packet (key `0x32`, RTS-01-19): a corpse the
        // world cut after the load has no packet yet, so the save gives it the pool's next id.
        let added_meat = rtssave::assign_corpse_keys(&mut stream, source_xdata, 0, world);
        let mut added_packets = rtssave::worker_packets(&added_xdata, world);
        added_packets.extend(rtssave::corpse_packets(&added_meat, world));
        // A figure that holds a special's slot needs a packet for the claim's slot index
        // (0x0070094A, key `0x2E`, SAVE-01-71); its key follows the source's and
        // the workers' and corpses' added above.
        let next_packet = {
            let source_top = source_xdata
                .and_then(|p| p.get(..2))
                .and_then(|b| <[u8; 2]>::try_from(b).ok())
                .map_or(0, u16::from_le_bytes);
            added_packets
                .keys()
                .map(|key| key.saturating_add(1))
                .max()
                .unwrap_or(0)
                .max(source_top.saturating_add(1))
                .max(1)
        };
        let mut known_packets: BTreeSet<u16> = source_xdata
            .map(rtssave::xdata_packets)
            .unwrap_or_default()
            .into_iter()
            .collect();
        known_packets.extend(added_packets.keys().copied());
        // The figures holding a special's slot, by the cell's index in the source `0x33` list.
        let holders = dump
            .chunk(rtssave::CHUNK_SLOTS, 0)
            .filter(|c| c.version == 2)
            .map(|c| rtssave::slot_holders(&c.payload, world))
            .unwrap_or_default();
        let added_slots =
            rtssave::assign_slot_keys(&mut stream, &known_packets, next_packet, &holders);
        added_packets.extend(rtssave::slot_packets(&added_slots, &holders));
        let written_packets = rtssave::stream_packets(&stream);
        let figures_payload = stream.to_bytes().map_err(|e| chunk("figures", e))?;
        // The deposits the world made after the map (a grown tree, a sown field): the object add
        // 0x006C0260 gives each a resource-data packet, whose id follows the source's packets and
        // the workers', corpses' and slot holders' added above. The object writer stamps the
        // reference into the row, the deposits' writer adds the packet (its amount, max and
        // size).
        let first_deposit_packet = {
            added_packets
                .keys()
                .map(|key| key.saturating_add(1))
                .max()
                .unwrap_or(0)
                .max(next_packet)
        };
        let deposit_packets = depositsave::added_packets(&dump, world, first_deposit_packet);
        // The object table from the world's rows (SAVE-01-T3); the ids that left it also leave
        // the resource data and the tile lists.
        let (object_edit, dropped) = match objsave::edit(&dump, world, &deposit_packets) {
            Some((edit, dropped)) => (Some(edit), dropped),
            None => (None, std::collections::BTreeSet::new()),
        };
        // The formation table (chunk 0x0E, the engine's writer 0x007106CD places it between the
        // effects and the players). A source that carries the chunk is rewritten at the version
        // it has (4, or 3 without the pace byte); a source without one gains it only when the
        // world holds a formation, so a save with none stays byte-identical.
        let formations = savegame::FormationTable::of(world);
        let formation_edit = match dump.chunk(CHUNK_FORMATIONS, 0) {
            None => None,
            Some(c) => {
                let version = match c.version {
                    4 => 4,
                    3 => 3,
                    other => {
                        return Err(SaveGameError::Chunk(format!(
                            "chunk 0x0E is version {other}; versions 4 and 3 are written"
                        )));
                    }
                };
                Some(ChunkEdit {
                    id: c.id,
                    payload: formations
                        .encode(version)
                        .map_err(|e| chunk("formations", e))?,
                })
            }
        };
        let append_formations = if formation_edit.is_none() && !formations.is_empty() {
            Some(
                formations
                    .encode(FORMATION_CHUNK_VERSION)
                    .map_err(|e| chunk("formations", e))?,
            )
        } else {
            None
        };
        let mut clock_payload = savegame::write_clock(&clock.payload, &world.rng, step)
            .map_err(|e| chunk("clock", e))?;
        savegame::write_clock_option(&mut clock_payload, world.monument_bullets());
        let cells_payload = savegame::write_cells(&world.grid);
        // Whether every chunk of the dump is the source's own (an untouched resave writes its
        // source byte for byte; used for the graph below and nothing else).
        let dump_unchanged = clock_payload == clock.payload
            && figures_payload == figures.payload
            && cells_payload == cells.payload;
        let mut ui_appends: Vec<(u32, u16, Vec<u8>)> = Vec::new();
        let mut dumps = vec![DumpEdit {
            file_name: self.dump.clone(),
            chunks: vec![
                ChunkEdit {
                    id: clock.id,
                    payload: clock_payload,
                },
                ChunkEdit {
                    id: figures.id,
                    payload: figures_payload,
                },
                ChunkEdit {
                    id: cells.id,
                    payload: cells_payload,
                },
            ],
        }];
        if let Some(main) = dumps.first_mut() {
            if let Some(edit) = object_edit {
                main.chunks.push(edit);
            }
            // The database client's command streams (`0x816`, SAVE-01 Q2): the dump's own
            // buffers, written from the model. An unchanged model equals the source payload and
            // adds no edit, so an untouched resave stays the source file byte for byte.
            if let Some(commands) = &self.commands {
                if let Some(c) = dump.chunk(sf_save::commandstreams::COMMAND_STREAMS_CHUNK_ID, 0) {
                    if !commands.is_written_as(&c.payload) {
                        main.chunks.push(ChunkEdit {
                            id: c.id,
                            payload: commands.encode(),
                        });
                    }
                }
            }
            main.chunks.extend(formation_edit);
            main.chunks.extend(rtssave::edits(
                &dump,
                world,
                &dropped,
                &written_packets,
                &added_packets,
                &deposit_packets,
            )?);
            main.chunks.extend(aisave::edit(&self.ai, world));
            // The delayed-event queue (chunk `0x27` v1, 0x006E0120): written from the
            // world when it differs from the source's, so an untouched resave whose queue
            // the load consumed on later ticks differs exactly there.
            if let Some(c) = dump.chunk(CHUNK_DELAYED, 0).filter(|c| c.version == 1) {
                let payload = savegame::write_delayed(world);
                if payload != c.payload {
                    main.chunks.push(ChunkEdit { id: c.id, payload });
                }
            }
            // The weather scheduler (chunk `0x2B`, RENDER-03-19), when the save carries it.
            if let Some(c) = dump.chunk(CHUNK_WEATHER, 0) {
                main.chunks.push(ChunkEdit {
                    id: c.id,
                    payload: savegame::write_weather(
                        &c.payload,
                        &world.weather,
                        world.weather_roll,
                    )
                    .map_err(|e| chunk("weather", e))?,
                });
            }
            // The camera's own block (chunk `0xFA1`, CAM-01-10), when the host passes the live
            // view and it differs from the source dump's. A block this codec does not read (one
            // of the engine's other camera modes) and a block that already holds this view stay
            // as they are, so an untouched resave is the source file, byte for byte.
            if let Some(view) = camera {
                let keep = match dump.chunk(camera::CHUNK, 0) {
                    None => false,
                    Some(c) => camera::CameraSave::decode(&c.payload)
                        .is_none_or(|saved| saved.same_view(view)),
                };
                if !keep {
                    main.chunks.push(ChunkEdit {
                        id: u32::from(camera::CHUNK),
                        payload: view.encode(),
                    });
                }
            }
            // The player's selection and control groups in the engine's own chunks (0x1388 v2
            // slot 0, 0x1389 v1 slots 1..=7; SAVE-01-T61): an edit only where the payload
            // differs from the source's, so an unchanged resave stays the source byte for byte;
            // a dump without the chunk gains it after the write (`ui_appends`).
            if let Some(ui) = ui {
                for (base, slot, version, payload) in ui.chunks() {
                    match dump
                        .chunks
                        .iter()
                        .find(|c| c.base_id == base && c.slot == slot)
                    {
                        Some(c) if c.version == version && c.payload != payload => {
                            main.chunks.push(ChunkEdit { id: c.id, payload });
                        }
                        Some(_) => {}
                        None => {
                            let id = (u32::from(slot) << 16) | u32::from(base);
                            ui_appends.push((id, version, payload));
                        }
                    }
                }
            }
        }
        if let Some(edit) = lootsave::edits(&self.source, &self.loot, world)? {
            dumps.push(edit);
        }
        let hero_chunks = herosave::db_edits(&self.source, &self.heroes, world)?;
        // The player database's two data pages (`0x7FE` goods, `0x814`), from the rows the load
        // read; a page the model leaves as the file holds it adds no edit.
        let mut hero_chunks = hero_chunks;
        hero_chunks.extend(self.pages.edits(&self.source));
        if !hero_chunks.is_empty() {
            if let Some(db) = lootsave::db_dump_name(&self.source) {
                match dumps
                    .iter_mut()
                    .find(|d| d.file_name.eq_ignore_ascii_case(&db))
                {
                    Some(d) => d.chunks.extend(hero_chunks),
                    None => dumps.push(DumpEdit {
                        file_name: self.source.dump(&db).map(|d| d.file_name).unwrap_or(db),
                        chunks: hero_chunks,
                    }),
                }
            }
        }
        for more in extra {
            match dumps.iter_mut().find(|d| d.file_name == more.file_name) {
                Some(d) => d.chunks.extend(more.chunks),
                None => dumps.push(more),
            }
        }
        let mut outer = Vec::new();
        let prologue = prologue.unwrap_or(&self.prologue);
        let seats = seats.unwrap_or(&self.seats);
        let groups = groups.unwrap_or(&self.groups);
        // A graph the world took from a retail save's chunk `0x34` is not written into the
        // image: the save keeps that chunk's bytes, so the next load reads the very table, and an
        // unchanged world writes the source file byte for byte. A graph the world changed since
        // is written as before.
        let source_tree = if self.trailer_dumps().is_empty() {
            let side = world.quads.node(0).map_or(0, |n| n.size);
            dump.chunk(0x34, 0)
                .filter(|c| c.version == 1)
                .and_then(|c| extras::engine_tree(&c.payload, side))
        } else {
            None
        };
        let skip_tree = source_tree.as_ref().is_some_and(|t| t == &world.quads);
        let frame_edit = self.frame_edit(frame, stamp);
        // A retail original's own chunks carry the falling buildings (0x30) and the running spells
        // and effects (0x17/0x0F, SAVE-01-T60). Whether this world took that state over is the
        // explicit flag `apply_rts` set; an empty spell table is not evidence of a raw load (a
        // world played on until every spell and effect ended is empty too). When the world was not
        // taken over, or still holds exactly the source's running state, the image leaves it to
        // the source chunks. When it differs, the image must carry the world's state in full --
        // even when that state is empty -- so an ended spell, delivery, building hit, effect or
        // fall cannot come back from the source's chunks.
        let source_falling = retailstate::falling(&dump, world);
        let source_running = retailstate::running(&dump, world);
        let source_carries_running = !source_falling.is_empty()
            || source_running.max_used != 0
            || source_running.last_effect != 0
            || !source_running.slots.is_empty()
            || !source_running.lists.is_empty()
            || !source_running.chains.is_empty()
            || !source_running.deliveries.is_empty()
            || !source_running.building_hits.is_empty()
            || !source_running.shots.is_empty()
            || !source_running.effects.is_empty();
        let originals = self.is_the_originals();
        let taken_over = self.running_taken_over.get();
        let leave_running = originals && !taken_over;
        let running_matches =
            taken_over && source_running.is_in(world) && source_falling == world.rts.falling;
        let skip_running = originals && (leave_running || running_matches);
        let explicit = extras::Skip {
            tree: false,
            leave_falling: false,
            leave_spells: false,
            explicit_running: source_carries_running,
        };
        let extras = if skip_tree {
            // Only a save that writes every one of the source's own chunks leaves the graph out
            // (the source's image, empty for a retail save, stays then, so the file is the
            // source's byte for byte). A save that differs in anything carries the graph, so a
            // reload keeps the table our paths were computed on: the engine's graph is not a
            // build, so leaving it out would lose it.
            let skip = extras::Skip {
                tree: true,
                leave_falling: skip_running,
                leave_spells: skip_running,
                explicit_running: source_carries_running,
            };
            let plain = extras::capture_full(world, prologue, seats, groups, skip);
            if dump_unchanged
                // The engine's own per-map files stay in the source (`trailer_edit`).
                && platforms
                    .iter()
                    .filter(|p| !self.retail().contains(p))
                    .eq(self.trailer_dumps())
                && plain == self.extras
                && frame_edit.is_none()
            {
                plain
            } else {
                extras::capture_full(world, prologue, seats, groups, explicit)
            }
        } else {
            let skip = extras::Skip {
                tree: false,
                leave_falling: skip_running,
                leave_spells: skip_running,
                explicit_running: source_carries_running,
            };
            let plain = extras::capture_full(world, prologue, seats, groups, skip);
            if dump_unchanged
                && platforms
                    .iter()
                    .filter(|p| !self.retail().contains(p))
                    .eq(self.trailer_dumps())
                && plain == self.extras
                && frame_edit.is_none()
            {
                plain
            } else {
                extras::capture_full(world, prologue, seats, groups, explicit)
            }
        };
        if let Some(edit) = self.trailer_edit(platforms, &extras)? {
            outer.push(edit);
        }
        outer.extend(frame_edit);
        let edits = SaveEdits { outer, dumps };
        let written = self.source.write_with_edits(&edits).map_err(container)?;
        // Chunks a save may gain (the chunk-edit writer only replaces chunks it finds): the
        // formation table (0x0E) when the source dump has none and the world holds formations,
        // and the object manager's field list (0x29, 0x0071DB20) when the source dump has none
        // and the world holds sown fields. Each is appended at the engine's version.
        let mut append: Vec<(u32, u16, Vec<u8>)> = Vec::new();
        append.extend(ui_appends);
        if let Some(payload) = append_formations {
            append.push((
                u32::from(CHUNK_FORMATIONS),
                FORMATION_CHUNK_VERSION,
                payload,
            ));
        }
        if let Some(payload) = rtssave::field_chunk_to_add(&dump, world) {
            append.push((u32::from(rtssave::CHUNK_FIELDS), 1, payload));
        }
        let mut written = written;
        for (id, version, payload) in append {
            let file = SaveFile::parse(&written).map_err(container)?;
            written = file
                .write_dump_chunk(&self.dump, id, version, &payload)
                .map_err(container)?;
        }
        Ok(written)
    }

    /// The `0x1B5A` edit that appends the platform dumps after the engine's list, or `None` when
    /// the source's payload already says the same thing (an unchanged resave stays byte-identical).
    fn trailer_edit(
        &self,
        platforms: &[platform::PlatformDump],
        extras: &[u8],
    ) -> Result<Option<sf_save::ChunkEdit>, SaveGameError> {
        // The engine's own per-map files stay in the source; only a map that changed since the
        // load (or came from elsewhere) goes into the trailer.
        let own: Vec<platform::PlatformDump> = platforms
            .iter()
            .filter(|p| !self.retail().contains(p))
            .cloned()
            .collect();
        let platforms = own.as_slice();
        let Some(chunk) = self.source.chunk(platform::TRAILER_CHUNK, 0) else {
            if platforms.is_empty() && extras.is_empty() {
                return Ok(None);
            }
            // A retail map save has no `0x1B5A` (only a char save does): the chunk is added,
            // holding the engine's empty list (`n = 0`) and the trailer (SAVE-01-T41).
            let payload = platform::write_outer_payload_with(&[0, 0, 0, 0], platforms, extras)?;
            return Ok(Some(sf_save::ChunkEdit {
                id: u32::from(platform::TRAILER_CHUNK),
                payload,
            }));
        };
        if platforms == self.trailer_dumps() && extras == self.extras.as_slice() {
            // The trailer the save was loaded with is written back untouched.
            return Ok(None);
        }
        let engine_len = platform::engine_list_len(&chunk.payload)
            .ok_or_else(|| SaveGameError::Chunk("the save's 0x1B5A list is cut short".into()))?;
        let engine = chunk
            .payload
            .get(..engine_len)
            .ok_or_else(|| SaveGameError::Chunk("the save's 0x1B5A list is cut short".into()))?;
        let payload = platform::write_outer_payload_with(engine, platforms, extras)?;
        Ok(Some(sf_save::ChunkEdit {
            id: chunk.id,
            payload,
        }))
    }
}

/// Read a save file from disk and build its world.
pub fn load_file(
    path: &Path,
    ctx: &LoadContext<'_>,
) -> Result<(World, SaveSession), SaveGameError> {
    let bytes = std::fs::read(path)
        .map_err(|e| SaveGameError::Container(format!("read {}: {e}", path.display())))?;
    load(&bytes, ctx)
}

/// Build the world a save holds: the retail map first, then the dump's dynamic state.
pub fn load(bytes: &[u8], ctx: &LoadContext<'_>) -> Result<(World, SaveSession), SaveGameError> {
    let source = SaveFile::parse(bytes).map_err(container)?;
    // The readers below each open the player database's dump for themselves.
    let _memo = source.memo_dumps();
    let dump_name = current_dump_name(&source)?;
    let dump = source.dump(&dump_name).map_err(container)?;

    let map_path = {
        let c = dump
            .chunk(CHUNK_MAP_PATH, 0)
            .ok_or_else(|| SaveGameError::Chunk("the dump has no map path (0x1C)".into()))?;
        read_wstr(&c.payload)?
    };
    let map_raw = (ctx.map_bytes)(&map_path)
        .ok_or_else(|| SaveGameError::Map(format!("{map_path} is not available")))?;
    // The camera's block, verbatim (chunk `0xFA1`, CAM-01-10): the app decodes the view and
    // restores it, and a resave keeps the source bytes when the view has not moved.
    let camera = dump.chunk(camera::CHUNK, 0).map(|c| c.payload.clone());
    let doc =
        MapDocument::parse(&map_raw).map_err(|e| SaveGameError::Map(format!("{map_path}: {e}")))?;
    let grid = MapGrid::from_map_with(&doc, ctx.footprints)
        .map_err(|e| SaveGameError::Map(format!("{map_path}: {e}")))?;
    let mut world = World::new(grid, ctx.jobs.clone());
    // The map's portal objects (CAMPAIGN-01-01); the specials come with the RTS state.
    world.place_campaign_objects(&doc);
    // The map's weather roulette (chunk `0x2C`, RENDER-03-19): the scheduler consumes its roll
    // byte against these weights.
    world.set_weather_roulette(
        doc.views
            .byte_list
            .as_ref()
            .map(|b| b.values.clone())
            .unwrap_or_default(),
    );

    let need = |base: u16, version: u16| -> Result<&sf_save::SaveChunk, SaveGameError> {
        let c = dump
            .chunk(base, 0)
            .ok_or_else(|| SaveGameError::Chunk(format!("the dump has no chunk 0x{base:02X}")))?;
        if c.version != version {
            return Err(SaveGameError::Chunk(format!(
                "chunk 0x{base:02X} is version {}, only version {version} is read",
                c.version
            )));
        }
        Ok(c)
    };

    savegame::read_cells(
        &mut world.grid,
        &need(CHUNK_CELLS, CELL_CHUNK_VERSION)?.payload,
    )
    .map_err(|e| chunk("cells", e))?;
    world.rebuild_quads();
    // The work marks are the cell array's `0x100` flags (RTS-01-23): a farmer's sow cell, a
    // chosen tree or a fish keeps its mark across the load.
    world.adopt_loaded_marks();
    let clock = &need(CHUNK_CLOCK, CLOCK_CHUNK_VERSION)?.payload;
    let (rng, step) = savegame::read_clock(clock).map_err(|e| chunk("clock", e))?;
    world.rng = rng;
    world.tick = u64::from(step);
    world.set_monument_bullets(savegame::read_clock_option(clock) != 0);
    // The other maps' dumps, after the engine's list in `0x1B5A` (SAVE-01-T8). A save without
    // the trailer is a retail save (or one that never left its first map): no dumps, and the
    // source's payload is kept as it is. What does not read is kept out and reported
    // (REVISIT-001).
    let read = source
        .chunk(platform::TRAILER_CHUNK, 0)
        .map(|c| platform::read_trailer_lossy(&c.payload))
        .unwrap_or_default();
    let (dumps, extras_image, mut issues) = (read.dumps, read.extras, read.issues);
    // The maps the engine's own files carry (a retail save holds every map the player left as
    // `<stem>.sav` beside the current map's dump; O5-4, SAVE-01-T53).
    let retail = platform::retail_dumps(&source, &dump_name, &dumps, &mut issues);
    for issue in &issues {
        eprintln!("spellforce: save: {issue}");
    }
    // The database client's three command streams (chunk `0x816`, SAVE-01 Q2) and the player
    // database's two data pages (`0x7FE` goods, `0x814`): read here as data - the dump's own
    // buffers and rows - so a save writes the model and not the source's bytes. A chunk that
    // does not decode stays absent from the model and is copied as it was; a dump without one
    // stays without one (the engine's loader treats a missing `0x816` as success).
    let commands = match dump.chunk(sf_save::commandstreams::COMMAND_STREAMS_CHUNK_ID, 0) {
        Some(c) => match sf_save::commandstreams::CommandStreams::decode(&c.payload) {
            Ok(s) => Some(s),
            Err(e) => {
                issues.push(format!("the database client's command streams: {e}"));
                None
            }
        },
        None => None,
    };
    let pages = match dbpages::DbPages::read(&source) {
        Ok(p) => p,
        Err(e) => {
            issues.push(format!("the player database's pages: {e}"));
            dbpages::DbPages::default()
        }
    };
    // A save from before the live building table was written into the engine chunk holds the
    // map's original list there; its trailer's capture of this map, taken at this clock, is right
    // (REVISIT-004).
    let building_override = platform::current_map_buildings(&dumps, &map_path, step);
    // The weather scheduler (chunk `0x2B`): the step words and the roll byte (RENDER-03-19). The
    // roll byte is the last stage-9 draw; a chunk the codec cannot read (an older or cut save)
    // falls back to the roll byte alone, as before. The chunk carries no roulette - that is the
    // map's (chunk `0x2C`, set above) - and no slot: both stay what the world has.
    match dump
        .chunk(CHUNK_WEATHER, 0)
        .map(|c| savegame::read_weather(&c.payload))
    {
        Some(Ok((scheduler, roll))) => {
            savegame::apply_weather(&mut world.weather, &scheduler);
            world.weather_roll = roll;
        }
        _ => {
            world.weather_roll = dump
                .chunk(CHUNK_WEATHER, 0)
                .and_then(|c| c.payload.get(WEATHER_ROLL_AT).copied())
                .unwrap_or(rng.words().0 as u8);
        }
    }
    let stream = FigureStream::parse(&need(CHUNK_FIGURES, FIGURE_CHUNK_VERSION)?.payload)
        .map_err(|e| chunk("figures", e))?;
    let carry = savegame::apply_figures(&mut world, stream).map_err(|e| chunk("figures", e))?;
    // The delayed-event queue (chunk `0x27` v1, loader 0x006EF990): the records resume
    // their countdowns where the save took them.
    if let Some(c) = dump.chunk(CHUNK_DELAYED, 0).filter(|c| c.version == 1) {
        world.set_delayed_events(savegame::read_delayed(&c.payload));
    }
    // The formations (chunk 0x0E, save 0x007106CD / load 0x0070FB25), after the figures they
    // name. The engine's loader also takes version 3 (no pace byte) and ignores other versions.
    if let Some(c) = dump
        .chunk(CHUNK_FORMATIONS, 0)
        .filter(|c| c.version == 4 || c.version == 3)
    {
        savegame::FormationTable::decode(&c.payload, c.version)
            .map_err(|e| chunk("formations", e))?
            .apply(&mut world);
    }
    // The object table (SAVE-01-T3): the save carries the world's current table, so what a
    // script changed, placed or removed before the save stands after the load. This replaces
    // the map-derived table `place_campaign_objects` built.
    objsave::apply(&dump, &mut world);
    // The per-player statistics counters (chunk 0x05 v3, UI-01-91c).
    if let Some(c) = dump
        .chunk(statssave::CHUNK, 0)
        .filter(|c| c.version == statssave::VERSION)
    {
        world.player_stats = statssave::read(&c.payload);
    }
    // The avatar placement (`0x006BA730` -> `0x0074CE10`, SAVE-01-T27) runs at a game **start**:
    // our start paths call `World::start_player_stats` (free game, campaign, computer seats), and
    // a load reads the chunk as it is. Applying it here as well would give a save that carries no
    // record one after the load, so the world would not round-trip (the `players` part of the
    // sync image); every retail save carries the record already (121 of 121 checked), so the load
    // does not need to invent it. Open for a later lane: whether the engine's load also places the
    // avatar, with a test world that starts from the engine's own state.
    // The buildings, for the script conditions (SCRIPT-01-T3). The chunk is still written back
    // from the source save, unchanged.
    if let Some(payload) = building_override.as_deref().or_else(|| {
        dump.chunk(CHUNK_BUILDINGS, 0)
            .filter(|c| c.version == 11)
            .map(|c| c.payload.as_slice())
    }) {
        world.buildings = sf_game::buildings::Buildings::from_save_chunk(payload)
            .map_err(|e| SaveGameError::Chunk(e.to_string()))?;
    }
    // The loot parts live in the player database. The controller's own random stream is not in
    // any chunk (SAVE-01-T4), so it restarts from the saved step.
    let loot = lootsave::read(&source, &dump, &mut world);
    // The figure loader's ability-slot re-check (0x006AE300, FIG-STAT-T5): the avatar
    // record's slots are collected after the figures and the player database are in, as
    // the engine's loader does per record (the 0xFF clear of the record block is not
    // mirrored: the resave keeps the loaded record bytes, SAVE-01 identity).
    figrecord::migrate_avatar_slots(&carry, &mut world);
    // The map start the game had (the hero block's second position triplet, SAVE-01-T20): the
    // engine writes the initial bind point there at a start (0x005A1A40) and a load restores
    // it, so a free game's chosen seat cell and a campaign's first bindstone both come back.
    // The app's own campaign rule sets the same cell again from the map.
    // A block whose point lies on another map holds no cell of this one.
    if let Some(cell) = lootsave::hero_block_start(&source).filter(|_| {
        world.platform == 0
            || lootsave::hero_block_active(&source).is_none_or(|p| world.is_this_map(p.platform))
    }) {
        world.map_start = Some(cell);
    }
    // The rune board, the hero records and the characters' worn items (HERO-01-10); the hero
    // slots come with the RTS state (`apply_rts`).
    let heroes = herosave::read(&source, &mut world);
    // The active bind point (0x00650710 writes it only for an entry of the list). A save of ours
    // from before the version kept the start point there: its active point is the list's last entry.
    if extras::image_version(&extras_image).is_none_or(|v| v >= extras::BIND_AND_FALL) {
        if let Some(point) = lootsave::hero_block_active(&source) {
            world.set_active_bind_point_for(sf_game::avatar::HERO_OWNER, point);
        }
    }
    // The strategy AI, once the figures are in (its rebuild reads their clan bytes and leaders).
    let ai = aisave::read(&dump, &mut world);
    world.loot.rng = sf_game::loot::loot_stream(step as u16);
    // The other maps' dumps, after the engine's list in `0x1B5A` (SAVE-01-T8). A save without
    // the trailer is a retail save (or one that never left its first map): no dumps, and the
    // source's payload is kept as it is.

    // The respawn requests, formations and order queues (r42), once the figures are in.
    let saved_tuning = extras::apply(&mut world, &extras_image)?;
    // The prologue game's created hero the save carries (SAVE-01-T17): empty for a save from
    // before the record and for a game without a prologue.
    let prologue = extras::prologue_of_image(&extras_image).unwrap_or_default();
    // The computer seats' decision state the save carries (SAVE-01-T19): empty for a save from
    // before the record, and for a save of a game with no computer seat.
    let seats = extras::seats_of_image(&extras_image).unwrap_or_default();
    // The player's control groups (SAVE-01-T50): empty for a save from before version 16.
    let groups = extras::groups_of_image(&extras_image).unwrap_or_default();

    let session = SaveSession {
        source,
        dump: dump_name,
        map_path,
        carry,
        loot,
        ai,
        heroes,
        trailer_len: dumps.len(),
        all_dumps: dumps.into_iter().chain(retail).collect(),
        extras: extras_image,
        prologue,
        seats,
        groups,
        camera,
        commands,
        pages,
        tuning: saved_tuning,
        issues,
        building_override,
        running_taken_over: Cell::new(false),
    };
    Ok((world, session))
}

/// The dump of the current map: the file the outer `0x1C` names (SAVE-01-03).
pub(crate) fn current_dump_name(save: &SaveFile) -> Result<String, SaveGameError> {
    let outer = save
        .chunk(CHUNK_MAP_PATH, 0)
        .ok_or_else(|| SaveGameError::Container("the save has no 0x1C map file name".into()))?;
    let wanted = read_wstr(&outer.payload)?;
    save.dump_names()
        .into_iter()
        .find(|n| n.eq_ignore_ascii_case(&wanted))
        .ok_or_else(|| SaveGameError::Container(format!("the save holds no dump {wanted}")))
}

fn read_wstr(payload: &[u8]) -> Result<String, SaveGameError> {
    let mut cursor = sf_io::bytes::Cursor::new(payload);
    WStr::read(&mut cursor).map(|w| w.text()).map_err(container)
}

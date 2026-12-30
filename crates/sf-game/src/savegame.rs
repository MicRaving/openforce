// SPDX-License-Identifier: GPL-3.0-or-later
//! The byte-level codecs between a world and a retail platform dump (SAVE-01-08..14, SAVE-01-T2).
//!
//! This module knows the chunk payload layouts of the three chunks a world models: the figure
//! stream (`0x10`), the cell array (`0x1A` slot 0) and the time and random-stream chunk (`0x09`).
//! It knows nothing of containers; `sf-gamesave` (layer 4) opens the save files and hands the
//! decoded payloads to these functions, because this crate may not depend on `sf-save`.
//!
//! Everything the world does not model is carried, not dropped (D13, D21c): a saved figure is kept
//! as the engine's 691-byte record image plus its variable lists, and [`Figure::write_engine_record`]
//! patches only the modelled fields on it.

use std::collections::{BTreeMap, VecDeque};

use crate::direction::PathCode;
use crate::figure::{Cell, Figure, ENGINE_RECORD_SIZE};
use crate::formation::{Formation, Formations, Member, INITIAL_HEADING};
use crate::map::MapGrid;
use crate::rng::GameRng;
use crate::weather::WeatherScheduler;
use crate::world::{DelayedEvent, World};

/// Why a payload could not be read or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveCodecError(pub String);

impl std::fmt::Display for SaveCodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SaveCodecError {}

fn err<T>(message: impl Into<String>) -> Result<T, SaveCodecError> {
    Err(SaveCodecError(message.into()))
}

/// A bounds-checked reader over a payload.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], SaveCodecError> {
        let end = self.at.checked_add(n);
        match end.and_then(|e| self.bytes.get(self.at..e)) {
            Some(slice) => {
                self.at += n;
                Ok(slice)
            }
            None => err(format!(
                "payload ends at {} but {} more bytes are needed at {}",
                self.bytes.len(),
                n,
                self.at
            )),
        }
    }

    fn u8(&mut self) -> Result<u8, SaveCodecError> {
        Ok(self.take(1)?.first().copied().unwrap_or(0))
    }

    fn u16(&mut self) -> Result<u16, SaveCodecError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([
            b.first().copied().unwrap_or(0),
            b.get(1).copied().unwrap_or(0),
        ]))
    }

    fn u32(&mut self) -> Result<u32, SaveCodecError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([
            b.first().copied().unwrap_or(0),
            b.get(1).copied().unwrap_or(0),
            b.get(2).copied().unwrap_or(0),
            b.get(3).copied().unwrap_or(0),
        ]))
    }

    fn rest(&self) -> usize {
        self.bytes.len() - self.at
    }
}

// ---------------------------------------------------------------------------
// the figure stream (chunk 0x10, version 27)
// ---------------------------------------------------------------------------

/// One step of a figure's stream layout (SAVE-01-11): a run of the record image copied as is, or
/// one of the variable-length parts.
#[derive(Clone, Copy, Debug)]
enum Seg {
    /// `len` bytes at record offset `at`, in stream order.
    Copy(usize, usize),
    /// List A: `u32 n`, `n` words (the stored quad route).
    ListA,
    /// The job record at this record offset: fixed parts, the waypoint list, the last byte.
    Job(usize),
    /// List B: `u16 n`, `n` four-byte entries.
    ListB,
}

/// Record offsets of the 17 attribute blocks and whether each carries the "used" word.
const ATTRIBUTES: [(usize, bool); 17] = [
    (40, false),
    (46, false),
    (52, false),
    (58, false),
    (64, true),
    (72, false),
    (78, true),
    (86, true),
    (94, false),
    (100, false),
    (106, false),
    (112, false),
    (118, false),
    (124, false),
    (130, false),
    (136, false),
    (142, false),
];

const JOB_OFFSETS: [usize; 3] = [521, 573, 625];

/// The stream order of a figure record, field by field. Adjacent fields that the stream writes in
/// record order are one run.
fn layout() -> Vec<Seg> {
    let mut segs = vec![Seg::Copy(0, 40)];
    for (at, used) in ATTRIBUTES {
        // base, equipment bonus, buff; the type byte at +5 is not stored.
        segs.push(Seg::Copy(at, 5));
        if used {
            segs.push(Seg::Copy(at + 6, 2));
        }
    }
    // Equipment ids and the word after them.
    segs.push(Seg::Copy(148, 34));
    // 15 effect entries, written a, b, d, c.
    for i in 0..15 {
        let base = 182 + 12 * i;
        segs.push(Seg::Copy(base, 4));
        segs.push(Seg::Copy(base + 8, 4));
        segs.push(Seg::Copy(base + 4, 4));
    }
    // 10 ability slots, written bytes 0, 2, 1.
    for i in 0..10 {
        let base = 362 + 3 * i;
        segs.push(Seg::Copy(base, 1));
        segs.push(Seg::Copy(base + 2, 1));
        segs.push(Seg::Copy(base + 1, 1));
    }
    segs.push(Seg::Copy(392, 39));
    segs.push(Seg::ListA);
    segs.push(Seg::Copy(443, 78));
    for at in JOB_OFFSETS {
        segs.push(Seg::Job(at));
    }
    segs.push(Seg::ListB);
    segs.push(Seg::Copy(689, 2));
    segs
}

/// The fixed pieces of one job record in stream order: `(offset, length)` relative to the job.
const JOB_FIXED_BEFORE: [(usize, usize); 8] = [
    (0, 3),
    (4, 10),
    (16, 2),
    (14, 2),
    (22, 4),
    (18, 4),
    (26, 3),
    (30, 4),
];

/// The action list of the record: 15 slots of 12 bytes from `+182` (`{u16 type, u16 sub, u32,
/// u32}`). A type 0 or 0xFFFF is an empty slot, one below 10000 a spell (0x00679F40: the type is
/// its line, the sub word the spell), 10000 and up a weapon action.
const ACTION_LIST: usize = 182;
const ACTION_SIZE: usize = 12;
const ACTION_SLOTS: usize = 15;
const ACTION_BYTES: usize = ACTION_SIZE * ACTION_SLOTS;
/// The first weapon action, the plain blow.
const BLOW_ACTION: u16 = 10_000;

/// The spells of a record's action list in slot order; empty for a figure without any.
fn action_list_spells(image: &[u8]) -> Vec<u16> {
    image
        .get(ACTION_LIST..ACTION_LIST + ACTION_BYTES)
        .into_iter()
        .flat_map(|list| list.as_chunks::<ACTION_SIZE>().0.iter())
        .filter_map(|slot| {
            let [t0, t1, s0, s1, ..] = *slot;
            let kind = u16::from_le_bytes([t0, t1]);
            let spell = u16::from_le_bytes([s0, s1]);
            (kind != 0 && kind < BLOW_ACTION && spell != 0).then_some(spell)
        })
        .collect()
}

/// Write the action list a figure has from its creation: the weapon actions it can use
/// (0x006FF9F5: the blow, then the second blow or the shot), then its spells `(line, spell)`
/// (0x00700C45), each into the next slot; the slots left are 0xFF.
fn write_action_list(image: &mut [u8], figure: &Figure, spells: &[(u16, u16)]) {
    let Some(list) = image.get_mut(ACTION_LIST..ACTION_LIST + ACTION_BYTES) else {
        return;
    };
    list.fill(0xFF);
    let strikes = figure.melee.max_damage > 0 || figure.ranged.max_damage > 0;
    let weapons = [
        (strikes, BLOW_ACTION),
        (figure.dual_wields, crate::figure::DUAL_WIELD_ACTION),
        (figure.shoots, crate::figure::RANGED_ACTION),
    ];
    let entries = weapons
        .into_iter()
        .filter_map(|(has, kind)| has.then_some((kind, 1)))
        .chain(spells.iter().copied());
    for (slot, (kind, sub)) in list
        .as_chunks_mut::<ACTION_SIZE>()
        .0
        .iter_mut()
        .zip(entries)
    {
        slot.fill(0);
        for (to, from) in slot
            .iter_mut()
            .zip(kind.to_le_bytes().into_iter().chain(sub.to_le_bytes()))
        {
            *to = from;
        }
    }
}

/// A figure as a save holds it: the engine's record image with the unsaved bytes zero, the stored
/// quad route and the lists the world does not model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedFigure {
    /// The 691-byte record image. The vector headers and padding are zero.
    pub image: Vec<u8>,
    /// List A: the quad route still ahead (record +0x1AF vector).
    pub route: Vec<u32>,
    /// List B (record +677 vector): `u16 n` entries of four raw bytes.
    pub list_b: Vec<[u8; 4]>,
    /// The three jobs' waypoint lists (current, next, previous): four raw bytes per entry.
    pub waypoints: [Vec<[u8; 4]>; 3],
}

impl SavedFigure {
    /// An all-zero record: the base for a figure that was not in the loaded save.
    pub fn blank() -> Self {
        Self {
            image: vec![0; ENGINE_RECORD_SIZE],
            route: Vec::new(),
            list_b: Vec::new(),
            waypoints: [Vec::new(), Vec::new(), Vec::new()],
        }
    }

    /// The modelled figure.
    pub fn figure(&self) -> Option<Figure> {
        Figure::from_engine_record(&self.image)
    }
}

/// The figure chunk: the table's `max_used` and every live record by handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FigureStream {
    pub max_used: u16,
    pub records: BTreeMap<u16, SavedFigure>,
}

impl FigureStream {
    /// Read chunk `0x10` (version 27). The payload must be consumed exactly.
    pub fn parse(payload: &[u8]) -> Result<Self, SaveCodecError> {
        let segs = layout();
        let mut c = Cursor::new(payload);
        let max_used = c.u16()?;
        let count = c.u32()?;
        let mut records = BTreeMap::new();
        for n in 0..count {
            let handle = c.u16()?;
            let mut fig = SavedFigure::blank();
            for seg in &segs {
                read_seg(&mut c, &mut fig, *seg)
                    .map_err(|e| SaveCodecError(format!("record {n} (handle {handle}): {e}")))?;
            }
            if records.insert(handle, fig).is_some() {
                return err(format!("handle {handle} appears twice"));
            }
        }
        if c.rest() != 0 {
            return err(format!("{} bytes follow the last record", c.rest()));
        }
        Ok(Self { max_used, records })
    }

    /// The chunk payload, records in ascending handle order.
    pub fn to_bytes(&self) -> Result<Vec<u8>, SaveCodecError> {
        let segs = layout();
        let mut out = Vec::new();
        out.extend_from_slice(&self.max_used.to_le_bytes());
        let count = u32::try_from(self.records.len()).or_else(|_| err("too many records"))?;
        out.extend_from_slice(&count.to_le_bytes());
        for (handle, fig) in &self.records {
            if *handle > self.max_used {
                return err(format!(
                    "handle {handle} is above max_used {}",
                    self.max_used
                ));
            }
            out.extend_from_slice(&handle.to_le_bytes());
            for seg in &segs {
                write_seg(&mut out, fig, *seg)?;
            }
        }
        Ok(out)
    }
}

fn put(image: &mut [u8], at: usize, bytes: &[u8]) -> Result<(), SaveCodecError> {
    match image.get_mut(at..at + bytes.len()) {
        Some(dst) => {
            dst.copy_from_slice(bytes);
            Ok(())
        }
        None => err(format!("record offset {at} is outside the image")),
    }
}

fn read_seg(c: &mut Cursor<'_>, fig: &mut SavedFigure, seg: Seg) -> Result<(), SaveCodecError> {
    match seg {
        Seg::Copy(at, len) => {
            let bytes = c.take(len)?;
            put(&mut fig.image, at, bytes)?;
        }
        Seg::ListA => {
            let n = c.u32()?;
            for _ in 0..n {
                fig.route.push(c.u32()?);
            }
        }
        Seg::ListB => {
            let n = c.u16()?;
            for _ in 0..n {
                fig.list_b.push(read4(c)?);
            }
        }
        Seg::Job(base) => {
            for (at, len) in JOB_FIXED_BEFORE {
                let bytes = c.take(len)?;
                put(&mut fig.image, base + at, bytes)?;
            }
            let n = c.u8()?;
            let which = job_index(base);
            let mut list = Vec::new();
            for _ in 0..n {
                list.push(read4(c)?);
            }
            if let Some(slot) = fig.waypoints.get_mut(which) {
                *slot = list;
            }
            let last = c.take(1)?;
            put(&mut fig.image, base + 48, last)?;
        }
    }
    Ok(())
}

fn write_seg(out: &mut Vec<u8>, fig: &SavedFigure, seg: Seg) -> Result<(), SaveCodecError> {
    let slice = |at: usize, len: usize| -> Result<&[u8], SaveCodecError> {
        match fig.image.get(at..at + len) {
            Some(s) => Ok(s),
            None => err(format!("record offset {at} is outside the image")),
        }
    };
    match seg {
        Seg::Copy(at, len) => out.extend_from_slice(slice(at, len)?),
        Seg::ListA => {
            let n = u32::try_from(fig.route.len()).or_else(|_| err("route too long"))?;
            out.extend_from_slice(&n.to_le_bytes());
            for word in &fig.route {
                out.extend_from_slice(&word.to_le_bytes());
            }
        }
        Seg::ListB => {
            let n = u16::try_from(fig.list_b.len()).or_else(|_| err("list B too long"))?;
            out.extend_from_slice(&n.to_le_bytes());
            for entry in &fig.list_b {
                out.extend_from_slice(entry);
            }
        }
        Seg::Job(base) => {
            for (at, len) in JOB_FIXED_BEFORE {
                out.extend_from_slice(slice(base + at, len)?);
            }
            let list = fig
                .waypoints
                .get(job_index(base))
                .map_or(&[][..], Vec::as_slice);
            let n = u8::try_from(list.len()).or_else(|_| err("too many waypoints"))?;
            out.push(n);
            for entry in list {
                out.extend_from_slice(entry);
            }
            out.extend_from_slice(slice(base + 48, 1)?);
        }
    }
    Ok(())
}

fn read4(c: &mut Cursor<'_>) -> Result<[u8; 4], SaveCodecError> {
    let b = c.take(4)?;
    let mut out = [0u8; 4];
    for (dst, src) in out.iter_mut().zip(b) {
        *dst = *src;
    }
    Ok(out)
}

fn job_index(base: usize) -> usize {
    JOB_OFFSETS.iter().position(|&o| o == base).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// the cell array (chunk 0x1A, slot 0, version 6)
// ---------------------------------------------------------------------------

/// Bytes per cell in `0x1A/s0`: `u16 flags`, `u16 sector`, `u8 path bits`.
pub const CELL_RECORD_BYTES: usize = 5;

/// Overwrite the grid's dynamic cell state from a `0x1A/s0` payload (`side * side * 5` bytes).
pub fn read_cells(grid: &mut MapGrid, payload: &[u8]) -> Result<(), SaveCodecError> {
    let side = usize::from(grid.size());
    let want = side * side * CELL_RECORD_BYTES;
    if payload.len() != want {
        return err(format!(
            "the cell array is {} bytes, a {side}x{side} grid needs {want}",
            payload.len()
        ));
    }
    let mut c = Cursor::new(payload);
    for y in 0..grid.size() {
        for x in 0..grid.size() {
            let flags = c.u16()?;
            let sector = c.u16()?;
            let path_bits = c.u8()?;
            grid.set_dynamic(Cell::new(x, y), flags, sector, path_bits);
        }
    }
    Ok(())
}

/// The `0x1A/s0` payload of a grid.
pub fn write_cells(grid: &MapGrid) -> Vec<u8> {
    let mut out = Vec::with_capacity(grid.cells().len() * CELL_RECORD_BYTES);
    for cell in grid.cells() {
        out.extend_from_slice(&cell.flags.to_le_bytes());
        out.extend_from_slice(&cell.sector.to_le_bytes());
        out.push(cell.path_bits);
    }
    out
}

// ---------------------------------------------------------------------------
// the time and random-stream chunk (0x09, version 3)
// ---------------------------------------------------------------------------

/// Where the option word lies in chunk `0x09`: after the three RNG words, the step and the
/// flag byte (0x006AD350, CORE-01-14).
const OPTION_AT: usize = 11;

/// The delayed-event queue's chunk payload (chunk `0x27` v1, 0x006EF990): six-byte records
/// `{ticks u16, figure u16, kind u8, cell u8}` in queue order, no header. A trailing
/// partial record is ignored, as the engine reads `remaining / 6` records.
pub fn read_delayed(payload: &[u8]) -> Vec<DelayedEvent> {
    payload
        .as_chunks::<6>()
        .0
        .iter()
        .map(|r| {
            let [a, b, c, d, e, f] = *r;
            DelayedEvent {
                ticks: u16::from_le_bytes([a, b]),
                figure: u16::from_le_bytes([c, d]),
                kind: e,
                cell: f,
            }
        })
        .collect()
}

/// The world's delayed-event queue as its chunk payload (see [`read_delayed`]).
pub fn write_delayed(world: &World) -> Vec<u8> {
    let mut out = Vec::with_capacity(world.delayed_events().len() * 6);
    for e in world.delayed_events() {
        out.extend_from_slice(&e.ticks.to_le_bytes());
        out.extend_from_slice(&e.figure.to_le_bytes());
        out.push(e.kind);
        out.push(e.cell);
    }
    out
}

/// The state block's option word, the bindstone bullet's gate (WORLD-01-6); 0 for a payload
/// too short to hold it (an older chunk layout, which the engine reads as 0).
pub fn read_clock_option(payload: &[u8]) -> u32 {
    payload
        .get(OPTION_AT..OPTION_AT + 4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

/// `payload` with the option word `on` (1 or 0, the two the engine writes, 0x005BB650). A word
/// that already reads the same way is kept, as is a payload too short to hold one.
pub fn write_clock_option(payload: &mut [u8], on: bool) {
    if (read_clock_option(payload) != 0) == on {
        return;
    }
    if let Some(word) = payload.get_mut(OPTION_AT..OPTION_AT + 4) {
        word.copy_from_slice(&u32::from(on).to_le_bytes());
    }
}

/// The random stream's three words and the step counter of chunk `0x09` (SAVE-01-14). The
/// flag byte at 10 is not read; the option word is [`read_clock_option`]'s.
pub fn read_clock(payload: &[u8]) -> Result<(GameRng, u32), SaveCodecError> {
    let mut c = Cursor::new(payload);
    let (a, b, d) = (c.u16()?, c.u16()?, c.u16()?);
    let step = c.u32()?;
    Ok((GameRng::from_words(a, b, d), step))
}

/// The chunk payload with the world's RNG and step written over `original`; every other byte of
/// `original` is kept.
pub fn write_clock(original: &[u8], rng: &GameRng, step: u32) -> Result<Vec<u8>, SaveCodecError> {
    if original.len() < 10 {
        return err(format!(
            "the clock chunk is {} bytes, at least 10 are needed",
            original.len()
        ));
    }
    let mut out = original.to_vec();
    let (a, b, c) = rng.words();
    put(&mut out, 0, &a.to_le_bytes())?;
    put(&mut out, 2, &b.to_le_bytes())?;
    put(&mut out, 4, &c.to_le_bytes())?;
    put(&mut out, 6, &step.to_le_bytes())?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// the weather scheduler chunk (0x2B)
// ---------------------------------------------------------------------------

/// The part of chunk `0x2B` the world models: `{last roll step, next roll step, min spacing, max
/// spacing, roll byte}` (RENDER-03-19). Neither the slot nor the map's roulette is saved: the slot
/// is picked again at the next roll, and the roulette comes from the map (chunk `0x2C`). A caller
/// that already has the map's roulette keeps it ([`apply_weather`]). Returns the scheduler and the
/// roll byte (the world's `weather_roll`).
pub fn read_weather(payload: &[u8]) -> Result<(WeatherScheduler, u8), SaveCodecError> {
    let mut c = Cursor::new(payload);
    let last = c.u32()?;
    let next = c.u32()?;
    let min = c.u32()?;
    let max = c.u32()?;
    let roll = c.u8()?;
    Ok((
        WeatherScheduler {
            last_roll_step: last,
            next_roll_step: next,
            min_spacing: min,
            max_spacing: max,
            slot: crate::weather::NO_SLOT,
            settled: false,
            roulette: Vec::new(),
        },
        roll,
    ))
}

/// Copy the words chunk `0x2B` carries into a world's scheduler, keeping what the chunk does not
/// carry: the map's roulette (chunk `0x2C`) and the slot (picked again at the next roll).
pub fn apply_weather(scheduler: &mut WeatherScheduler, saved: &WeatherScheduler) {
    scheduler.last_roll_step = saved.last_roll_step;
    scheduler.next_roll_step = saved.next_roll_step;
    scheduler.min_spacing = saved.min_spacing;
    scheduler.max_spacing = saved.max_spacing;
}

/// The chunk payload with the world's scheduler and roll byte written over `original`; every other
/// byte of `original` is kept.
pub fn write_weather(
    original: &[u8],
    scheduler: &WeatherScheduler,
    roll: u8,
) -> Result<Vec<u8>, SaveCodecError> {
    if original.len() < 17 {
        return err(format!(
            "the weather chunk is {} bytes, at least 17 are needed",
            original.len()
        ));
    }
    let mut out = original.to_vec();
    put(&mut out, 0, &scheduler.last_roll_step.to_le_bytes())?;
    put(&mut out, 4, &scheduler.next_roll_step.to_le_bytes())?;
    put(&mut out, 8, &scheduler.min_spacing.to_le_bytes())?;
    put(&mut out, 12, &scheduler.max_spacing.to_le_bytes())?;
    put(&mut out, 16, &[roll])?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// the formation table (chunk 0x0E, versions 4 and 3)
// ---------------------------------------------------------------------------

/// The version the engine's formation writer emits (`CreateChunkStream(0xE, 0, 4, 0x100000)`,
/// 0x007106CD). The loader 0x0070FB25 also reads version 3, whose payload has no pace byte.
pub const FORMATION_CHUNK_VERSION: u16 = 4;

/// The formation table a chunk `0x0E` holds (FORMATION-01-02): the records in id order, the last
/// id made and the pace of the formation processed last. The compass table is not saved; the
/// engine's load ends at 0x00710F76 with heading 6, so [`FormationTable::apply`] restores it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FormationTable {
    pub formations: Vec<Formation>,
    pub last_id: u16,
    pub pace: u8,
}

impl FormationTable {
    /// The table of a world's container, in id order.
    pub fn of(world: &World) -> Self {
        let (last_id, pace, _) = world.formations.counters();
        Self {
            formations: world.formations.iter().cloned().collect(),
            last_id,
            pace,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.formations.is_empty()
    }

    /// Put the table into a world whose figures are loaded: the container, and every member's
    /// figure field (record `+507`), as the engine's load 0x0070FB25 restores it.
    pub fn apply(self, world: &mut World) {
        for f in &self.formations {
            for member in f.members.keys() {
                if let Some(figure) = world.figure_mut(*member) {
                    figure.formation = f.id;
                }
            }
        }
        world.formations =
            Formations::restore(self.formations, (self.last_id, self.pace, INITIAL_HEADING));
    }

    /// Read a chunk payload at `version`: 4, or 3 without the leading pace byte. The payload must
    /// be consumed exactly; a corrupt count is refused before it allocates.
    pub fn decode(payload: &[u8], version: u16) -> Result<Self, SaveCodecError> {
        let mut c = Cursor::new(payload);
        let pace = match version {
            4 => c.u8()?,
            3 => 0,
            other => {
                return err(format!(
                    "the formation chunk is version {other}; versions 4 and 3 are read"
                ));
            }
        };
        let last_id = c.u16()?;
        let count = c.u8()?;
        let mut formations = Vec::with_capacity(usize::from(count));
        for n in 0..count {
            formations.push(
                read_formation(&mut c)
                    .map_err(|e| SaveCodecError(format!("formation {n}: {e}")))?,
            );
        }
        if c.rest() != 0 {
            return err(format!("{} bytes follow the last formation", c.rest()));
        }
        Ok(Self {
            formations,
            last_id,
            pace,
        })
    }

    /// The chunk payload at `version`. The engine's stream counts the formations, the members and
    /// the history steps in one byte each, so more than 255 of any is refused, never truncated.
    pub fn encode(&self, version: u16) -> Result<Vec<u8>, SaveCodecError> {
        if version != 4 && version != 3 {
            return err(format!(
                "the formation chunk is written at version 4 (or 3); {version} was asked for"
            ));
        }
        let mut out = Vec::new();
        if version == 4 {
            out.push(self.pace);
        }
        out.extend_from_slice(&self.last_id.to_le_bytes());
        let count =
            u8::try_from(self.formations.len()).or_else(|_| err("more than 255 formations"))?;
        out.push(count);
        for f in &self.formations {
            write_formation(&mut out, f)?;
        }
        Ok(out)
    }
}

fn read_formation(c: &mut Cursor<'_>) -> Result<Formation, SaveCodecError> {
    let id = c.u16()?;
    let leader = (c.u16()?, c.u16()?);
    let target = (c.u16()?, c.u16()?);
    let countdown = c.u16()?;
    let fraction = c.u16()?;
    let path = PathCode(c.u32()?);
    let (last_step, heading, flags, kind) = (c.u8()?, c.u8()?, c.u8()?, c.u8()?);
    let field_2a = c.u16()?;
    let mode = c.u8()?;
    let count = c.u8()?;
    let mut members = BTreeMap::new();
    for _ in 0..count {
        let figure = c.u16()?;
        let offset = (c.u32()? as i32, c.u32()? as i32);
        let slot = (c.u32()? as i32, c.u32()? as i32);
        let refresh = c.u8()? != 0;
        members.insert(
            figure,
            Member {
                offset,
                slot,
                refresh,
            },
        );
    }
    let count = c.u8()?;
    let mut history = VecDeque::with_capacity(usize::from(count));
    for _ in 0..count {
        history.push_back(c.u8()?);
    }
    let count = c.u32()?;
    let count = usize::try_from(count).or_else(|_| err("a route count does not fit this host"))?;
    if count > c.rest() / 4 {
        return err(format!(
            "{count} route nodes do not fit the {} bytes left",
            c.rest()
        ));
    }
    let mut route = Vec::with_capacity(count);
    for _ in 0..count {
        route.push(c.u32()?);
    }
    Ok(Formation {
        id,
        leader,
        target,
        countdown,
        fraction,
        path,
        last_step,
        heading,
        flags,
        kind,
        mode,
        field_2a,
        members,
        history,
        route,
    })
}

fn write_formation(out: &mut Vec<u8>, f: &Formation) -> Result<(), SaveCodecError> {
    out.extend_from_slice(&f.id.to_le_bytes());
    for v in [
        f.leader.0,
        f.leader.1,
        f.target.0,
        f.target.1,
        f.countdown,
        f.fraction,
    ] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&f.path.0.to_le_bytes());
    for b in [f.last_step, f.heading, f.flags, f.kind] {
        out.push(b);
    }
    out.extend_from_slice(&f.field_2a.to_le_bytes());
    out.push(f.mode);
    let count = u8::try_from(f.members.len()).or_else(|_| err("more than 255 members"))?;
    out.push(count);
    for (figure, m) in &f.members {
        out.extend_from_slice(&figure.to_le_bytes());
        for v in [m.offset.0, m.offset.1, m.slot.0, m.slot.1] {
            out.extend_from_slice(&(v as u32).to_le_bytes());
        }
        out.push(u8::from(m.refresh));
    }
    let count = u8::try_from(f.history.len()).or_else(|_| err("more than 255 history steps"))?;
    out.push(count);
    out.extend(f.history.iter().copied());
    let count = u32::try_from(f.route.len()).or_else(|_| err("the route is too long"))?;
    out.extend_from_slice(&count.to_le_bytes());
    for node in &f.route {
        out.extend_from_slice(&node.to_le_bytes());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// world <-> chunks
// ---------------------------------------------------------------------------

/// What a world does not model, kept from the save it was loaded from: the saved figure images
/// (their unmodelled bytes, lists and waypoints) and the table's `max_used`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carry {
    pub max_used: u16,
    pub figures: BTreeMap<u16, SavedFigure>,
}

impl Carry {
    pub fn empty() -> Self {
        Self {
            max_used: 0,
            figures: BTreeMap::new(),
        }
    }
}

/// Fill a world's figures and routes from the figure chunk and return what it does not model.
pub fn apply_figures(world: &mut World, stream: FigureStream) -> Result<Carry, SaveCodecError> {
    for (handle, saved) in &stream.records {
        let Some(figure) = saved.figure() else {
            return err(format!("record {handle} is not a figure record"));
        };
        // The engine's record carries the figure kind in the current job's byte (+2): 11 for an
        // ordinary unit-table figure, 17 for a merchant, 10 for the avatar. The world's creation
        // writes the same byte (`UnitCatalog::build_figure`, COMBAT-01-32), so the loaded figure
        // keeps the kind its record holds - no mapping either way.
        world.insert(*handle, figure);
        // The record's action slots are the figure's memorised bar and recast stamps (SPELL-01-07,
        // SAVE-01-T60): adopt them into the world so a raw load/resave keeps them and an own-save
        // load has the same spellbooks and cooldowns the world that saved held.
        let slots = crate::spells::actions::actions_of(&saved.image);
        world.adopt_action_slots(*handle, &slots);
        world.set_route(*handle, saved.route.clone());
        // The record's action slots hold the spells the figure was created with (+182,
        // 0x00700C45 -> 0x006F7C2B), so they win over what its saved level and race would give: a
        // dwarf that ranked up and a figure whose race a script changed keep theirs. A record
        // without a spell (a save of ours before spells219) leaves the ones `insert` gave.
        let book = action_list_spells(&saved.image);
        let unit = world
            .figure(*handle)
            .is_some_and(crate::spells::has_unit_spells);
        if unit && !book.is_empty() {
            world.set_spellbook(*handle, book);
        }
    }
    // The avatar's head is part of its figure record (+180, the hero block's `+0x9F`), not of the
    // modelled figure: keep the word so the loaded hero wears the face it was made with.
    if let Some(handle) = world.avatar_of(1) {
        if let Some(saved) = stream.records.get(&handle) {
            if let Some(bytes) = saved
                .image
                .get(180..182)
                .and_then(|b| <[u8; 2]>::try_from(b).ok())
            {
                let head = u16::from_le_bytes(bytes);
                world.avatar_head = head;
                // The figure carries the same word (its own record field, r64).
                if let Some(f) = world.figure_mut(handle) {
                    f.head = head;
                }
            }
        }
    }
    Ok(Carry {
        max_used: stream.max_used,
        figures: stream.records,
    })
}

/// The figure chunk of a world: every live figure, with `carry` supplying the bytes the world
/// does not model. A figure the carry does not know starts from a zero record.
pub fn collect_figures(world: &World, carry: &Carry) -> FigureStream {
    collect_figures_without(world, carry, None)
}

/// [`collect_figures`] with `skip` left out of the stream: a platform dump does not hold the
/// player's avatar, which the player database recreates on arrival (CAMPAIGN-01-09).
pub fn collect_figures_without(world: &World, carry: &Carry, skip: Option<u16>) -> FigureStream {
    let mut records = BTreeMap::new();
    let mut max_used = carry.max_used;
    for (handle, figure) in world.figures() {
        if figure.is_free() || Some(handle) == skip {
            continue;
        }
        let mut saved = carry
            .figures
            .get(&handle)
            .cloned()
            .unwrap_or_else(SavedFigure::blank);
        let carried_head = saved
            .image
            .get(180..182)
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map(u16::from_le_bytes)
            .unwrap_or(0);
        // The kind the save this figure came from carried (record `+523`): a figure the world
        // created after a load has none.
        let carried_kind = saved.image.get(523).copied().unwrap_or(0);
        figure.write_engine_record(&mut saved.image);
        // A figure the carry knows nothing about starts with a blank record (zero action bytes):
        // give it the engine's weapon list from its own weapons, as creation does (0x006FF9F5).
        let blank_slots = crate::spells::actions::actions_of(&saved.image)
            .iter()
            .all(|a| a.kind == 0 && a.id == 0 && a.self_until == 0 && a.other_until == 0);
        if blank_slots
            && figure
                .actions
                .iter()
                .all(|a| *a == crate::spells::actions::FigureAction::empty())
        {
            let initial = crate::spells::actions::weapon_actions(
                figure,
                figure.job.task == crate::figure::KIND_AVATAR,
            );
            // Even a figure without weapons writes the cleared list (`0xFF`), as the engine's
            // figure reset does (0x006AE730), so a reloaded figure has the same slots.
            crate::spells::actions::write_actions(&mut saved.image, &initial);
        }
        // The unit figure's spell bar and recast stamps go into its action slots when the record
        // does not already hold them (SPELL-01-07/50): the engine's own bar lives in the slots.
        crate::spells::actions::write_unit_bar(world, figure, handle, &mut saved.image);
        // The engine's record carries the figure's kind (job `+2` = record `+523`): 11 for an
        // ordinary unit-table figure, 17 for a merchant, 10 for the avatar. Every creation path
        // writes it into the world's figure (COMBAT-01-32), so the record already holds it; a
        // figure some caller left at 0 (a bare fixture) gets the kind the save it came from
        // carried, else the table's (the avatar shaped figure is 10).
        if figure.job.task == 0 {
            let kind = if carried_kind != 0 {
                carried_kind
            } else if figure.unit_id == 0 && figure.race == 0 {
                crate::figure::KIND_AVATAR
            } else {
                world
                    .units
                    .as_ref()
                    .map_or(crate::figure::KIND_UNIT, |units| {
                        units.kind_of(figure.unit_id)
                    })
            };
            if let Some(at) = saved.image.get_mut(523) {
                *at = kind;
            }
        }
        // The avatar's head has its own home outside the figure: `World::avatar_head` (the hero
        // block's `+0x9F`, which the engine's creation copies into the record) or the carry the
        // caller built from that block (a fresh save). The record follows it where there is one
        // (r64); a hero's or unit's head is its figure's own.
        if Some(handle) == world.avatar_of(1) {
            let head = if world.avatar_head != 0 {
                world.avatar_head
            } else {
                carried_head
            };
            if head != 0 {
                if let Some(dst) = saved.image.get_mut(180..182) {
                    dst.copy_from_slice(&head.to_le_bytes());
                }
            }
        }
        // The action slots of a unit figure hold its spells (+182). A record that already names
        // them keeps its slots as they are, recharge words and script slots included; one that
        // does not (a figure the world made, or a slot another figure had when the save was
        // read) gets the creation's list.
        let book = world.spellbook(handle);
        if crate::spells::has_unit_spells(figure)
            && !book.is_empty()
            && action_list_spells(&saved.image) != book
        {
            let spells: Vec<(u16, u16)> = book
                .iter()
                .filter_map(|s| world.handlers.spells.row(*s).map(|r| (r.line, *s)))
                .collect();
            write_action_list(&mut saved.image, figure, &spells);
        }
        saved.route = world.route(handle).to_vec();
        max_used = max_used.max(handle);
        records.insert(handle, saved);
    }
    FigureStream { max_used, records }
}

impl World {
    /// Take figures out of the world for good, without a death: the figures a map being left
    /// does not keep (SAVE-01-R10, `Spawn{NotPersistant = TRUE}`). Every structure that names one
    /// forgets it the way the engine's death clean-up does (0x006FF4DA): the hate tables, the jobs
    /// aimed at it, its spells, its place in a formation, its clan and groups; and what the
    /// engine's clean-up leaves to the slot's next owner (a master, a group leader, a queued
    /// order, a corpse's loot, the sight lists, a gatherer's hunt) is cleared here too, so a dump
    /// captured afterwards never names a slot that the next spawn can reuse (SAVE-01-R16).
    /// Nothing dies: no experience, no loot, no events.
    pub fn drop_figures(&mut self, gone: &[u16]) {
        for &h in gone {
            if self.figure(h).is_none() {
                continue;
            }
            self.forget_figure(h);
            self.take_figure(h);
        }
    }

    /// Everything that names the slot `h` forgets it; the figure itself may be out of the table
    /// already (the avatar that left with its player, CAMPAIGN-01-24).
    pub(crate) fn forget_figure(&mut self, h: u16) {
        self.forget_hate(h);
        self.forget_attackers(h);
        self.release_spells_on(h);
        self.leave_formation(h);
        // A formation record that kept the member although the figure's own field did not name it.
        let ids: Vec<u16> = self.formations.iter().map(|f| f.id).collect();
        for id in ids {
            if let Some(f) = self.formations.get_mut(id) {
                f.members.remove(&h);
            }
        }
        self.forget_figure_references(h);
        self.loot.set_corpse_items(h, Vec::new());
        self.clear_route(h);
    }

    /// What names `h` that no clean-up above reached: other figures' records and the AI, the
    /// sight lists and the RTS maps.
    fn forget_figure_references(&mut self, h: u16) {
        let aims = |t: &crate::job::JobTarget| t.kind == 1 && t.index == h;
        for f in self.figures_mut() {
            if aims(&f.job.target) {
                f.job.target = Default::default();
            }
            if aims(&f.next_job.target) {
                f.next_job = Default::default();
            }
            if aims(&f.previous_job.target) {
                f.previous_job = Default::default();
            }
            f.order_queue.retain(|job| !aims(&job.target));
            if f.manual.is_some_and(|m| m.target == h) {
                f.manual = None;
            }
            if f.master == h {
                f.master = 0;
                f.flags &= !crate::figure::figure_flags::FOLLOW;
            }
            if f.group_leader == h {
                f.group_leader = 0;
            }
        }
        // The strategy AI: its clan, its group, a group it led (the next AI pass picks a leader
        // from the members left, 0x00779D90).
        self.ai.member_of.remove(&h);
        self.ai.settled.remove(&h);
        for clan in self.ai.clans.values_mut() {
            clan.members.remove(&h);
            for group in clan.goal.groups.values_mut() {
                group.members.remove(&h);
                if group.leader == h {
                    group.leader = 0;
                }
            }
        }
        let sight = &mut self.ai.sight;
        sight.clear(h);
        for lists in [&mut sight.friends, &mut sight.seen, &mut sight.scout_seen] {
            lists.values_mut().for_each(|list| list.retain(|v| *v != h));
            lists.retain(|_, list| !list.is_empty());
        }
        // The RTS maps keyed by or holding a figure.
        let rts = &mut self.rts;
        rts.hunts.retain(|hunter, prey| *hunter != h && *prey != h);
        rts.meat.remove(&h);
        rts.corpses
            .retain(|collector, corpse| *collector != h && *corpse != h);
        let claims: Vec<(u16, u16, u16)> = rts
            .entry_claims
            .iter()
            .filter(|(_, claimant)| **claimant == h)
            .map(|(key, _)| *key)
            .collect();
        for (building, x, y) in claims {
            // The claim and its occupant word go with the figure (0x006DA9C0).
            rts.clear_entry_claim(building, x, y);
        }
        rts.workers.remove(&h);
        rts.build_backlog.remove(&h);
        rts.rally_follow.retain(|_, figure| *figure != h);
    }

    /// Every place in the world that names a figure the `named` test picks, as one line each.
    /// A check for tests and tools (SAVE-01-R16): after a map's figures were dropped and the dump
    /// restored, nothing may name a dropped slot, and while the map runs nothing may name a free
    /// one. Covers the figures' hate tables and job records, masters and group leaders, the
    /// formations, the clans and groups, the sight lists, the spell table and the RTS maps.
    pub fn figure_references(&self, named: &dyn Fn(u16) -> bool) -> Vec<String> {
        let mut out = Vec::new();
        for (i, f) in self.figures() {
            if f.is_free() {
                continue;
            }
            for e in f.hate.iter().filter(|e| e.figure != 0 && named(e.figure)) {
                out.push(format!("figure {i}: hate entry for {}", e.figure));
            }
            for (what, job) in [
                ("job", &f.job),
                ("next job", &f.next_job),
                ("previous job", &f.previous_job),
            ] {
                if job.target.kind == 1 && job.target.index != 0 && named(job.target.index) {
                    out.push(format!("figure {i}: {what} targets {}", job.target.index));
                }
            }
            for job in &f.order_queue {
                if job.target.kind == 1 && job.target.index != 0 && named(job.target.index) {
                    out.push(format!(
                        "figure {i}: queued order targets {}",
                        job.target.index
                    ));
                }
            }
            if let Some(m) = f.manual.filter(|m| m.target != 0 && named(m.target)) {
                out.push(format!("figure {i}: manual order on {}", m.target));
            }
            if f.master != 0 && named(f.master) {
                out.push(format!("figure {i}: master {}", f.master));
            }
            if f.group_leader != 0 && named(f.group_leader) {
                out.push(format!("figure {i}: group leader {}", f.group_leader));
            }
        }
        for formation in self.formations.iter() {
            for member in formation.members.keys().filter(|m| named(**m)) {
                out.push(format!("formation {}: member {member}", formation.id));
            }
        }
        for (figure, clan) in &self.ai.member_of {
            if named(*figure) {
                out.push(format!("ai: figure {figure} is in clan {clan}"));
            }
        }
        for (id, clan) in &self.ai.clans {
            for m in clan.members.iter().filter(|m| named(**m)) {
                out.push(format!("clan {id}: member {m}"));
            }
            for (gid, group) in &clan.goal.groups {
                for m in group.members.iter().filter(|m| named(**m)) {
                    out.push(format!("clan {id} group {gid}: member {m}"));
                }
                if group.leader != 0 && named(group.leader) {
                    out.push(format!("clan {id} group {gid}: leader {}", group.leader));
                }
            }
        }
        for figure in self.ai.settled.iter().filter(|s| named(**s)) {
            out.push(format!("ai: settled figure {figure}"));
        }
        let sight = &self.ai.sight;
        for (what, lists) in [
            ("friends", &sight.friends),
            ("seen", &sight.seen),
            ("scout", &sight.scout_seen),
        ] {
            for (owner, list) in lists {
                if named(*owner) || list.iter().any(|v| named(*v)) {
                    out.push(format!("sight {what} list of {owner}"));
                }
            }
        }
        let table = &self.handlers.spell_table;
        for (slot, s) in table.iter() {
            for (what, t) in [("source", &s.source), ("target", &s.target)] {
                if t.kind == 1 && t.figure != 0 && named(t.figure) {
                    out.push(format!("spell slot {slot}: {what} {}", t.figure));
                }
            }
        }
        for (figure, _) in table.figure_lists() {
            if named(figure) {
                out.push(format!("spell list of figure {figure}"));
            }
        }
        for d in &table.deliveries {
            if (d.source != 0 && named(d.source)) || (d.target != 0 && named(d.target)) {
                out.push(format!("delivery {} -> {}", d.source, d.target));
            }
        }
        for figure in table.raised.iter().filter(|r| named(**r)) {
            out.push(format!("raised figure {figure}"));
        }
        for (slot, hit) in &table.chains {
            if hit.iter().any(|h| named(*h)) {
                out.push(format!("chain {slot} reached a figure"));
            }
        }
        for (figure, _) in self.loot.corpses() {
            if named(figure) {
                out.push(format!("loot on corpse {figure}"));
            }
        }
        let rts = &self.rts;
        for (hunter, prey) in &rts.hunts {
            if named(*hunter) || named(*prey) {
                out.push(format!("hunt {hunter} -> {prey}"));
            }
        }
        for (collector, corpse) in &rts.corpses {
            if named(*collector) || named(*corpse) {
                out.push(format!("collector {collector} -> corpse {corpse}"));
            }
        }
        for figure in rts.workers.keys().filter(|w| named(**w)) {
            out.push(format!("worker data of {figure}"));
        }
        out
    }
}

/// Whether two worlds hold the same saved state: tick, random stream, cell array, every figure
/// slot, every stored route and the weather scheduler's saved words. (The handler tables and the
/// battle rules are configuration, not state a save holds; the weather's slot is not saved either -
/// chunk `0x2B` carries the two roll steps, the spacings and the roll byte, and the engine picks
/// the slot again at the next roll.)
pub fn same_state(a: &World, b: &World) -> bool {
    let (wa, wb) = (&a.weather, &b.weather);
    a.tick == b.tick
        && a.rng == b.rng
        && a.grid == b.grid
        && a.figures().eq(b.figures())
        && a.figures().all(|(i, _)| a.route(i) == b.route(i))
        && wa.last_roll_step == wb.last_roll_step
        && wa.next_roll_step == wb.next_roll_step
        && wa.min_spacing == wb.min_spacing
        && wa.max_spacing == wb.max_spacing
        && wa.roulette == wb.roulette
        && a.weather_roll == b.weather_roll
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

    #[test]
    fn the_layout_stores_604_bytes_for_a_clean_record() {
        let fig = SavedFigure::blank();
        let stream = FigureStream {
            max_used: 3,
            records: BTreeMap::from([(2, fig)]),
        };
        let bytes = stream.to_bytes().unwrap();
        assert_eq!(bytes.len(), 6 + 604);
        assert_eq!(FigureStream::parse(&bytes).unwrap(), stream);
    }

    #[test]
    fn the_weather_chunk_carries_the_words_and_not_the_slot() {
        // The Rift's roulette; the roll lands on slot 4 with residue 1, so the next roll step is
        // 1338 + 300 + 600 + 12 = 2250.
        let mut scheduler = WeatherScheduler::new();
        scheduler.roulette = vec![0, 0, 0, 70, 30];
        assert!(scheduler.step(1338, 71).is_some());
        assert_eq!(scheduler.next_roll_step, 2250);
        let payload = write_weather(&[0; 17], &scheduler, 71).unwrap();
        assert_eq!(payload.len(), 17);
        let (saved, roll) = read_weather(&payload).unwrap();
        assert_eq!(saved.last_roll_step, 1338);
        assert_eq!(saved.next_roll_step, 2250);
        assert_eq!((saved.min_spacing, saved.max_spacing), (600, 1800));
        assert_eq!(roll, 71);
        // The chunk holds no slot and no roulette: the slot waits for the next roll and the
        // roulette stays the map's.
        assert_eq!(saved.slot, crate::weather::NO_SLOT);
        assert!(saved.roulette.is_empty());

        // A world that reads the chunk back keeps its map's roulette and slot.
        let mut world_scheduler = WeatherScheduler::new();
        world_scheduler.roulette = vec![0, 0, 0, 70, 30];
        world_scheduler.slot = 2;
        apply_weather(&mut world_scheduler, &saved);
        assert_eq!(world_scheduler.last_roll_step, 1338);
        assert_eq!(world_scheduler.next_roll_step, 2250);
        assert_eq!(world_scheduler.roulette, vec![0, 0, 0, 70, 30]);
        assert_eq!(world_scheduler.slot, 2);
    }

    #[test]
    fn lists_and_waypoints_round_trip() {
        let mut fig = SavedFigure::blank();
        fig.route = vec![7, 8, 9];
        fig.list_b = vec![[1, 2, 3, 4]];
        fig.waypoints[1] = vec![[5, 6, 7, 8], [9, 10, 11, 12]];
        fig.image[200] = 0xAB;
        fig.image[600] = 0xCD;
        let stream = FigureStream {
            max_used: 5,
            records: BTreeMap::from([(5, fig)]),
        };
        let bytes = stream.to_bytes().unwrap();
        assert_eq!(bytes.len(), 6 + 604 + 12 + 4 + 8);
        assert_eq!(FigureStream::parse(&bytes).unwrap(), stream);
    }

    /// SAVE-01-62: a slot a script added to the action list (0x006AE0B0: the first
    /// entry of type 0xFFFF takes 12 bytes) is not modelled, and survives the load into a world
    /// and the next save, also after the world changed the figure.
    #[test]
    fn a_script_action_slot_survives_a_save_round_trip() {
        let slot: [u8; 12] = [0x34, 0x12, 7, 0, 1, 2, 3, 4, 5, 6, 7, 8];
        let at = 182 + 12 * 14;
        let mut world = formation_world();
        let mut carried = SavedFigure::blank();
        let figure = *world.figures().next().as_ref().map(|(h, _)| h).unwrap();
        assert!(world
            .figure(figure)
            .unwrap()
            .write_engine_record(&mut carried.image));
        carried.image[at..at + 12].copy_from_slice(&slot);
        let stream = FigureStream {
            max_used: figure,
            records: BTreeMap::from([(figure, carried)]),
        };
        let carry = apply_figures(&mut world, stream).unwrap();
        world.figure_mut(figure).unwrap().countdown = 9;
        let payload = collect_figures(&world, &carry).to_bytes().unwrap();
        let back = FigureStream::parse(&payload).unwrap();
        let record = &back.records[&figure];
        assert_eq!(record.image[at..at + 12], slot);
        assert_eq!(record.figure().unwrap().countdown, 9);
    }

    /// A game saved in the middle of a whirl goes on with it: the mark is a bit of the job record
    /// (FIG-JOB-T4), whatever stands beside the figure when the save is loaded.
    #[test]
    fn a_blows_mark_survives_a_save_round_trip() {
        use crate::handlers::SpecialBlow;
        use crate::job::job_flags;
        for (flag, blow) in [
            (job_flags::ROUND_HIT, SpecialBlow::Whirlwind),
            (job_flags::SCYTHE_HIT, SpecialBlow::Scythe),
        ] {
            let mut world = formation_world();
            let handle = world.figures().next().map(|(h, _)| h).unwrap();
            let f = world.figure_mut(handle).unwrap();
            f.job.id = crate::JobId::HIT_TARGET;
            f.job.flags = job_flags::CHECK_BATTLE | flag;
            (f.countdown, f.anim_length) = (5, 13);
            let nothing = FigureStream {
                max_used: handle,
                records: BTreeMap::new(),
            };
            let carry = apply_figures(&mut formation_world(), nothing).unwrap();
            let payload = collect_figures(&world, &carry).to_bytes().unwrap();
            let mut loaded = formation_world();
            apply_figures(&mut loaded, FigureStream::parse(&payload).unwrap()).unwrap();
            let f = loaded.figure(handle).unwrap();
            assert_eq!(f.job.flags, job_flags::CHECK_BATTLE | flag);
            assert_eq!(SpecialBlow::of(f.job.flags), Some(blow));
            assert_eq!((f.countdown, f.anim_length), (5, 13));
        }
    }

    /// The spells a unit figure was created with ride in its record's action slots (+182) behind
    /// the weapon actions, and a load takes them from there: not from the level and race the
    /// figure has by then. A hero's slots are no book (its character's memory is).
    #[test]
    fn a_unit_figures_spells_survive_a_save_as_they_were_created() {
        let mut world = formation_world();
        for id in [540u16, 541] {
            world.handlers.spells.insert_row(crate::spells::SpellRow {
                id,
                line: 77,
                ..Default::default()
            });
        }
        let f = world.figure_mut(1).unwrap();
        f.unit_id = 9;
        f.shoots = true;
        f.melee.max_damage = 5;
        world.set_spellbook(1, vec![540, 541]);
        let stream = collect_figures(&world, &Carry::empty());
        let image = &stream.records[&1].image;
        let kinds: Vec<u16> = (0..5)
            .map(|i| u16::from_le_bytes([image[182 + 12 * i], image[183 + 12 * i]]))
            .collect();
        assert_eq!(kinds, [10_000, 0x2712, 77, 77, 0xFFFF]);
        assert_eq!(action_list_spells(image), [540, 541]);
        let mut back = formation_world();
        let carry = apply_figures(&mut back, stream.clone()).unwrap();
        assert_eq!(back.spellbook(1), [540, 541]);
        assert!(back.figure(1).unwrap().shoots);
        // A second save leaves the list byte for byte.
        back.handlers.spells = world.handlers.spells.clone();
        let again = collect_figures(&back, &carry);
        assert_eq!(again.records[&1].image, stream.records[&1].image);
        // The same record as a hero's (kind 9) gives no book.
        let mut hero = stream;
        hero.records.get_mut(&1).unwrap().image[523] = crate::figure::KIND_HERO;
        let mut back = formation_world();
        apply_figures(&mut back, hero).unwrap();
        assert!(back.spellbook(1).is_empty());
    }

    /// SPELL-01-50 / SPELL-01-07: an own save writes the unit figure's bar with its recast stamps
    /// into the record's action slots (after its weapon actions) and the raise mark into byte 505
    /// bit 2; a load reads both back into the figure and the spell table's raised set.
    #[test]
    fn an_own_save_writes_the_unit_bar_and_raise_mark_into_the_record() {
        let mut world = formation_world();
        let figure = *world.figures().next().as_ref().map(|(h, _)| h).unwrap();
        world.handlers.spells.insert_row(crate::spells::SpellRow {
            id: 7,
            line: 9,
            ..crate::spells::SpellRow::default()
        });
        world.handlers.spells.insert_row(crate::spells::SpellRow {
            id: 8,
            line: 25,
            ..crate::spells::SpellRow::default()
        });
        {
            let f = world.figure_mut(figure).unwrap();
            f.unit_id = 833;
            f.job.task = crate::figure::KIND_UNIT;
            f.actions = [crate::spells::actions::FigureAction::empty(); 15];
            f.actions[0] = crate::spells::actions::FigureAction {
                kind: 10000,
                id: 1,
                self_until: 0,
                other_until: 0,
            };
        }
        world.set_spellbook(figure, vec![7, 8]);
        let mut stamps = crate::spells::RecastStamps::default();
        stamps.spells.insert(7, 900);
        stamps.global = 950;
        world.handlers.recasts.insert(figure, stamps);
        world.figure_mut(figure).unwrap().raised = true;
        let carry = Carry::empty();
        let stream = collect_figures(&world, &carry);
        let image = stream.records[&figure].image.clone();
        let slots = crate::spells::actions::actions_of(&image);
        assert_eq!(slots[0].kind, 10000, "the weapon action stays first");
        assert_eq!(
            slots[1],
            crate::spells::actions::FigureAction {
                kind: 9,
                id: 7,
                self_until: 900,
                other_until: 950
            }
        );
        assert_eq!(
            slots[2],
            crate::spells::actions::FigureAction {
                kind: 25,
                id: 8,
                self_until: 0,
                other_until: 950
            }
        );
        assert_eq!(image[505] & 2, 2, "the raise mark is written");
        // Load: the record's slots become the figure's own, the mark reaches the table.
        let mut back = formation_world();
        let _carry = apply_figures(&mut back, stream).unwrap();
        let f = back.figure(figure).unwrap();
        assert_eq!(f.actions[1].id, 7);
        assert_eq!(f.actions[1].self_until, 900);
        assert!(f.raised);
        assert!(back.handlers.spell_table.raised.contains(&figure));
    }

    #[test]
    fn a_truncated_stream_is_an_error() {
        let stream = FigureStream {
            max_used: 1,
            records: BTreeMap::from([(1, SavedFigure::blank())]),
        };
        let bytes = stream.to_bytes().unwrap();
        assert!(FigureStream::parse(&bytes[..bytes.len() - 1]).is_err());
        let mut long = bytes;
        long.push(0);
        assert!(FigureStream::parse(&long).is_err());
    }

    /// Chunk `0x27` (0x006E0120's queue, loader 0x006EF990): six-byte records in queue
    /// order, a trailing partial record ignored.
    #[test]
    fn the_delayed_queue_chunk_round_trips() {
        let records = vec![
            DelayedEvent {
                ticks: 6,
                figure: 42,
                kind: 0,
                cell: 0,
            },
            DelayedEvent {
                ticks: 1,
                figure: 7,
                kind: 3,
                cell: 9,
            },
        ];
        let mut world = World::new(MapGrid::flat(4), crate::JobTable::from_millis(&[]));
        world.set_delayed_events(records.clone());
        let bytes = write_delayed(&world);
        assert_eq!(bytes, vec![6, 0, 42, 0, 0, 0, 1, 0, 7, 0, 3, 9]);
        assert_eq!(read_delayed(&bytes), records);
        let mut cut = bytes;
        cut.push(0xAB);
        assert_eq!(read_delayed(&cut), records);
    }

    #[test]
    fn the_clock_keeps_its_unmodelled_tail() {
        let original = [1, 0, 2, 0, 3, 0, 9, 0, 0, 0, 7, 8, 0, 0, 0];
        let (rng, step) = read_clock(&original).unwrap();
        assert_eq!(rng.words(), (1, 2, 3));
        assert_eq!(step, 9);
        assert_eq!(write_clock(&original, &rng, step).unwrap(), original);
        let moved = write_clock(&original, &GameRng::from_words(4, 5, 6), 10).unwrap();
        assert_eq!(&moved[..10], &[4, 0, 5, 0, 6, 0, 10, 0, 0, 0]);
        assert_eq!(&moved[10..], &original[10..]);
    }

    /// CORE-01-14: the option word is the `u32` at bytes 11..15, after the flag byte.
    #[test]
    fn the_clocks_option_word_follows_the_flag_byte() {
        let mut payload = [0u8; 15];
        payload[10] = 0xEE; // the flag byte is not the option word
        assert_eq!(read_clock_option(&payload), 0);
        write_clock_option(&mut payload, true);
        assert_eq!(&payload[10..], &[0xEE, 1, 0, 0, 0]);
        assert_eq!(read_clock_option(&payload), 1);
        write_clock_option(&mut payload, false);
        assert_eq!(&payload[10..], &[0xEE, 0, 0, 0, 0]);
        // A word the engine's other writers left keeps its bytes while it means the same.
        payload[11] = 7;
        write_clock_option(&mut payload, true);
        assert_eq!(payload[11], 7);
        assert_eq!(
            read_clock_option(&payload[..14]),
            0,
            "too short a chunk holds none"
        );
    }

    #[test]
    fn cells_round_trip_through_the_array() {
        let mut grid = MapGrid::flat(4);
        grid.set_dynamic(Cell::new(1, 2), 0x1234, 77, 0xA5);
        let bytes = write_cells(&grid);
        assert_eq!(bytes.len(), 4 * 4 * CELL_RECORD_BYTES);
        let mut other = MapGrid::flat(4);
        read_cells(&mut other, &bytes).unwrap();
        assert_eq!(other, grid);
        assert!(read_cells(&mut other, &bytes[1..]).is_err());
    }

    /// A world of three figures with one formation of every field the chunk carries, including
    /// the ten-step history, the unread `+0x2A` word and a quad route under the ROUTE flag.
    fn formation_world() -> World {
        use crate::formation::{flag, HISTORY};
        let jobs = crate::job::JobTable::from_millis(&[]);
        let mut world = World::new(MapGrid::flat(64), jobs);
        for figure in 1..=3u16 {
            world.insert(
                figure,
                Figure {
                    owner: 1,
                    cell: Cell::new(30 + figure, 30),
                    ..Figure::default()
                },
            );
        }
        let id = world
            .formations
            .create(crate::formation::kind::CIRCLE)
            .unwrap();
        let f = world.formations.get_mut(id).unwrap();
        f.leader = (31, 30);
        f.target = (45, 30);
        f.countdown = 7;
        f.fraction = 0x1234;
        f.path = PathCode(0xAAAA_0000);
        f.last_step = 0;
        f.heading = 1;
        f.flags = flag::ACTIVE | flag::ROUTE;
        f.kind = crate::formation::kind::TWO_ROWS;
        f.mode = 1;
        f.field_2a = 0x5A5A;
        f.history = VecDeque::from([6, 6, 7, 7, 0, 0, 1, 1, 1, 0]);
        assert_eq!(f.history.len(), HISTORY);
        f.route = vec![0x53F2, 0xADB5, 0x1F22, 0x5405];
        f.members.insert(
            1,
            Member {
                offset: (0x10000, -0x1_0000),
                slot: (0x2_0000, 0),
                refresh: true,
            },
        );
        f.members.insert(
            2,
            Member {
                offset: (-0x8000, 0x8000),
                slot: (-0x1_0000, 0x1_0000),
                refresh: false,
            },
        );
        f.members.insert(3, Member::default());
        world
    }

    #[test]
    fn the_formation_chunk_round_trips_the_history_and_the_route_flag() {
        use crate::formation::{flag, HISTORY};
        let world = formation_world();
        let table = FormationTable::of(&world);
        let bytes = table.encode(FORMATION_CHUNK_VERSION).unwrap();
        let back = FormationTable::decode(&bytes, FORMATION_CHUNK_VERSION).unwrap();
        assert_eq!(back, table);
        let f = back.formations.first().unwrap();
        assert_eq!(f.history.len(), HISTORY, "the ten step history");
        assert_eq!(
            f.history.iter().copied().collect::<Vec<_>>(),
            [6, 6, 7, 7, 0, 0, 1, 1, 1, 0]
        );
        assert!(f.has_flag(flag::ROUTE));
        assert_eq!(f.route, [0x53F2, 0xADB5, 0x1F22, 0x5405]);
        assert_eq!(f.field_2a, 0x5A5A, "the unread word survives");
        assert_eq!(f.members.get(&1).unwrap().offset, (0x10000, -0x1_0000));
        assert!(f.members.get(&1).unwrap().refresh);
        assert!(!f.members.get(&2).unwrap().refresh);

        // The world side: the table puts the formation and its member ids into a world whose
        // figures are loaded, and the container comes back as it was.
        let mut again = World::new(MapGrid::flat(64), crate::job::JobTable::from_millis(&[]));
        for figure in 1..=3u16 {
            again.insert(
                figure,
                Figure {
                    owner: 1,
                    cell: Cell::new(30 + figure, 30),
                    ..Figure::default()
                },
            );
        }
        back.apply(&mut again);
        assert_eq!(again.formations, world.formations);
        for figure in 1..=3u16 {
            assert_eq!(
                again.figure(figure).unwrap().formation,
                world.formations.iter().next().unwrap().id,
                "figure {figure}"
            );
        }
    }

    #[test]
    fn a_version_3_formation_chunk_reads_without_the_pace_byte() {
        let world = formation_world();
        let table = FormationTable::of(&world);
        let four = table.encode(4).unwrap();
        let three = table.encode(3).unwrap();
        assert_eq!(three.len(), four.len() - 1, "no pace byte before the id");
        let back = FormationTable::decode(&three, 3).unwrap();
        assert_eq!(back.pace, 0);
        assert_eq!(back.formations, table.formations);
        assert_eq!(back.last_id, table.last_id);
        // An empty table is four (or three) bytes, not an absent chunk: the dump omits it when
        // the world holds no formation, which is the writer's decision, not the codec's.
        let empty = FormationTable::default();
        assert_eq!(empty.encode(4).unwrap(), [0, 0, 0, 0]);
        assert_eq!(empty.encode(3).unwrap(), [0, 0, 0]);
        assert!(FormationTable::decode(&[0, 0, 0, 0], 4).unwrap().is_empty());
    }

    #[test]
    fn a_corrupt_formation_chunk_is_refused_not_guessed() {
        let table = FormationTable::of(&formation_world());
        let bytes = table.encode(4).unwrap();
        // One byte short, one byte too long, and an unknown version.
        assert!(FormationTable::decode(&bytes[..bytes.len() - 1], 4).is_err());
        let mut long = bytes.clone();
        long.push(0);
        assert!(FormationTable::decode(&long, 4).is_err());
        assert!(FormationTable::decode(&bytes, 5).is_err());
        // A route count above the bytes left is refused before it allocates.
        let mut huge = bytes;
        let at = huge.len() - 4 - 4 * 4;
        huge[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(FormationTable::decode(&huge, 4).is_err());
    }
}

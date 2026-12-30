// SPDX-License-Identifier: GPL-3.0-or-later
//! The RTS part of a save (RTS-01-14, SAVE-01-13): the building table (`0x0A` v11), the
//! players' goods and rune power (`0x15` v23) and the monument slots' owners and timers (`0x33`
//! v2).
//!
//! Loading reads all three into `World::rts` (after `World::init_rts` set up the map's objects
//! and slots). Saving writes `0x0A` from the building records and patches the goods, the power
//! and the slot owners in place in the source chunks, so an unchanged load writes the same bytes.
//! The production queues (`0x21` v2), the slots' production times, the production-worker
//! counters and the army levels (`0x15`) are carried too (RTS-01-14). The hunters' prey map and
//! the collectors' corpse map are re-derived from the figures' job targets on load; a corpse's
//! meat left is the engine's x-data key `0x32` in chunk `0x18` ([`xkey::MEAT`], SAVE-01-T54), so
//! a cut corpse comes back with what is left.

use std::collections::{BTreeMap, BTreeSet};

use sf_game::rts::goods::{Stock, GOODS};
use sf_game::rts::{BuildingRecord, Production, ProductionItem};
use sf_game::World;
use sf_save::ChunkEdit;

use crate::SaveGameError;

const CHUNK_BUILDINGS: u16 = 0x0A;
const CHUNK_PLAYERS: u16 = 0x15;
pub(crate) const CHUNK_SLOTS: u16 = 0x33;
const CHUNK_QUEUES: u16 = 0x21;
const CHUNK_FIGURES: u16 = 0x10;
const CHUNK_XDATA: u16 = 0x18;
/// The field list (object manager `+0x4C02C`, writer 0x0071DB20): `u16` object ids, in sowing
/// order, with no header (RTS-01-23). The engine creates the chunk even when the list is empty;
/// its reader (0x0071CFF0) appends the ids it finds and leaves the vector empty when there is no
/// chunk.
pub const CHUNK_FIELDS: u16 = 0x29;
/// Where a figure record keeps its current job's id.
const JOB_ID: usize = 521;
/// Where a job record keeps its x-data key (the current job at figure record +521, key at +26).
const JOB_XDATA_KEY: usize = JOB_ID + 26;
/// The jobs whose x-data group (0x00BCA1D0, group 0x21) holds the slot index: the walk to a
/// monument under attack (8) and the blow (40).
const SLOT_JOBS: [u16; 2] = [8, 40];

/// The x-data keys of a worker (0x006EF320, 0x006EF1B0, 0x006F1EF0): 3/4 the work area,
/// `0x1A` the object, 5 the phase, `0x0E` the work done, `0x0F` the forester's/farmer's place in
/// the offset table, `0x0B` the forester's plant count, `0x10` the building it delivers to.
mod xkey {
    pub const AREA_X: u8 = 3;
    pub const AREA_Y: u8 = 4;
    pub const PHASE: u8 = 5;
    pub const PLANTS: u8 = 0x0B;
    pub const WORK: u8 = 0x0E;
    pub const RING: u8 = 0x0F;
    pub const DELIVER: u8 = 0x10;
    pub const OBJECT: u8 = 0x1A;
    /// The slot index a claiming figure holds on a special (0x0070094A in the claim 0x006DEB30
    /// and its sibling 0x006DEA40). A key of the x-data group of the jobs 8 and 40, dropped with
    /// it (SAVE-01-71); the engine has no reader of it.
    pub const SLOT: u8 = 0x2E;
    /// A building's loads delivered and not worked yet (0x006DA230 / 0x006D89D0).
    pub const LOADS: u8 = 0x28;
    /// A building's work flag, set while an army unit's production needs it (0x007028E5).
    pub const HAS_WORK: u8 = 0x0E;
    /// The cattle breeder's feeds since the last meat (0x006E7AC0).
    pub const FED: u8 = 5;
    /// A building's construction life fraction (16.16, 0x006E4020, RTS-01-11). The same key on a
    /// figure's packet is the forester's plant count ([`PLANTS`]); the packets are read apart.
    pub const LIFE_FRACTION: u8 = 0x0B;
    /// The meat a corpse has left (RTS-01-19): the death grant 0x006FF7E3 writes the unit's
    /// `MeatAmount`, every cut takes 10 off (0x006EB800, 0x006E8140) and the collector's search
    /// 0x006E8290 reads it (`9 <`). A corpse whose meat is 0 is used up, not a full one.
    pub const MEAT: u8 = 0x32;
}

/// The x-data packet key of every figure of the save (its current job's `+26`).
fn figure_packets(dump: &sf_save::Dump) -> BTreeMap<u16, u16> {
    let Some(c) = dump.chunk(CHUNK_FIGURES, 0) else {
        return BTreeMap::new();
    };
    let Ok(stream) = sf_game::savegame::FigureStream::parse(&c.payload) else {
        return BTreeMap::new();
    };
    stream_packets(&stream)
}

/// [`figure_packets`] of a figure stream about to be written.
pub(crate) fn stream_packets(stream: &sf_game::savegame::FigureStream) -> BTreeMap<u16, u16> {
    stream
        .records
        .iter()
        .map(|(i, f)| (*i, word16(&f.image, JOB_XDATA_KEY)))
        .filter(|(_, k)| *k != 0)
        .collect()
}

/// Give every figure the world holds worker data for a packet key of its own, as the engine's
/// worker creation does (0x006EF320 allocates the gatherer's x-data entry; the key lives in the
/// current job's record at `+26`). A figure the source save already gave a key keeps it; a figure
/// the world made after the load - which has no record in the source - takes the next id of the
/// pool; a source figure whose current job record has no key but whose world data is not empty - an
/// idle worker that started a sow, a gatherer whose key sat in a job record the world replaced -
/// takes one too, so its chain progress is not lost. A source figure with no data keeps its record
/// (and no packet), so an unchanged resave stays byte-identical. Returns the `(figure, key)` whose
/// packets the writer must add to chunk `0x18`: without this a worker the world produced had no
/// packet at all, so its chain progress (work, phase, the area, the object, the building it
/// delivers to) was lost on the first save (F4-14).
pub(crate) fn assign_worker_keys(
    stream: &mut sf_game::savegame::FigureStream,
    source_xdata: Option<&[u8]>,
    known: Option<&BTreeSet<u16>>,
    first_free: u16,
    world: &World,
) -> Vec<(u16, u16)> {
    let in_source: BTreeSet<u16> = source_xdata
        .map(packet_offsets)
        .unwrap_or_default()
        .into_keys()
        .collect();
    let mut taken: BTreeSet<u16> = in_source.clone();
    let mut next = taken
        .iter()
        .max()
        .copied()
        .unwrap_or(0)
        .max(first_free.saturating_sub(1))
        .saturating_add(1);
    let mut claimed: BTreeSet<u16> = BTreeSet::new();
    let mut added = Vec::new();
    for (figure, saved) in stream.records.iter_mut() {
        let Some(data) = world.rts.workers.get(figure) else {
            continue;
        };
        let key = word16(&saved.image, JOB_XDATA_KEY);
        if key != 0 && in_source.contains(&key) && !claimed.contains(&key) {
            claimed.insert(key);
            continue;
        }
        // A source figure with no key whose worker data is what the load derives from its job
        // (`adopt_loaded_workers`) needs no packet: the original leaves key 0 for a worker job
        // target that is not progress (a woodcutter's search 23 or walk home 27, a stonecutter's
        // 32/36, a shrine's 55), so an unchanged resave keeps its record and x-data bytes.
        if key == 0 && crate::extras::derived_by_load(world, *figure, data) {
            continue;
        }
        // The world's worker data for the figure: an area, a chosen object, chain progress, the
        // place in the sow table, the building it delivers to (any field is data worth a packet).
        let worth = data.area.x != 0
            || data.area.y != 0
            || data.target != 0
            || data.work != 0
            || data.phase != 0
            || data.ring != 0
            || data.plants != 0
            || data.deliver_to != 0;
        if known.is_some_and(|k| k.contains(figure)) && !worth {
            // A record the source save already had, with no worker data in the world: an unchanged
            // resave keeps its record (and no packet) byte for byte.
            continue;
        }
        let key = next.max(1);
        if let Some(dst) = saved.image.get_mut(JOB_XDATA_KEY..JOB_XDATA_KEY + 2) {
            dst.copy_from_slice(&key.to_le_bytes());
        }
        taken.insert(key);
        claimed.insert(key);
        added.push((*figure, key));
        next = key.saturating_add(1);
    }
    added
}

/// One x-data packet of a gatherer (`WorkerData`): the keys the engine's gatherer writes
/// (0x006EF1B0 the area, 0x006F1EF0 the object, 0x006EF320 the chain) - the work area, the
/// object, the phase, the work done, then the forester's place and plant count and the building
/// a carrier delivers to, as far as the six key slots of a packet take them. A value of zero is
/// left out (the packet's free slots stay 0), so a worker that has not started a stroke keeps the
/// packet its creation gave it.
fn worker_packet(d: &sf_game::rts::workers::WorkerData) -> [u8; 32] {
    let mut e = [0u8; 32];
    let pairs = [
        (xkey::AREA_X, d.area.x),
        (xkey::AREA_Y, d.area.y),
        (xkey::OBJECT, d.target),
        (xkey::PHASE, u16::from(d.phase)),
        (xkey::WORK, d.work),
        (xkey::DELIVER, d.deliver_to),
        (xkey::RING, d.ring),
        (xkey::PLANTS, u16::from(d.plants)),
    ];
    let mut slot = 0usize;
    for (key, value) in pairs {
        if value == 0 || slot >= 6 {
            continue;
        }
        if let Some(k) = e.get_mut(4 + slot) {
            *k = key;
        }
        if let Some(v) = e.get_mut(10 + 2 * slot..12 + 2 * slot) {
            v.copy_from_slice(&value.to_le_bytes());
        }
        slot += 1;
    }
    e
}

/// The packets [`assign_worker_keys`] added, ready to append to the resource-data chunk: key to
/// the 32-byte entry built from the world's worker data.
pub(crate) fn worker_packets(added: &[(u16, u16)], world: &World) -> BTreeMap<u16, [u8; 32]> {
    added
        .iter()
        .filter_map(|(figure, key)| {
            world
                .rts
                .workers
                .get(figure)
                .map(|d| (*key, worker_packet(d)))
        })
        .collect()
}

/// Give every corpse the world holds meat for (`World::rts::meat`) an x-data packet key of its
/// own when the record it is about to be written from has none, as the engine's corpse keeps it
/// (the meat left is the packet's key `0x32`, RTS-01-19). A corpse the source save already gave a
/// key keeps it; the keys of the source's packets and of the records in `stream` - the workers
/// [`assign_worker_keys`] just keyed included - are not given out twice. Returns the
/// `(figure, key)` whose packets the writer must add to chunk `0x18` ([`corpse_packets`]). A
/// corpse whose meat was never touched has no entry in the world, so no key and no packet: an
/// unchanged resave keeps its bytes.
pub(crate) fn assign_corpse_keys(
    stream: &mut sf_game::savegame::FigureStream,
    source_xdata: Option<&[u8]>,
    first_free: u16,
    world: &World,
) -> Vec<(u16, u16)> {
    if world.rts.meat.is_empty() {
        return Vec::new();
    }
    let mut taken: BTreeSet<u16> = source_xdata
        .map(packet_offsets)
        .unwrap_or_default()
        .into_keys()
        .collect();
    for saved in stream.records.values() {
        let key = word16(&saved.image, JOB_XDATA_KEY);
        if key != 0 {
            taken.insert(key);
        }
    }
    let mut next = taken
        .iter()
        .max()
        .copied()
        .unwrap_or(0)
        .max(first_free.saturating_sub(1))
        .saturating_add(1);
    let mut added = Vec::new();
    for (figure, saved) in stream.records.iter_mut() {
        if !world.rts.meat.contains_key(figure) {
            continue;
        }
        // A record that already names a packet keeps it (its source's, or the worker's above).
        if word16(&saved.image, JOB_XDATA_KEY) != 0 {
            continue;
        }
        let key = next.max(1);
        if let Some(dst) = saved.image.get_mut(JOB_XDATA_KEY..JOB_XDATA_KEY + 2) {
            dst.copy_from_slice(&key.to_le_bytes());
        }
        taken.insert(key);
        added.push((*figure, key));
        next = key.saturating_add(1);
    }
    added
}

/// The figures that hold a slot of a special, by the index of the cell in the object's own cell
/// list - the index the claim writes into the figure's x-data key `0x2E` (0x006DEB30 /
/// 0x006DEA40). The cell's word comes from [`World::slot_occupant`]; the index is the cell's
/// place in the payload's list, which is the list the engine numbered at the claim.
pub fn slot_holders(payload: &[u8], world: &World) -> BTreeMap<u16, u16> {
    let mut out = BTreeMap::new();
    let Ok(slots) = slot_layout(payload) else {
        return out;
    };
    for s in &slots {
        if !world.rts.monuments.contains_key(&s.object) {
            continue;
        }
        let cells = payload.get(s.cells_at.0..s.cells_at.1).unwrap_or(&[]);
        for (index, c) in cells.as_chunks::<SLOT_CELL>().0.iter().enumerate() {
            let cell = sf_game::Cell::new(word16(c, 0), word16(c, 2));
            let figure = world.slot_occupant(s.object, cell, word16(c, 5));
            if figure != 0 {
                let index = u16::try_from(index).unwrap_or(u16::MAX);
                out.entry(figure).or_insert(index);
            }
        }
    }
    out
}

/// Give every figure that holds a slot of a special and whose record names no x-data packet one
/// of the pool's next keys, so the claim's slot index (0x0070094A, key `0x2E`) can be written
/// (SAVE-01-71). The engine's dispatcher carries the key in the job record
/// (0x00754BE0's callers); ours models no key, so a figure that claims a slot after the load
/// would otherwise have no packet to hold the index. A record that already names a packet keeps
/// it, and a figure with no slot gets no key: an unchanged resave keeps its bytes.
pub(crate) fn assign_slot_keys(
    stream: &mut sf_game::savegame::FigureStream,
    known: &BTreeSet<u16>,
    first_free: u16,
    holders: &BTreeMap<u16, u16>,
) -> Vec<(u16, u16)> {
    if holders.is_empty() {
        return Vec::new();
    }
    let mut taken: BTreeSet<u16> = known.clone();
    for saved in stream.records.values() {
        let key = word16(&saved.image, JOB_XDATA_KEY);
        if key != 0 {
            taken.insert(key);
        }
    }
    let mut next = taken
        .iter()
        .max()
        .copied()
        .unwrap_or(0)
        .max(first_free.saturating_sub(1))
        .saturating_add(1);
    let mut added = Vec::new();
    for (figure, saved) in stream.records.iter_mut() {
        // A key whose packet the save carries (the source's, or one the workers'/corpses' step
        // added) is the figure's; a dangling key (its packet left the pool, which nothing
        // clears) is replaced by one of our own.
        let key = word16(&saved.image, JOB_XDATA_KEY);
        if key != 0 && known.contains(&key) {
            continue;
        }
        if !holders.contains_key(figure) {
            continue;
        }
        let key = next.max(1);
        if let Some(dst) = saved.image.get_mut(JOB_XDATA_KEY..JOB_XDATA_KEY + 2) {
            dst.copy_from_slice(&key.to_le_bytes());
        }
        taken.insert(key);
        added.push((*figure, key));
        next = key.saturating_add(1);
    }
    added
}

/// The packets [`assign_slot_keys`] added: key to the entry carrying the slot index under key
/// `0x2E`.
pub(crate) fn slot_packets(
    added: &[(u16, u16)],
    holders: &BTreeMap<u16, u16>,
) -> BTreeMap<u16, [u8; 32]> {
    added
        .iter()
        .filter_map(|(figure, key)| {
            let index = holders.get(figure)?;
            Some((*key, slot_packet(*index)))
        })
        .collect()
}

/// A slot holder's x-data entry: the slot index under key `0x2E`.
fn slot_packet(index: u16) -> [u8; 32] {
    let mut e = [0u8; 32];
    if let Some(k) = e.get_mut(4) {
        *k = xkey::SLOT;
    }
    if let Some(v) = e.get_mut(10..12) {
        v.copy_from_slice(&index.to_le_bytes());
    }
    e
}

/// The packets [`assign_corpse_keys`] added: key to the 32-byte entry carrying the corpse's meat
/// left under key `0x32` (the engine's x-data for it, RTS-01-19). Zero is written, not left out:
/// a used-up corpse (meat 0) must stay used up and not read as its unit's full amount.
pub(crate) fn corpse_packets(added: &[(u16, u16)], world: &World) -> BTreeMap<u16, [u8; 32]> {
    added
        .iter()
        .filter_map(|(figure, key)| {
            world
                .rts
                .meat
                .get(figure)
                .map(|meat| (*key, meat_packet(*meat)))
        })
        .collect()
}

/// A corpse's x-data entry: the meat left under key `0x32` in the first of the packet's six key
/// slots.
fn meat_packet(meat: u16) -> [u8; 32] {
    let mut e = [0u8; 32];
    if let Some(k) = e.get_mut(4) {
        *k = xkey::MEAT;
    }
    if let Some(v) = e.get_mut(10..12) {
        v.copy_from_slice(&meat.to_le_bytes());
    }
    e
}

/// The x-data packets of `0x18` v3 (`u16 max_used`, then `{u16 id, 32 bytes}`): the offset of
/// each packet's 32 bytes. A packet holds six key bytes at +4 and their `u16` values at +10.
fn packet_offsets(payload: &[u8]) -> BTreeMap<u16, usize> {
    let mut out = BTreeMap::new();
    let mut at = 2usize;
    while at + 34 <= payload.len() {
        out.insert(word16(payload, at), at + 2);
        at += 34;
    }
    out
}

/// The `(key, value)` pairs of a packet.
fn packet_values(payload: &[u8], at: usize) -> Vec<(u8, u16, usize)> {
    (0..6)
        .filter_map(|k| {
            let key = *payload.get(at + 4 + k)?;
            (key != 0).then(|| (key, word16(payload, at + 10 + 2 * k), at + 10 + 2 * k))
        })
        .collect()
}

struct Rd<'a> {
    b: &'a [u8],
    at: usize,
}

impl Rd<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let end = self.at.checked_add(n)?;
        let out = self.b.get(self.at..end)?;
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
    /// A save-stream wide string: `u32` length, then that many UTF-16 units.
    fn wstr(&mut self) -> Option<()> {
        let n = usize::try_from(self.u32()?).ok()?;
        if n > 4096 {
            return None;
        }
        self.take(n.checked_mul(2)?)?;
        Some(())
    }
}

fn bad(what: &str) -> SaveGameError {
    SaveGameError::Chunk(format!("RTS chunk: {what}"))
}

/// Read every building record of chunk `0x0A` v11 (field order of the writer 0x006C7F10).
pub fn read_buildings(
    payload: &[u8],
) -> Result<(u16, BTreeMap<u16, BuildingRecord>), SaveGameError> {
    let mut r = Rd { b: payload, at: 0 };
    let max_used = r.u16().ok_or_else(|| bad("0x0A header"))?;
    let count = r.u16().ok_or_else(|| bad("0x0A header"))?;
    let mut out = BTreeMap::new();
    for _ in 0..count {
        let rec = (|| {
            let index = r.u16()?;
            let x = r.u16()?;
            let y = r.u16()?;
            let owner = r.u16()?;
            let kind = r.u8()?;
            let race = r.u8()?;
            let flags = r.u8()?;
            let build_up = r.u16()?;
            let build_max = r.u16()?;
            let health = r.u16()?;
            let life_current_max = r.u16()?;
            let life_max = r.u16()?;
            let mut carried = r.take(4)?.to_vec();
            let angle = r.u16()?;
            let n = r.u16()?;
            carried.extend_from_slice(&n.to_le_bytes());
            carried.extend_from_slice(r.take(usize::from(n) * 7)?);
            carried.extend_from_slice(r.take(8)?);
            let workers = r.u8()?;
            let max_workers = r.u8()?;
            let level = r.u8()?;
            carried.extend_from_slice(r.take(4)?);
            // The map's own records carry no bytes (the world builds them with an empty `carried`);
            // a chunk whose 18 bytes are all zero is that same record, so it stays empty and a
            // reloaded world equals the one that never left (SAVE-01-T16).
            if carried.iter().all(|b| *b == 0) {
                carried.clear();
            }
            Some((
                index,
                BuildingRecord {
                    cell: sf_game::Cell::new(x, y),
                    owner,
                    kind,
                    race,
                    flags,
                    build_up,
                    build_max,
                    health,
                    life_current_max,
                    life_max,
                    angle,
                    workers,
                    max_workers,
                    level,
                    life_carry: 0,
                    carried,
                },
            ))
        })()
        .ok_or_else(|| bad("0x0A record cut short"))?;
        out.insert(rec.0, rec.1);
    }
    if r.at != payload.len() {
        return Err(bad("bytes after the 0x0A records"));
    }
    Ok((max_used, out))
}

/// Write chunk `0x0A` v11 from the records (`max_used` is the highest index ever used). A
/// record's entry claims are in its own vector's occupant words: `World::set_entry_claim` writes
/// them when the claim is taken (0x006C84C0) and `RtsState::clear_entry_claim` clears them
/// (0x006DA9C0), so the record's bytes are what a save writes (SAVE-01-T56).
pub fn write_buildings(max_used: u16, records: &BTreeMap<u16, BuildingRecord>) -> Vec<u8> {
    let mut w = Vec::new();
    let top = records.keys().copied().max().unwrap_or(0).max(max_used);
    let live: Vec<(&u16, &BuildingRecord)> = records
        .iter()
        .filter(|(_, r)| r.owner != sf_game::buildings::NO_OWNER)
        .collect();
    w.extend_from_slice(&top.to_le_bytes());
    w.extend_from_slice(&(live.len() as u16).to_le_bytes());
    for (index, r) in live {
        let mut put = |v: u16| w.extend_from_slice(&v.to_le_bytes());
        put(*index);
        put(r.cell.x);
        put(r.cell.y);
        put(r.owner);
        w.extend_from_slice(&[r.kind, r.race, r.flags]);
        for v in [
            r.build_up,
            r.build_max,
            r.health,
            r.life_current_max,
            r.life_max,
        ] {
            w.extend_from_slice(&v.to_le_bytes());
        }
        // The carried bytes: dll node and x-data key (4), the work-place list, @37..@44 (8),
        // then the entry point (4). A record built during play has none of them.
        let c = &r.carried;
        let c = c.as_slice();
        let head = c.get(0..4).unwrap_or(&[0; 4]);
        w.extend_from_slice(head);
        w.extend_from_slice(&r.angle.to_le_bytes());
        let n = word16(c, 4);
        let list_end = 6 + usize::from(n) * 7;
        match c.get(4..list_end) {
            Some(list) => w.extend_from_slice(list),
            None => w.extend_from_slice(&[0, 0]),
        }
        let base = if c.len() >= list_end + 12 {
            list_end
        } else {
            usize::MAX
        };
        w.extend_from_slice(c.get(base..base.saturating_add(8)).unwrap_or(&[0; 8]));
        w.extend_from_slice(&[r.workers, r.max_workers, r.level]);
        w.extend_from_slice(
            c.get(base.saturating_add(8)..base.saturating_add(12))
                .unwrap_or(&[0; 4]),
        );
    }
    w
}

/// Where a player record's fields lie in chunk `0x15` v23 (writer 0x006A4720).
#[derive(Clone, Copy, Debug)]
struct PlayerAt {
    slot: u16,
    goods: usize,
    /// The two healing-food fractions (`+0xAB`, one per race side; FIG-STAT-09): the bytes right
    /// after the goods block, `u32` each.
    food: usize,
    power: usize,
    /// The 21 production-worker counters (`+0x139`: 7 race rows of 3 categories).
    producers: usize,
    /// The two army levels (`+0x14F + side`).
    army: usize,
    /// The monument list (`+0x151`, object ids, 0x006A1700): the span of its `u16` count and
    /// words.
    monuments: (usize, usize),
    /// The resource-bank flags byte (`+0x131`): bit 0 the light races' bank, bit 1 the dark ones'.
    bank: usize,
    /// The five hero figure words (`+0xC5`, HERO-01-10).
    heroes: usize,
    /// The five hero names (`+0xCF`, wide strings): their byte span.
    names: (usize, usize),
    /// The upgrade list (`+0x165`, `{u16 id, u8 flag}` entries, RTS-01-37): the span of its
    /// `u16` count and entries (writer 0x006A4720, the list's byte length `/ 3`).
    upgrades: (usize, usize),
    /// The midnight list (`+0x171`, the vector of 8-byte respawn records, WORLD-01-5): the span
    /// of its `u16` count and entries (writer 0x006A4720, reader 0x006A2F40).
    midnight: (usize, usize),
}

/// The engine race rows of the production counters (`+0x139`, rows 0..=6). A faction's races
/// live above them in the extras image (version 21, docs/spec/FACTION-01.md).
pub(crate) const COUNTER_RACES: usize = 7;
/// The categories per race.
const COUNTER_CATEGORIES: usize = 3;

/// The size of the fresh template's player table (`fresh`'s `chunk_players`): the `{max, count,
/// slot}` words and one 296-byte slot. A map with no RTS players is saved with it unchanged
/// (`patch_players` finds nothing to patch), and the reader's layout does not fit it.
const TEMPLATE_PLAYERS_LEN: usize = 6 + 296;

/// Whether `payload` is exactly that short template record: its size, one player (`max` and
/// `count` 1) and slot 1, and not readable by [`player_layout`]. Only this shape is "no RTS
/// players"; a real record cut short, or any other malformed one, stays an error.
fn is_template_player_record(payload: &[u8]) -> bool {
    payload.len() == TEMPLATE_PLAYERS_LEN
        && word16(payload, 0) == 1
        && word16(payload, 2) == 1
        && word16(payload, 4) == 1
        && (player_layout(payload).is_err() || has_legacy_field_offsets(payload))
}

/// Where the slot starts in a one-player record (after `max`, `count` and the slot index).
const SLOT_FROM: usize = 6;
/// The fixed slot offsets the old fresh builder wrote its fields at (before the name was known
/// to be a saved string): the avatar handle, the name, the byte that follows the hero names and
/// the start object.
const LEGACY_AVATAR: usize = SLOT_FROM + 173;
const LEGACY_NAME: usize = SLOT_FROM + 175;
const LEGACY_BYTE: usize = SLOT_FROM + 219;
const LEGACY_START_OBJECT: usize = SLOT_FROM + 271;
/// The name length at which the fixed offsets and the writer's field order agree.
const LEGACY_NAME_UNITS: u32 = 5;

/// A record of the old fixed shape whose name was not five letters long: the variable layout
/// still parses some of these (a shorter name leaves bytes over), but reads its fields from the
/// wrong places. The byte `4` the old builder put at the fixed offset marks it.
fn has_legacy_field_offsets(payload: &[u8]) -> bool {
    u32_at(payload, LEGACY_NAME) != LEGACY_NAME_UNITS && payload.get(LEGACY_BYTE) == Some(&4)
}

/// A player record in the shape the old fresh builder wrote (fixed offsets; the slot's name
/// then ran into the fields after it unless it was five letters long), rebuilt in the writer's
/// field order from the three values that were at the right places: the avatar handle, the name
/// and the start object. `None` for any other payload.
fn upgraded_legacy_players(payload: &[u8]) -> Option<Vec<u8>> {
    if !is_template_player_record(payload) {
        return None;
    }
    let units = usize::try_from(u32_at(payload, LEGACY_NAME)).ok()?;
    // The old builder wrote at most 19 letters; a longer count is not its record.
    if units > 19 {
        return None;
    }
    let name: Vec<u16> = (0..units)
        .map(|k| word16(payload, LEGACY_NAME + 4 + 2 * k))
        .collect();
    Some(new_player_chunk(
        word16(payload, LEGACY_AVATAR),
        &String::from_utf16_lossy(&name),
        word16(payload, LEGACY_START_OBJECT),
    ))
}

/// The players' chunk `0x15` v23 of a map with one player, slot 1, as a new game starts it: the
/// avatar handle, the player's name (at most 19 letters) and the id of the start object, in the
/// field order of the writer 0x006A4720 (`player_layout`): the fields after the name move with
/// its length. The goods, counters, upgrades and power are the start values (the power pair is
/// 10000 / 10000). Matches the retail start save byte for byte.
pub fn new_player_chunk(avatar: u16, name: &str, start_object: u16) -> Vec<u8> {
    let mut w: Vec<u8> = vec![1, 0, 1, 0];
    w.extend_from_slice(&new_player_record(1, 100, avatar, name, start_object));
    w
}

/// One player's slot record in the writer's order (`player_layout`), without the chunk header:
/// `u16 slot`, the global player id, the in-use byte, the goods, the avatar handle and name, the
/// hero words and names, the bank byte, the counters, the start-object list, the upgrade list and
/// the rune power. `new_player_chunk` is this record for slot 1 and the retail template.
///
/// The global player id of slot 1 is 100 in the retail sample (the hero-block store looks the
/// human player up by that constant, SAVE-01-T4). The other slots' ids are written as
/// `100 * slot` - **ours** (no retail sample of a second player was available; the reader keys a
/// record by its slot word, never by the id, and the engine's own lobby assigns the id, SAVE-01-T16).
pub fn new_player_record(
    slot: u16,
    global_id: u32,
    avatar: u16,
    name: &str,
    start_object: u16,
) -> Vec<u8> {
    let mut w: Vec<u8> = Vec::with_capacity(TEMPLATE_PLAYERS_LEN);
    w.extend_from_slice(&slot.to_le_bytes());
    w.extend_from_slice(&global_id.to_le_bytes());
    w.push(1);
    w.extend(std::iter::repeat_n(0u8, GOODS * 8 + 8));
    w.extend_from_slice(&avatar.to_le_bytes());
    let letters: String = name.chars().take(19).collect();
    w.extend_from_slice(&encode_wstr(&letters));
    // The five hero words, the five (empty) hero names.
    w.extend(std::iter::repeat_n(0u8, 10));
    for _ in 0..5 {
        w.extend_from_slice(&0u32.to_le_bytes());
    }
    // The block after the names: its first byte is 4 in a new game.
    w.push(4);
    w.extend(std::iter::repeat_n(0u8, 7 + 14 + 4));
    w.extend(std::iter::repeat_n(
        0u8,
        COUNTER_RACES * COUNTER_CATEGORIES + 1,
    ));
    w.extend_from_slice(&[0, 0]);
    // One list entry: the start object.
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&start_object.to_le_bytes());
    // No groups, no upgrades, no pairs.
    w.extend_from_slice(&[0; 6]);
    w.extend_from_slice(&10_000u32.to_le_bytes());
    w.extend_from_slice(&10_000u32.to_le_bytes());
    w.push(3);
    w.extend(std::iter::repeat_n(0u8, 8));
    w
}

/// The players a save must write a record for: the ones the world holds any RTS state for (goods,
/// power, upgrades, production counters, army levels, bank flags) and the free game's computer
/// seats (SAVE-01-T16).
pub fn world_players(world: &World) -> std::collections::BTreeSet<u16> {
    let mut out: std::collections::BTreeSet<u16> = std::collections::BTreeSet::new();
    out.extend(world.rts.stocks.players.keys().copied());
    out.extend(world.rts.power.keys().copied());
    out.extend(world.rts.upgrades.keys().copied());
    out.extend(world.rts.production_workers.keys().map(|(p, _, _)| *p));
    out.extend(world.rts.army_level.keys().map(|(p, _)| *p));
    out.extend(world.rts.banks.keys().copied());
    out.extend(world.computer_seats().keys().copied());
    out
}

/// The players' chunk `0x15` v23 for a world: slot 1's record is the retail template (with the
/// human's avatar, name and start object), and every other player the world holds state for gets
/// a record of the same shape, so its goods, counters, upgrades and power have somewhere to be
/// written (`patch_players` patches the records that exist, SAVE-01-T16).
pub fn new_player_chunk_for(world: &World, avatar: u16, name: &str, start_object: u16) -> Vec<u8> {
    let mut slots = world_players(world);
    slots.insert(1);
    let max = slots.iter().next_back().copied().unwrap_or(1);
    let count = u16::try_from(slots.len()).unwrap_or(u16::MAX);
    let mut w: Vec<u8> = Vec::with_capacity(6 + slots.len() * (TEMPLATE_PLAYERS_LEN - 6));
    w.extend_from_slice(&max.to_le_bytes());
    w.extend_from_slice(&count.to_le_bytes());
    for slot in slots {
        let (global_id, avatar, name, start_object) = if slot == 1 {
            (
                sf_game::player_stats::global_player_id(1),
                avatar,
                name,
                start_object,
            )
        } else {
            // A computer seat: no avatar figure, no name, no start object (its state is the goods,
            // the counters and the upgrades `patch_players` fills in).
            (sf_game::player_stats::global_player_id(slot), 0, "", 0)
        };
        w.extend_from_slice(&new_player_record(
            slot,
            global_id,
            avatar,
            name,
            start_object,
        ));
    }
    w
}

/// Where each player's fields lie in chunk `0x15` v23.
fn player_layout(payload: &[u8]) -> Result<Vec<PlayerAt>, SaveGameError> {
    let mut r = Rd { b: payload, at: 0 };
    let _max = r.u16().ok_or_else(|| bad("0x15 header"))?;
    let count = r.u16().ok_or_else(|| bad("0x15 header"))?;
    let mut out = Vec::new();
    for _ in 0..count {
        let one = (|| {
            let slot = r.u16()?;
            r.take(5)?;
            let goods = r.at;
            r.take(GOODS * 8)?;
            let food = r.at;
            r.take(8)?;
            r.u16()?;
            r.wstr()?;
            let heroes = r.at;
            r.take(10)?;
            let names_from = r.at;
            for _ in 0..5 {
                r.wstr()?;
            }
            let names = (names_from, r.at);
            // `+0x131`, 7 bytes `+0x132`, 7 words `+0x11F`, 2 words `+0x12D`, the counters,
            // `+0x14E`, the army levels.
            let bank = r.at;
            r.take(1 + 7 + 14 + 4)?;
            let producers = r.at;
            r.take(COUNTER_RACES * COUNTER_CATEGORIES + 1)?;
            let army = r.at;
            r.take(2)?;
            let monuments_from = r.at;
            let n = r.u16()?;
            r.take(usize::from(n) * 2)?;
            let monuments = (monuments_from, r.at);
            let m = r.u16()?;
            for _ in 0..m {
                r.u16()?;
                let k = r.u16()?;
                r.take(usize::from(k) * 2)?;
            }
            let upgrades_from = r.at;
            let n3 = r.u16()?;
            r.take(usize::from(n3) * 3)?;
            let upgrades = (upgrades_from, r.at);
            let n8 = r.u16()?;
            let midnight_from = r.at - 2;
            r.take(usize::from(n8) * 8)?;
            let midnight = (midnight_from, r.at);
            let power = r.at;
            r.take(8 + 2 + 7)?;
            Some(PlayerAt {
                slot,
                goods,
                food,
                power,
                producers,
                army,
                monuments,
                bank,
                heroes,
                names,
                upgrades,
                midnight,
            })
        })()
        .ok_or_else(|| bad("0x15 player record cut short"))?;
        out.push(one);
    }
    Ok(out)
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    let byte = |k: usize| b.get(at + k).copied().unwrap_or(0);
    u32::from_le_bytes([byte(0), byte(1), byte(2), byte(3)])
}

fn word16(b: &[u8], at: usize) -> u16 {
    let byte = |k: usize| b.get(at + k).copied().unwrap_or(0);
    u16::from_le_bytes([byte(0), byte(1)])
}

/// The goods and rune power of every player slot.
pub type PlayerGoods = (BTreeMap<u16, Stock>, BTreeMap<u16, (u32, u32)>);

/// Read the goods (both arrays) and the rune power of every player.
pub fn read_players(payload: &[u8]) -> Result<PlayerGoods, SaveGameError> {
    let mut stocks = BTreeMap::new();
    let mut power = BTreeMap::new();
    for p in player_layout(payload)? {
        let mut s = Stock::default();
        for g in 0..GOODS {
            if let Some(a) = s.amounts[0].get_mut(g) {
                *a = u32_at(payload, p.goods + g * 8);
            }
            if let Some(d) = s.amounts[1].get_mut(g) {
                *d = u32_at(payload, p.goods + g * 8 + 4);
            }
        }
        stocks.insert(p.slot, s);
        power.insert(
            p.slot,
            (u32_at(payload, p.power), u32_at(payload, p.power + 4)),
        );
    }
    Ok((stocks, power))
}

/// The production-worker counters `(slot, race, category) -> n` and the army levels
/// `(slot, side) -> level` of every player (the non-zero ones).
pub type PlayerCounters = (BTreeMap<(u16, u8, u8), u8>, BTreeMap<(u16, u8), u8>);

/// Read every player's production-worker counters and army levels.
pub fn read_counters(payload: &[u8]) -> Result<PlayerCounters, SaveGameError> {
    let mut producers = BTreeMap::new();
    let mut army = BTreeMap::new();
    for p in player_layout(payload)? {
        for race in 0..COUNTER_RACES {
            for k in 0..COUNTER_CATEGORIES {
                let n = payload
                    .get(p.producers + race * COUNTER_CATEGORIES + k)
                    .copied()
                    .unwrap_or(0);
                if n != 0 {
                    producers.insert((p.slot, race as u8, k as u8), n);
                }
            }
        }
        for side in 0..2u8 {
            let level = payload
                .get(p.army + usize::from(side))
                .copied()
                .unwrap_or(0);
            if level != 0 {
                army.insert((p.slot, side), level);
            }
        }
    }
    Ok((producers, army))
}

/// Every player's resource-bank flags (`+0x131`, the low two bits; the non-zero ones).
pub fn read_banks(payload: &[u8]) -> Result<BTreeMap<u16, u8>, SaveGameError> {
    let mut out = BTreeMap::new();
    for p in player_layout(payload)? {
        let bits = payload.get(p.bank).copied().unwrap_or(0) & 3;
        if bits != 0 {
            out.insert(p.slot, bits);
        }
    }
    Ok(out)
}

/// Every player's midnight list (WORLD-01-5, the player record's `+0x171` vector): the slots
/// that hold at least one entry, each with its `{unit, row, x, y}` records in list order.
pub type MidnightLists = BTreeMap<u16, Vec<sf_game::midnight::MidnightRecord>>;

/// The object ids of a player's monument list (`+0x151`).
fn monument_words(payload: &[u8], (from, to): (usize, usize)) -> Vec<u16> {
    payload
        .get(from + 2..to)
        .unwrap_or_default()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|w| u16::from_le_bytes(*w))
        .collect()
}

/// Read every player's monument list (`+0x151`), in the save's order: `(player, object)`. A
/// bindstone stands in the list of every player that bound to it, whoever holds it (0x006BAFB0).
pub fn read_monument_lists(payload: &[u8]) -> Result<Vec<(u16, u16)>, SaveGameError> {
    Ok(player_layout(payload)?
        .iter()
        .flat_map(|p| {
            monument_words(payload, p.monuments)
                .into_iter()
                .map(|object| (p.slot, object))
        })
        .collect())
}

/// The monument list a save writes for `player`: the source's entries in their order without the
/// ones the world gave up, then the new ones. An id that names no monument of this world stays.
fn monument_list_now(world: &World, player: u16, source: &[u16]) -> Vec<u16> {
    let listed: Vec<u16> = world
        .rts
        .monuments
        .iter()
        .filter(|(_, m)| {
            world
                .claimed_monuments
                .iter()
                .any(|c| c.player == player && c.cell == m.cell)
        })
        .map(|(object, _)| *object)
        .collect();
    let mut now: Vec<u16> = source
        .iter()
        .copied()
        .filter(|o| listed.contains(o) || !world.rts.monuments.contains_key(o))
        .collect();
    for object in listed {
        if !now.contains(&object) {
            now.push(object);
        }
    }
    now
}

/// Read every player's midnight list (reader 0x006A2F40: a `u16` count then the 8-byte records).
pub fn read_midnight_lists(payload: &[u8]) -> Result<MidnightLists, SaveGameError> {
    let mut out: MidnightLists = BTreeMap::new();
    for p in player_layout(payload)? {
        let (from, _to) = p.midnight;
        let n = usize::from(word16(payload, from));
        let mut records = Vec::with_capacity(n.min(64));
        for k in 0..n {
            let at = from + 2 + k * 8;
            let bytes = payload
                .get(at..at + 8)
                .ok_or_else(|| bad("0x15 midnight list cut short"))?;
            match sf_game::midnight::MidnightRecord::from_bytes(bytes) {
                Some(r) => records.push(r),
                None => return Err(bad("0x15 midnight record cut short")),
            }
        }
        if !records.is_empty() {
            out.insert(p.slot, records);
        }
    }
    Ok(out)
}

/// The healing-food fractions of every player (`+0xAB`, one `u32` per race side; FIG-STAT-09,
/// DOC-12): the engine's per-owner counter for the food a regenerating figure eats. Only slots
/// with a non-zero fraction are returned, so a record at its start values creates no entry.
pub fn read_food(payload: &[u8]) -> Result<BTreeMap<u16, [u32; 2]>, SaveGameError> {
    let mut out = BTreeMap::new();
    for p in player_layout(payload)? {
        let fractions = [u32_at(payload, p.food), u32_at(payload, p.food + 4)];
        if fractions != [0, 0] {
            out.insert(p.slot, fractions);
        }
    }
    Ok(out)
}

/// Every player's hero slots (`+0xC5`): `(player, slot) -> figure` for the non-zero words.
pub fn read_hero_slots(payload: &[u8]) -> Result<BTreeMap<(u16, u8), u16>, SaveGameError> {
    let mut out = BTreeMap::new();
    for p in player_layout(payload)? {
        for k in 0..5u8 {
            let f = word16(payload, p.heroes + 2 * usize::from(k));
            if f != 0 {
                out.insert((p.slot, k), f);
            }
        }
    }
    Ok(out)
}

/// A save-stream wide string (`u32` length, UTF-16 units).
fn encode_wstr(text: &str) -> Vec<u8> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut out = Vec::with_capacity(4 + units.len() * 2);
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

/// The players' chunk with the world's goods, power, production-worker counters and army levels
/// written over the source's.
pub fn patch_players(payload: &[u8], world: &World) -> Result<Vec<u8>, SaveGameError> {
    // A record of the old fixed shape cannot be patched in place: it is rebuilt first (a save
    // written by an older build keeps saving, SAVE-01-T11).
    let upgraded = upgraded_legacy_players(payload);
    let payload = upgraded.as_deref().unwrap_or(payload);
    let mut out = payload.to_vec();
    let layout = player_layout(payload)?;
    let mut put = |at: usize, v: u32| {
        if let Some(d) = out.get_mut(at..at + 4) {
            d.copy_from_slice(&v.to_le_bytes());
        }
    };
    for p in &layout {
        if let Some(s) = world.rts.stocks.players.get(&p.slot) {
            for g in 0..GOODS {
                put(p.goods + g * 8, s.amounts[0].get(g).copied().unwrap_or(0));
                put(
                    p.goods + g * 8 + 4,
                    s.amounts[1].get(g).copied().unwrap_or(0),
                );
            }
        }
        // The healing-food fractions (`+0xAB`, FIG-STAT-09): the world's counter, one per side.
        let food = world.regen_food().get(&p.slot).copied().unwrap_or([0, 0]);
        put(p.food, food[0]);
        put(p.food + 4, food[1]);
        if let Some(&(cur, max)) = world.rts.power.get(&p.slot) {
            put(p.power, cur);
            put(p.power + 4, max);
        }
    }
    for p in &layout {
        for race in 0..COUNTER_RACES {
            for k in 0..COUNTER_CATEGORIES {
                let n = world
                    .rts
                    .production_workers
                    .get(&(p.slot, race as u8, k as u8))
                    .copied()
                    .unwrap_or(0);
                if let Some(b) = out.get_mut(p.producers + race * COUNTER_CATEGORIES + k) {
                    *b = n;
                }
            }
        }
        for side in 0..2u8 {
            if let Some(b) = out.get_mut(p.army + usize::from(side)) {
                *b = world.army_level_of(p.slot, usize::from(side));
            }
        }
        // The bank flags: the low two bits are the world's, the others stay as they were.
        let bits = world.rts.banks.get(&p.slot).copied().unwrap_or(0) & 3;
        if let Some(b) = out.get_mut(p.bank) {
            *b = (*b & !3) | bits;
        }
    }
    // The hero slots (HERO-01-10): the figure words in place; a hero summoned since the load
    // also writes its name (0x006BA390 sets it from the template), which changes the length.
    let mut renames: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    for p in &layout {
        let mut names: Option<Vec<Vec<u8>>> = None;
        for k in 0..5u8 {
            let at = p.heroes + 2 * usize::from(k);
            let was = word16(payload, at);
            let now = world.summoned_hero(p.slot, k).unwrap_or(0);
            if let Some(d) = out.get_mut(at..at + 2) {
                d.copy_from_slice(&now.to_le_bytes());
            }
            if now != 0 && now != was {
                if let Some(rec) = world.heroes.records.get(&(p.slot, k)) {
                    let list = names.get_or_insert_with(|| split_wstrs(payload, p.names));
                    if let Some(n) = list.get_mut(usize::from(k)) {
                        *n = encode_wstr(&rec.name);
                    }
                }
            }
        }
        if let Some(list) = names {
            renames.push((p.names.0, p.names.1, list.concat()));
        }
    }
    // The monument lists (`+0x151`, CAMPAIGN-01-15): rewritten only where the world's differs.
    for p in &layout {
        let source = monument_words(payload, p.monuments);
        let now = monument_list_now(world, p.slot, &source);
        if source != now {
            let mut bytes = Vec::with_capacity(2 + now.len() * 2);
            let n = u16::try_from(now.len()).unwrap_or(u16::MAX);
            bytes.extend_from_slice(&n.to_le_bytes());
            for object in &now {
                bytes.extend_from_slice(&object.to_le_bytes());
            }
            renames.push((p.monuments.0, p.monuments.1, bytes));
        }
    }
    // The upgrade lists (RTS-01-37): rewritten only where the world's list differs from the
    // source's, so an unchanged save keeps its bytes.
    for p in &layout {
        let source = crate::upgradesave::read_list(payload, p.upgrades);
        let now = world.rts.upgrades.get(&p.slot).cloned().unwrap_or_default();
        if source != now {
            renames.push((
                p.upgrades.0,
                p.upgrades.1,
                crate::upgradesave::write_list(&now),
            ));
        }
    }
    // The midnight lists (WORLD-01-5): rewritten only where the world's list differs from the
    // source's (a `u16` count then the 8-byte records, writer 0x006A4720).
    for p in &layout {
        let source = read_midnight_lists(payload)
            .ok()
            .and_then(|m| m.get(&p.slot).cloned())
            .unwrap_or_default();
        let now = world.rts.midnight.get(&p.slot).cloned().unwrap_or_default();
        if source != now {
            let mut bytes = Vec::with_capacity(2 + now.len() * 8);
            let n = u16::try_from(now.len()).unwrap_or(u16::MAX);
            bytes.extend_from_slice(&n.to_le_bytes());
            for record in &now {
                bytes.extend_from_slice(&record.to_bytes());
            }
            renames.push((p.midnight.0, p.midnight.1, bytes));
        }
    }
    renames.sort_by_key(|r| r.0);
    for (from, to, bytes) in renames.into_iter().rev() {
        if to <= out.len() && from <= to {
            out.splice(from..to, bytes);
        }
    }
    Ok(out)
}

/// The five wide strings of a span, each with its length word.
fn split_wstrs(payload: &[u8], (from, to): (usize, usize)) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = from;
    while at < to && out.len() < 5 {
        let n = u32_at(payload, at) as usize;
        let end = (at + 4 + n * 2).min(to);
        out.push(payload.get(at..end).map(<[u8]>::to_vec).unwrap_or_default());
        at = end;
    }
    out.resize(5, 0u32.to_le_bytes().to_vec());
    out
}

/// One slot record of `0x33` v2 (reader 0x00755190 / writer 0x00755570).
#[derive(Clone, Debug)]
struct SlotAt {
    object: u16,
    /// The offset of the owner word; the capacity byte, the timer, the production's ticks left
    /// (slot `+8`, 0x007550B0) and its length (`+10`) follow.
    at: usize,
    owner: u16,
    timer: u16,
    progress: u16,
    duration: u16,
    /// The power pair (slot `+0xC` current, `+0xE` maximum): the reader 0x00755190 takes both
    /// words straight from the stream, and no load-time reset follows.
    power: u16,
    power_max: u16,
    /// The exit cell (the rally point; slot `+0x14`/`+0x16`, 0x007557A0). `None` for the `0, 0`
    /// the constructor and a refused claim write.
    exit: Option<sf_game::Cell>,
    /// The rune-board places the special holds (slot `+0x18`, the writer's `u16 n, n x u8` after
    /// the exit cell; RTS-01-44), and the byte range `u16 n` + bytes covers in the payload.
    places: Vec<u8>,
    places_span: (usize, usize),
    /// The figure queue (the record's `m` u16 words, SAVE-01-61) and the byte range its
    /// `u16 m` + words cover.
    queue_span: (usize, usize),
    /// The byte range of the slot cells (after their `u16` count): `k` x [`SLOT_CELL`] bytes.
    cells_at: (usize, usize),
    /// Where the next record starts (the payload's length for the last one).
    end: usize,
}

/// One slot cell: `{u16 x, u16 y, u8 side, u16 occupant}` (built by 0x006B8140, written
/// verbatim by 0x00755570).
const SLOT_CELL: usize = 7;

/// Every slot record of `0x33` v2.
fn slot_layout(payload: &[u8]) -> Result<Vec<SlotAt>, SaveGameError> {
    let mut r = Rd { b: payload, at: 0 };
    let count = r.u16().ok_or_else(|| bad("0x33 header"))?;
    let mut out = Vec::new();
    for _ in 0..count {
        let one = (|| {
            let object = r.u16()?;
            let at = r.at;
            let owner = r.u16()?;
            r.u8()?;
            let timer = r.u16()?;
            let progress = r.u16()?;
            let duration = r.u16()?;
            // The four words (slot `+0xc..+0x13`) and the exit cell (slot `+0x14`/`+0x16`, the
            // field 0x007557A0 writes: the claim's default exit and the rally point, RTS-01-42).
            let (power, power_max, ex, ey) = {
                let rest = r.take(12)?;
                (
                    word16(rest, 0),
                    word16(rest, 2),
                    word16(rest, 8),
                    word16(rest, 10),
                )
            };
            let places_from = r.at;
            let n = r.u16()?;
            let places = r.take(usize::from(n))?.to_vec();
            let places_span = (places_from, r.at);
            let queue_from = r.at;
            let m = r.u16()?;
            r.take(usize::from(m) * 2)?;
            let queue_span = (queue_from, r.at);
            let k = r.u16()?;
            let cells_from = r.at;
            r.take(usize::from(k) * SLOT_CELL)?;
            let cells_at = (cells_from, r.at);
            Some(SlotAt {
                object,
                at,
                owner,
                timer,
                progress,
                duration,
                power,
                power_max,
                exit: (ex != 0 || ey != 0).then(|| sf_game::Cell::new(ex, ey)),
                places,
                places_span,
                queue_span,
                cells_at,
                end: r.at,
            })
        })()
        .ok_or_else(|| bad("0x33 record cut short"))?;
        out.push(one);
    }
    Ok(out)
}

/// Every slot cell of `0x33` v2 as `(object, x, y, occupant word)`, in file order.
pub fn slot_words(payload: &[u8]) -> Result<Vec<(u16, u16, u16, u16)>, SaveGameError> {
    let mut out = Vec::new();
    for s in slot_layout(payload)? {
        let cells = payload.get(s.cells_at.0..s.cells_at.1).unwrap_or(&[]);
        for c in cells.as_chunks::<SLOT_CELL>().0 {
            out.push((s.object, word16(c, 0), word16(c, 2), word16(c, 5)));
        }
    }
    Ok(out)
}

/// The slot chunk with the world's monument owners, timers and production times written over
/// the source's, each special's bound rune-board places (RTS-01-44) and its figure queue
/// (SAVE-01-61; both lists may change length, so the records are spliced back to back).
pub fn patch_slots(payload: &[u8], world: &World) -> Result<Vec<u8>, SaveGameError> {
    let slots = slot_layout(payload)?;
    let fixed = patch_slot_words(payload, &slots, world);
    let mut out = Vec::with_capacity(fixed.len());
    let mut from = 0;
    for s in &slots {
        let (places_start, places_end) = s.places_span;
        let (queue_start, queue_end) = s.queue_span;
        out.extend_from_slice(fixed.get(from..places_start).unwrap_or(&[]));
        if world.rts.monuments.contains_key(&s.object) {
            let places = world
                .rts
                .bound_places
                .get(&s.object)
                .map_or(&[][..], Vec::as_slice);
            let n = u16::try_from(places.len()).unwrap_or(u16::MAX);
            out.extend_from_slice(&n.to_le_bytes());
            out.extend_from_slice(places.get(..usize::from(n)).unwrap_or(places));
            out.extend_from_slice(fixed.get(places_end..queue_start).unwrap_or(&[]));
            // The engine's figure queue: the figures a dispatcher sent to the special
            // (0x00754BE0), until their job's teardown takes them off (0x00754D20).
            // Those the source names keep its order (the engine's dispatch order); new ones follow.
            let now = world.slot_queue(s.object);
            let source = payload.get(queue_start..queue_end).unwrap_or(&[]);
            let mut queue: Vec<u16> = source
                .get(2..)
                .unwrap_or(&[])
                .as_chunks::<2>()
                .0
                .iter()
                .map(|w| u16::from_le_bytes(*w))
                .filter(|figure| now.contains(figure))
                .collect();
            let late: Vec<u16> = now.into_iter().filter(|f| !queue.contains(f)).collect();
            queue.extend(late);
            let m = u16::try_from(queue.len()).unwrap_or(u16::MAX);
            out.extend_from_slice(&m.to_le_bytes());
            for figure in queue.get(..usize::from(m)).unwrap_or(&queue) {
                out.extend_from_slice(&figure.to_le_bytes());
            }
        } else {
            // A special the world does not hold: its record is the source's.
            out.extend_from_slice(fixed.get(places_start..queue_end).unwrap_or(&[]));
        }
        out.extend_from_slice(fixed.get(queue_end..s.end).unwrap_or(&[]));
        from = s.end;
    }
    out.extend_from_slice(fixed.get(from..).unwrap_or(&[]));
    Ok(out)
}

/// Every slot record's figure queue (the `m` u16 words, SAVE-01-61), in file order.
pub fn slot_queues(payload: &[u8]) -> Result<Vec<(u16, Vec<u16>)>, SaveGameError> {
    let mut out = Vec::new();
    for s in slot_layout(payload)? {
        let words = payload.get(s.queue_span.0..s.queue_span.1).unwrap_or(&[]);
        let mut list = Vec::new();
        if let Some(count) = words.get(..2).map(|b| word16(b, 0)) {
            for n in 0..usize::from(count) {
                if let Some(word) = words.get(2 + 2 * n..4 + 2 * n) {
                    list.push(word16(word, 0));
                }
            }
        }
        out.push((s.object, list));
    }
    Ok(out)
}

/// The figures that have an x-data packet in a `0x18` chunk payload, in pool order.
pub fn xdata_packets(payload: &[u8]) -> Vec<u16> {
    packet_offsets(payload).into_keys().collect()
}

/// The `u16` value of x-data `key` in packet `packet` of a `0x18` chunk payload (the id a
/// figure record's job area names at `+521 + 26`).
pub fn xdata_word(payload: &[u8], packet: u16, key: u8) -> Option<u16> {
    let at = *packet_offsets(payload).get(&packet)?;
    (0..6).find_map(|k| {
        let held = *payload.get(at + 4 + k)?;
        (held == key).then(|| word16(payload, at + 10 + 2 * k))
    })
}

/// The fixed words of every slot record written over the source's (same length).
fn patch_slot_words(payload: &[u8], slots: &[SlotAt], world: &World) -> Vec<u8> {
    let mut out = payload.to_vec();
    for s in slots {
        if let Some(m) = world.rts.monuments.get(&s.object) {
            // The occupant word of every slot cell (SAVE-01-61).
            let mut at = s.cells_at.0;
            while at + SLOT_CELL <= s.cells_at.1 {
                if let Some(c) = out.get_mut(at..at + SLOT_CELL) {
                    let cell = sf_game::Cell::new(word16(c, 0), word16(c, 2));
                    let word = world.slot_occupant(s.object, cell, word16(c, 5));
                    if let Some(d) = c.get_mut(5..7) {
                        d.copy_from_slice(&word.to_le_bytes());
                    }
                }
                at += SLOT_CELL;
            }
            // The owner, the timer, the production's ticks and length, and the exit cell — the
            // slot's own rally point (0x007557A0): a set rally point survives the save (RTS-01-42).
            let (mut ex, mut ey) = m.exit.map_or((0, 0), |c| (c.x, c.y));
            // A slot the source left without an exit (the original keeps none for a claimed
            // stone) got the angle-derived default on load; that is no rally point, so the
            // source's zero stays (SAVE-01-T34: the Leafshade save wrote back 4 bytes more).
            if s.exit.is_none() && m.exit == world.monument_default_exit(s.object) {
                (ex, ey) = (0, 0);
            }
            for (off, v) in [
                (0, m.owner),
                (3, m.timer),
                (5, m.progress),
                (7, m.duration),
                (9, m.power),
                (11, m.power_max),
                (17, ex),
                (19, ey),
            ] {
                if let Some(d) = out.get_mut(s.at + off..s.at + off + 2) {
                    d.copy_from_slice(&v.to_le_bytes());
                }
            }
        }
    }
    out
}

/// The bytes of one production queue entry.
const QUEUE_ENTRY: usize = 9;

/// The production queues (`0x21` v2, the object manager's queue map `+0x4C010`, writer
/// 0x0071DB20): `u16 count`, then per monument `{u16 object, u16 n, n x 9 bytes}`; an entry is
/// `{u16 figure, u16 creature, u16 unit, u8 tag, u16 0}` (pushed by 0x0071C440 from the queue
/// commands 0x006BA2A0 / 0x006BB290; unit 0 is a worker). An avatar on its way back has creature
/// and unit 0 and its wait in ticks in the last word (0x006BA730, CAMPAIGN-01-16c); the reader
/// gives the word to every entry as [`ProductionItem::Avatar`] when it is set, and the figure's
/// kind decides (`apply`). An empty payload is an empty map.
pub fn read_queues(payload: &[u8]) -> Result<BTreeMap<u16, Vec<Production>>, SaveGameError> {
    let mut out = BTreeMap::new();
    if payload.is_empty() {
        return Ok(out);
    }
    let mut r = Rd { b: payload, at: 0 };
    let count = r.u16().ok_or_else(|| bad("0x21 header"))?;
    for _ in 0..count {
        let object = r.u16().ok_or_else(|| bad("0x21 node"))?;
        let n = r.u16().ok_or_else(|| bad("0x21 node"))?;
        let mut queue = Vec::new();
        for _ in 0..n {
            let e = r.take(QUEUE_ENTRY).ok_or_else(|| bad("0x21 entry"))?;
            let unit = word16(e, 4);
            queue.push(Production {
                figure: word16(e, 0),
                creo: word16(e, 2),
                item: if unit == 0 && word16(e, 7) != 0 {
                    ProductionItem::Avatar(word16(e, 7))
                } else if unit == 0 {
                    ProductionItem::Worker
                } else {
                    ProductionItem::Unit(unit)
                },
                tag: e.get(6).copied().unwrap_or(0),
            });
        }
        out.insert(object, queue);
    }
    Ok(out)
}

/// The world's production queues as `0x21` v2 (the monuments that queue something, in object
/// order).
pub fn write_queues(world: &World) -> Vec<u8> {
    let busy: Vec<(u16, &sf_game::rts::Monument)> = world
        .rts
        .monuments
        .iter()
        .filter(|(_, m)| !m.queue.is_empty())
        .map(|(k, m)| (*k, m))
        .collect();
    let mut w = Vec::new();
    let count = u16::try_from(busy.len()).unwrap_or(u16::MAX);
    w.extend_from_slice(&count.to_le_bytes());
    for (object, m) in busy {
        w.extend_from_slice(&object.to_le_bytes());
        let n = u16::try_from(m.queue.len()).unwrap_or(u16::MAX);
        w.extend_from_slice(&n.to_le_bytes());
        for p in &m.queue {
            let unit = match p.item {
                ProductionItem::Worker | ProductionItem::Hero(_) | ProductionItem::Avatar(_) => 0,
                ProductionItem::Unit(u) => u,
            };
            let ticks = match p.item {
                ProductionItem::Avatar(ticks) => ticks,
                _ => 0,
            };
            w.extend_from_slice(&p.figure.to_le_bytes());
            w.extend_from_slice(&p.creo.to_le_bytes());
            w.extend_from_slice(&unit.to_le_bytes());
            w.push(p.tag);
            w.extend_from_slice(&ticks.to_le_bytes());
        }
    }
    w
}

/// The field list (`0x29` v1, the object manager's `+0x4C02C`): `u16` object ids, no header.
pub fn read_fields(payload: &[u8]) -> Vec<u16> {
    payload
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect()
}

/// The world's field list as `0x29` v1, in sowing order.
pub fn write_fields(world: &World) -> Vec<u8> {
    let mut out = Vec::with_capacity(world.rts.objects.fields.len() * 2);
    for id in &world.rts.objects.fields {
        out.extend_from_slice(&id.to_le_bytes());
    }
    out
}

/// The `0x29` chunk a save must gain: a source dump without the field list whose world holds sown
/// fields. The engine's writer 0x0071DB20 creates the chunk and writes the vector in sowing order;
/// the chunk-edit writer only replaces chunks it finds, so the caller appends this one after the
/// write (`SaveFile::write_dump_chunk`). `None` when the dump already holds the chunk or the world
/// has no fields - an unchanged resave of a dump without it stays byte-identical.
pub fn field_chunk_to_add(dump: &sf_save::Dump, world: &World) -> Option<Vec<u8>> {
    if dump.chunk(CHUNK_FIELDS, 0).is_some() || world.rts.objects.fields.is_empty() {
        return None;
    }
    Some(write_fields(world))
}

/// Read a key of an object's x-data packet from `0x18` v3.
fn packet_key(payload: &[u8], offsets: &BTreeMap<u16, usize>, packet: u16, key: u8) -> Option<u16> {
    let &at = offsets.get(&packet)?;
    (0..6).find_map(|k| {
        (payload.get(at + 4 + k) == Some(&key)).then(|| word16(payload, at + 10 + 2 * k))
    })
}

/// Write `value` under `key` in an object's packet: over the old value, else into a free slot.
/// `false` when the packet is missing or all six keys are taken.
fn set_packet_key(payload: &mut [u8], at: usize, key: u8, value: u16) -> bool {
    let slot = (0..6).find(|k| payload.get(at + 4 + k) == Some(&key));
    if let Some(k) = slot {
        if let Some(d) = payload.get_mut(at + 10 + 2 * k..at + 12 + 2 * k) {
            d.copy_from_slice(&value.to_le_bytes());
            return true;
        }
        return false;
    }
    let free = (0..6).find(|k| payload.get(at + 4 + k) == Some(&0));
    let Some(k) = free else {
        return false;
    };
    if let Some(d) = payload.get_mut(at + 4 + k..at + 5 + k) {
        if let Some(b) = d.first_mut() {
            *b = key;
        }
    }
    if let Some(d) = payload.get_mut(at + 10 + 2 * k..at + 12 + 2 * k) {
        d.copy_from_slice(&value.to_le_bytes());
        return true;
    }
    false
}

/// The x-data key of each building record (`@21`, carried at bytes 2..4).
fn building_packets(world: &World) -> Vec<(u16, u16)> {
    world
        .rts
        .records
        .iter()
        .filter_map(|(i, r)| {
            let key = word16(&r.carried, 2);
            (key != 0).then_some((*i, key))
        })
        .collect()
}

/// Read the buildings' loads (x-data `0x28`), feeds (5) and work flag (`0x0E`) from `0x18`.
fn read_building_data(dump: &sf_save::Dump, world: &mut World) {
    let Some(x) = dump.chunk(CHUNK_XDATA, 0).filter(|c| c.version == 3) else {
        return;
    };
    let offsets = packet_offsets(&x.payload);
    let packets = building_packets(world);
    for (building, packet) in packets {
        let loads = packet_key(&x.payload, &offsets, packet, xkey::LOADS);
        let fed = packet_key(&x.payload, &offsets, packet, xkey::FED);
        let work = packet_key(&x.payload, &offsets, packet, xkey::HAS_WORK);
        let fraction = packet_key(&x.payload, &offsets, packet, xkey::LIFE_FRACTION);
        // RACE-014: the stroke's fraction comes back, so a load does not restart it short.
        if let (Some(n), Some(rec)) = (fraction, world.rts.records.get_mut(&building)) {
            rec.life_carry = n;
        }
        if loads.is_none() && fed.is_none() && work.is_none() {
            continue;
        }
        let d = world.rts.building_data.entry(building).or_default();
        if let Some(n) = loads {
            d.loads = n;
        }
        if let Some(n) = fed {
            d.fed = n;
        }
        if let Some(n) = work {
            d.has_work = n != 0;
        }
    }
}

/// Read a save's RTS state into a world whose RTS part was set up from the map.
///
/// Every part is read on its own: one a reader refuses is reported and the parts after it (the
/// objects and gates, the deposits, the fields, the workers) are still restored (REVISIT-006).
/// The error names every part that failed.
pub fn apply(dump: &sf_save::Dump, world: &mut World) -> Result<(), SaveGameError> {
    let problems = apply_collecting(dump, world);
    if problems.is_empty() {
        Ok(())
    } else {
        Err(SaveGameError::Chunk(format!(
            "RTS state not restored: {}",
            problems.join("; ")
        )))
    }
}

/// [`apply`] that hands back what failed, one line per part, after restoring everything else.
pub fn apply_collecting(dump: &sf_save::Dump, world: &mut World) -> Vec<String> {
    let mut problems: Vec<String> = Vec::new();
    if let Some(c) = dump.chunk(CHUNK_BUILDINGS, 0).filter(|c| c.version == 11) {
        match read_buildings(&c.payload) {
            Ok((_, records)) => {
                // The save's table is the state (r63, item 12): a building the save lost must
                // not keep its cells blocked after the load, and one built during play gets its
                // footprint.
                world.restamp_buildings(&records);
                world.rts.records = records;
                // A building that fell inside its sink window before the save is in neither set
                // (its record's owner went at the fall): free its ground here (SAVE-01-T55). The
                // sweep needs a reason to believe a blocked cell is a lost building's: a table
                // that lists buildings (so an uncovered blocked cell is one the save lost) or the
                // dump's extras naming a building in its sink window (the map's last building
                // fell). Without either, the cell array is a world without buildings - the map's
                // paint a fresh world may carry - and is kept as the state it is.
                let falling = dump
                    .chunk(crate::extras::DUMP_CHUNK, 0)
                    .and_then(|c| crate::extras::falling_of_image(&c.payload).ok())
                    .unwrap_or_default();
                if !world.rts.records.is_empty() || !falling.is_empty() {
                    let live = world.rts.records.clone();
                    clear_lost_footprints(world, &live);
                }
            }
            Err(e) => problems.push(format!("the building table: {e}")),
        }
    }
    read_building_data(dump, world);
    // A map with no RTS players saves the fresh template's short player record (`fresh`'s
    // `chunk_players`, which `patch_players` leaves alone when the world has no players): the
    // reader's layout does not fit it and there is nothing to restore from it. That is not a
    // refused dump - refusing it dropped the whole revisit (figures, machines, fog), so the map
    // started over as a first visit on the carried "began here" flags (r67, the owner's
    // load-then-travel chain: 36 of Liannon's 71 machines, no troops).
    if let Some(c) = dump
        .chunk(CHUNK_PLAYERS, 0)
        .filter(|c| c.version == 23 && !is_template_player_record(&c.payload))
    {
        match read_players(&c.payload) {
            Ok((stocks, power)) => {
                // A record whose goods and power are at their start values is what the world's
                // tables hold as "no entry at all" (a stock entry is created by the first change;
                // the power pair's fallback is 10000/10000). Restoring it as an entry made a
                // reloaded world differ from the one that never left (SAVE-01-T16).
                world.rts.stocks.players = stocks
                    .into_iter()
                    .filter(|(_, s)| s.amounts.iter().flatten().any(|a| *a != 0))
                    .collect();
                world.rts.power = power.into_iter().collect();
            }
            Err(e) => problems.push(format!("the players' goods and power: {e}")),
        }
        match read_counters(&c.payload) {
            Ok((producers, army)) => {
                world.rts.production_workers = producers;
                world.rts.army_level = army;
            }
            Err(e) => problems.push(format!("the players' counters: {e}")),
        }
        if let Ok(banks) = read_banks(&c.payload) {
            world.rts.banks = banks;
        }
        // The healing-food fractions (`+0xAB`, FIG-STAT-09/DOC-12): the engine keeps them in the
        // player record, so a regenerating figure eats from the same counter after a load.
        match read_food(&c.payload) {
            Ok(food) => {
                let mut merged = world.regen_food().clone();
                for (slot, fractions) in food {
                    if fractions != [0, 0] {
                        merged.insert(slot, fractions);
                    }
                }
                world.set_regen_food(merged);
            }
            Err(e) => problems.push(format!("the players' food fractions: {e}")),
        }
        match player_layout(&c.payload) {
            Ok(layout) => {
                world.rts.upgrades = layout
                    .iter()
                    .filter_map(|p| {
                        let list = crate::upgradesave::read_list(&c.payload, p.upgrades);
                        (!list.is_empty()).then_some((p.slot, list))
                    })
                    .collect();
            }
            Err(e) => problems.push(format!("the players' upgrades: {e}")),
        }
        // The midnight lists (WORLD-01-5): a player record carries its own; only non-empty ones
        // are kept, as the world's table holds no entry for an empty list.
        match read_midnight_lists(&c.payload) {
            Ok(lists) => world.rts.midnight = lists,
            Err(e) => problems.push(format!("the players' midnight lists: {e}")),
        }
    }
    world.rts.upgrading = dump
        .chunk(crate::upgradesave::CHUNK_COUNTDOWNS, 0)
        .filter(|c| c.version == 3)
        .map(|c| crate::upgradesave::read_countdowns(&c.payload))
        .unwrap_or_default();
    if let Some(c) = dump.chunk(CHUNK_SLOTS, 0).filter(|c| c.version == 2) {
        // A layout the reader refuses leaves the monuments as the map built them.
        let slots = match slot_layout(&c.payload) {
            Ok(slots) => Some(slots),
            Err(e) => {
                problems.push(format!("the monument slots: {e}"));
                None
            }
        };
        if slots.is_some() {
            world.claimed_monuments.clear();
        }
        // The exit cell comes with the slot (RTS-01-42): a set rally point is a save away from
        // being lost, and the claim's default exit is the field it overwrites. Only a record whose
        // exit is unset (an older or fresh file) falls back to the angle-derived cell.
        let mut missing_exit: Vec<u16> = Vec::new();
        for slot in slots.into_iter().flatten() {
            let owner = slot.owner;
            if let Some(m) = world.rts.monuments.get_mut(&slot.object) {
                m.owner = owner;
                m.timer = slot.timer;
                m.progress = slot.progress;
                m.duration = slot.duration;
                m.power = slot.power;
                m.power_max = slot.power_max;
                if let Some(exit) = slot.exit {
                    m.exit = Some(exit);
                }
                // The places the special holds come back with it (RTS-01-44): a loaded game's
                // last monument of a race still takes the race's figures when it is given up.
                if slot.places.is_empty() {
                    world.rts.bound_places.remove(&slot.object);
                } else {
                    world
                        .rts
                        .bound_places
                        .insert(slot.object, slot.places.clone());
                }
                if owner != 0 {
                    world.claimed_monuments.push(sf_game::ClaimedMonument {
                        cell: m.cell,
                        player: owner,
                    });
                    if slot.exit.is_none() {
                        missing_exit.push(slot.object);
                    }
                }
            }
        }
        for object in missing_exit {
            world.reset_monument_exit(object);
        }
        // The players' own lists hold more than the owners above: a bindstone another clan holds
        // stands in the list of each player that bound to it (CAMPAIGN-01-15).
        let lists = dump
            .chunk(CHUNK_PLAYERS, 0)
            .filter(|c| c.version == 23 && !is_template_player_record(&c.payload))
            .map_or_else(Vec::new, |c| {
                read_monument_lists(&c.payload).unwrap_or_else(|e| {
                    problems.push(format!("the players' monument lists: {e}"));
                    Vec::new()
                })
            });
        for (player, object) in lists {
            if let Some(cell) = world.rts.monuments.get(&object).map(|m| m.cell) {
                world.add_claimed_monument(player, object, cell);
            }
        }
    }
    if let Some(c) = dump
        .chunk(CHUNK_PLAYERS, 0)
        .filter(|c| c.version == 23 && !is_template_player_record(&c.payload))
    {
        match read_hero_slots(&c.payload) {
            Ok(slots) => world.heroes.summoned = slots,
            Err(e) => problems.push(format!("the hero slots: {e}")),
        }
    }
    if let Some(c) = dump.chunk(CHUNK_QUEUES, 0).filter(|c| c.version == 2) {
        let queues = read_queues(&c.payload).unwrap_or_else(|e| {
            problems.push(format!("the production queues: {e}"));
            BTreeMap::new()
        });
        for (object, queue) in queues {
            // A hero's entry looks like a worker's; the player's hero slot that holds the
            // figure names it (HERO-01-10).
            let queue: Vec<Production> = queue
                .into_iter()
                .map(|mut p| {
                    if let Some(((_, k), _)) =
                        world.heroes.summoned.iter().find(|(_, f)| **f == p.figure)
                    {
                        p.item = ProductionItem::Hero(*k);
                    } else if let ProductionItem::Avatar(_) = p.item {
                        let avatar = world
                            .figure(p.figure)
                            .is_some_and(|f| f.job.task == sf_game::figure::KIND_AVATAR);
                        if !avatar {
                            p.item = ProductionItem::Worker;
                        }
                    }
                    p
                })
                .collect();
            if let Some(m) = world.rts.monuments.get_mut(&object) {
                m.queue = queue.into_iter().collect();
            }
        }
    }
    // The deposits: amounts, regrowth, the tree list (RTS-01-16).
    crate::depositsave::apply(dump, world);
    // The object table's rows (SAVE-01-T3): the script-visible table takes the saved rows, so
    // what a script made of an object stands again.
    crate::objsave::apply(dump, world);
    // The field list: the chunk holds the object manager's vector in sowing order (0x29 v1,
    // 0x0071DB20 / 0x0071CFF0). A save without the chunk leaves the vector empty, as the engine's
    // loader does (only the sow adds to it; the map's own field objects are not entered).
    if let Some(c) = dump.chunk(CHUNK_FIELDS, 0).filter(|c| c.version == 1) {
        world.rts.objects.fields = read_fields(&c.payload);
    }
    // A corpse's meat left is the engine's x-data key `0x32` (RTS-01-19): the death grant writes
    // the unit's `MeatAmount`, every cut takes 10 off and the collector's search reads it. A
    // corpse cut before the save comes back with what is left, a used-up one (0) stays used up
    // instead of reading as its unit's full amount; a retail save's corpses load the same way.
    if let Some(x) = dump.chunk(CHUNK_XDATA, 0).filter(|c| c.version == 3) {
        let offsets = packet_offsets(&x.payload);
        for (figure, key) in figure_packets(dump) {
            if let Some(meat) = packet_key(&x.payload, &offsets, key, xkey::MEAT) {
                world.rts.meat.insert(figure, meat);
            }
        }
    }
    world.adopt_loaded_workers();
    // The workers' x-data: their area, object, phase and work done.
    if let Some(x) = dump.chunk(CHUNK_XDATA, 0).filter(|c| c.version == 3) {
        let offsets = packet_offsets(&x.payload);
        for (figure, key) in figure_packets(dump) {
            // A figure waiting inside (a production's reserved figure) or a corpse has no
            // chain to resume; its idle packet is not worker data.
            if !world.figure(figure).is_some_and(|f| {
                !f.has_flag(sf_game::figure::figure_flags::RESERVED_ONLY)
                    && !f.has_flag(sf_game::figure::figure_flags::DEAD)
            }) {
                continue;
            }
            // The save gave this figure an x-data key because the world held worker data for it.
            // An *empty* packet is a worker with no chain yet (idle, or newly produced and still
            // standing): its entry is the default the world created for it - dropping it made a
            // reloaded free game count 5 workers where the world that never left had 15. A packet
            // with keys is read below, and one with keys none of the chain uses keeps today's
            // behaviour (an unchanged resave stays byte-identical).
            let Some(&at) = offsets.get(&key) else {
                world.rts.workers.entry(figure).or_default();
                continue;
            };
            let values = packet_values(&x.payload, at);
            if values.is_empty() {
                world.rts.workers.entry(figure).or_default();
                continue;
            }
            if !values.iter().any(|(k, _, _)| {
                matches!(*k, xkey::OBJECT | xkey::AREA_X | xkey::PLANTS | xkey::RING)
            }) {
                continue;
            }
            let d = world.rts.workers.entry(figure).or_default();
            let (mut ax, mut ay) = (d.area.x, d.area.y);
            for (k, v, _) in values {
                match k {
                    xkey::AREA_X => ax = v,
                    xkey::AREA_Y => ay = v,
                    xkey::OBJECT => d.target = v,
                    // The phase is the work job's stroke counter as well as the gatherer's 0/1 (the farmer,
                    // the fisher, the hunter and the corpse collector count strokes in it): the
                    // file's own word is kept, so a reload resumes the count and an unchanged
                    // resave writes it back (the retail Eloni save holds 5 and 6, SAVE-01-T34).
                    xkey::PHASE => d.phase = v.min(255) as u8,
                    xkey::WORK => d.work = v,
                    xkey::RING => d.ring = v,
                    xkey::PLANTS => d.plants = v.min(255) as u8,
                    xkey::DELIVER => d.deliver_to = v,
                    _ => {}
                }
            }
            d.area = sf_game::Cell::new(ax, ay);
            let object = d.target;
            let mut deliver = d.deliver_to;
            // A carrier whose x-data has no building yet (a save that predates the key) gets it
            // from its delivery walk's target (`{2, building}`). A builder's walk target is a
            // building too but it carries nothing, so it is not a delivery.
            if deliver == 0 {
                if let Some(f) = world.figure(figure) {
                    if f.good != 0 && f.job.target.kind == 2 {
                        deliver = f.job.target.index;
                    }
                }
            }
            if let Some(d) = world.rts.workers.get_mut(&figure) {
                d.deliver_to = deliver;
            }
            let busy = world
                .figure(figure)
                .is_some_and(|f| sf_game::rts::workers::gathering(f.job.id));
            if busy && world.rts.objects.resources.contains_key(&object) {
                world.rts.reserved.insert(object);
            }
        }
    }
    // The work marks are the cell array's `0x100` flags (`0x1A` slot 0), and the load reads the
    // cells before the app sets the RTS state up (`World::init_rts` builds a fresh `RtsState`, so
    // the earlier `adopt_loaded_marks` is gone). Rebuild the set from the grid here, at the end
    // of the RTS restore: a farmer's sow or harvest cell, a chosen tree and a fish keep their
    // mark, and the loaded world's set is the one a world that never left holds.
    world.adopt_loaded_marks();
    problems
}

/// The cells a save's live building records cover with a footprint (`building_cells`, the mask
/// `add_building` painted).
fn building_footprint_cells(
    world: &World,
    live: &BTreeMap<u16, BuildingRecord>,
) -> BTreeSet<sf_game::Cell> {
    let mut covered = BTreeSet::new();
    for r in live
        .values()
        .filter(|r| r.owner != sf_game::buildings::NO_OWNER)
    {
        covered.insert(r.cell);
        for (dx, dy, _) in world.building_cells(r.kind, r.angle) {
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(r.cell.x) + dx),
                u16::try_from(i32::from(r.cell.y) + dy),
            ) else {
                continue;
            };
            covered.insert(sf_game::Cell::new(x, y));
        }
    }
    covered
}

/// The engine's teardown rule (0x006DAA30) for a building the save no longer lists: its ground is
/// free again (SAVE-01-09, "a building the save no longer lists leaves no blocked cell").
/// [`World::restamp_buildings`] removes the footprints of the records the world holds when the save
/// lost them, but a save written before SAVE-01-T56 (and a retail save taken inside the sink
/// window) lists no record for a building that had fallen: that build dropped the record's owner
/// at the fall, so its `0x0A` does not list it, while the save's cells still carry its blocked
/// footprint. A blocked building cell that no live record covers is such a building's: clear it,
/// so such a save does not come back with an invisible wall. A save of this build lists the ruin
/// until its teardown, so its footprint is covered and kept, as the engine keeps it. Runs only
/// with a footprint catalogue: without one the grid was never painted and `building_cells` cannot
/// tell a footprint from its anchor.
fn clear_lost_footprints(world: &mut World, live: &BTreeMap<u16, BuildingRecord>) {
    use sf_game::map::cell_flags as cf;
    if world.rts.footprints.is_none() {
        return;
    }
    let covered = building_footprint_cells(world, live);
    let side = world.grid.size();
    let mut lost: Vec<(sf_game::Cell, sf_game::map::CellState)> = Vec::new();
    for (index, state) in world.grid.cells().iter().enumerate() {
        if state.flags & (cf::BUILDING | cf::BUILDING_FIELD) == 0 {
            continue;
        }
        let Ok(x) = u16::try_from(index % usize::from(side)) else {
            continue;
        };
        let Ok(y) = u16::try_from(index / usize::from(side)) else {
            continue;
        };
        let cell = sf_game::Cell::new(x, y);
        // Only a blocked cell is a wall: a field cell the map painted differently from the
        // record's mask does not obstruct anything, and clearing it would rewrite an unchanged
        // save's cell array.
        if state.flags & cf::BLOCKED != 0 && !covered.contains(&cell) {
            lost.push((cell, *state));
        }
    }
    for (cell, state) in lost.iter() {
        world.grid.set_dynamic(
            *cell,
            state.flags & !(cf::BLOCKED | cf::BUILDING | cf::BUILDING_FIELD),
            state.sector,
            state.path_bits,
        );
    }
    if !lost.is_empty() {
        // The path tree is rebuilt once, as after a save's whole cell array.
        world.rebuild_quads();
    }
}

/// Take the slot index (key `0x2E`) out of the packets of the figures that left its x-data group:
/// a job change to a job of another group removes the old job's keys (0x006DF6E0 with 0x00753EF0,
/// SAVE-01-71). `source` is the save the packets come from; a figure it did not have in one of
/// [`SLOT_JOBS`] keeps its bytes.
fn drop_left_slots(
    payload: &mut [u8],
    source: &sf_game::savegame::FigureStream,
    world: &World,
    holders: &BTreeMap<u16, u16>,
) {
    let offsets = packet_offsets(payload);
    for (figure, saved) in &source.records {
        let in_group = |job: u16| SLOT_JOBS.contains(&job);
        if !in_group(word16(&saved.image, JOB_ID))
            || holders.contains_key(figure)
            || world.figure(*figure).is_some_and(|f| in_group(f.job.id.0))
        {
            continue;
        }
        let Some(&at) = offsets.get(&word16(&saved.image, JOB_XDATA_KEY)) else {
            continue;
        };
        let Some(k) = (0..6).find(|k| payload.get(at + 4 + k) == Some(&xkey::SLOT)) else {
            continue;
        };
        for at in [at + 4 + k, at + 10 + 2 * k, at + 11 + 2 * k] {
            if let Some(b) = payload.get_mut(at) {
                *b = 0;
            }
        }
    }
}

/// The x-data chunk with the loaded workers' values written over the source's, a packet added
/// for every worker and corpse the source had none for (`added`: key to its 32 bytes, from
/// [`worker_packets`] and [`corpse_packets`]), beside the buildings' loads, feeds and work flag.
pub fn patch_xdata(
    payload: &[u8],
    world: &World,
    written: &BTreeMap<u16, u16>,
    added: &BTreeMap<u16, [u8; 32]>,
    holders: &BTreeMap<u16, u16>,
) -> Vec<u8> {
    let mut out = payload.to_vec();
    let mut offsets = packet_offsets(payload);
    // A packet of a figure the source did not have: the pool's next id, its entry from the
    // world's own data (a worker's chain progress, a corpse's meat left).
    let mut top = word16(payload, 0);
    for (key, entry) in added {
        if offsets.contains_key(key) {
            continue;
        }
        let at = out.len() + 2;
        out.extend_from_slice(&key.to_le_bytes());
        out.extend_from_slice(entry);
        offsets.insert(*key, at);
        top = top.max(*key);
    }
    if top != 0 {
        if let Some(dst) = out.get_mut(0..2) {
            dst.copy_from_slice(&top.to_le_bytes());
        }
    }
    // A worker's packet keeps the keys the source had: values the world derived from the job
    // target (the object and area of an idle figure, RTS-01-14) are not added, so an unchanged
    // save keeps its bytes; a key the packet holds is written with the world's value. The chain
    // progress (`0x0E` work, 5 phase, `0x0F` the place in the table, `0x0B` plant runs) is added
    // when the world has it and the source packet does not: a worker saved before its first
    // stroke has no work key yet, and a reload must not restart the stroke (RTS-01-14).
    let put_existing = |out: &mut [u8], at: usize, key: u8, value: u16| {
        if (0..6).any(|k| out.get(at + 4 + k) == Some(&key)) {
            set_packet_key(out, at, key, value);
        }
    };
    // The chain progress, and a building's own state (loads, feeds, the work flag: 0x006DA230
    // adds the key in the engine), is written over the source's key or added for a non-zero
    // value.
    let put_progress = |out: &mut [u8], at: usize, key: u8, value: u16| {
        let has = (0..6).any(|k| out.get(at + 4 + k) == Some(&key));
        if has || value != 0 {
            set_packet_key(out, at, key, value);
        }
    };
    for (figure, key) in written {
        let (Some(&at), Some(d)) = (offsets.get(key), world.rts.workers.get(figure)) else {
            continue;
        };
        // The work area is a farmer's sow or harvest cell (0x006E9070 writes it into the job's
        // x-data group: jobs 84/86 walk to sow, 85 sows, 89/91 walk to harvest, 90 harvests).
        // Only those add a key the source packet lacks; another job's packet keeps its bytes (a
        // hunter's area is our bookkeeping, not the engine's x-data, so an unchanged resave of a
        // save with hunters stays byte-identical).
        let farm_walk = world
            .figure(*figure)
            .is_some_and(|f| matches!(f.job.id.0, 84 | 85 | 86 | 89 | 90 | 91));
        for (k, v, add) in [
            (xkey::AREA_X, d.area.x, farm_walk),
            (xkey::AREA_Y, d.area.y, farm_walk),
            (xkey::OBJECT, d.target, false),
            (xkey::PHASE, u16::from(d.phase), true),
            (xkey::WORK, d.work, true),
            (xkey::RING, d.ring, true),
            (xkey::PLANTS, u16::from(d.plants), true),
            (xkey::DELIVER, d.deliver_to, false),
        ] {
            if add {
                put_progress(&mut out, at, k, v);
            } else {
                put_existing(&mut out, at, k, v);
            }
        }
    }
    // A corpse's meat left (RTS-01-19): the engine keeps it in the packet's key `0x32`. A corpse
    // the world cut comes back with what is left instead of its unit's full amount, and a used-up
    // one (0) stays used up, so a reload neither refills a corpse nor lets a collector take it
    // again. The value is written over the source's key or added: a corpse saved before its
    // first cut has no key yet.
    for (figure, key) in written {
        let Some(&meat) = world.rts.meat.get(figure) else {
            continue;
        };
        let Some(&at) = offsets.get(key) else {
            continue;
        };
        put_progress(&mut out, at, xkey::MEAT, meat);
    }
    // The slot a claiming figure holds: the claim 0x006DEB30 writes the cell's index (0x0070094A).
    // A figure that holds one now gets the key written (added when its packet had none - a claim
    // after the source save); one that left loses it in [`drop_left_slots`].
    for (figure, key) in written {
        let Some(index) = holders.get(figure) else {
            continue;
        };
        let Some(&at) = offsets.get(key) else {
            continue;
        };
        set_packet_key(&mut out, at, xkey::SLOT, *index);
    }
    for (building, key) in building_packets(world) {
        let Some(&at) = offsets.get(&key) else {
            continue;
        };
        let d = world.building_data(building);
        let fraction = world.rts.records.get(&building).map_or(0, |r| r.life_carry);
        for (k, v) in [
            (xkey::LIFE_FRACTION, fraction),
            (xkey::LOADS, d.loads),
            (xkey::FED, d.fed),
            (xkey::HAS_WORK, u16::from(d.has_work)),
        ] {
            put_progress(&mut out, at, k, v);
        }
    }
    out
}

/// The RTS chunk edits of a save of `world` over the source dump; none for a world without RTS
/// state (so a world loaded without it writes the source bytes). `dropped` holds the object ids
/// the object-table writer removed (used-up deposits, script removals); their resource data and
/// tile-list rows go the same way.
pub(crate) fn edits(
    dump: &sf_save::Dump,
    world: &World,
    dropped: &std::collections::BTreeSet<u16>,
    written: &BTreeMap<u16, u16>,
    added: &BTreeMap<u16, [u8; 32]>,
    deposits: &[(u16, u16)],
) -> Result<Vec<ChunkEdit>, SaveGameError> {
    let mut out = Vec::new();
    // The per-player statistics (chunk 0x05 v3): written when they differ from the source's.
    if let Some(c) = dump
        .chunk(crate::statssave::CHUNK, 0)
        .filter(|c| c.version == crate::statssave::VERSION)
    {
        let payload = crate::statssave::write(&world.player_stats);
        // A world that never had its counters touched holds no record; the save's record is the
        // start record the engine's placement created (SAVE-01-T27, `statssave::read`). Keeping
        // the source's bytes then keeps an unchanged save byte-identical, and a world our start
        // gave a record (`World::start_player_stats`) writes that same record.
        if payload != c.payload && world.player_stats.iter().next().is_some() {
            out.push(ChunkEdit { id: c.id, payload });
        }
    }
    let rts = !(world.rts.records.is_empty() && world.rts.monuments.is_empty());
    if !rts && world.rts.objects.used.is_empty() {
        // No RTS lane is live (a world loaded for figures, cells and clock only): the source's
        // resource data, regrowth map and tree list stand. Only the object table's dropped ids
        // are cleaned up — their packets go and their tile-list rows leave.
        if !dropped.is_empty() {
            out.extend(crate::depositsave::edits(
                dump, world, None, dropped, deposits,
            ));
        }
        return Ok(out);
    }
    // The figures that hold a special's slot, by the cell's index in the source `0x33` list.
    let holders = dump
        .chunk(CHUNK_SLOTS, 0)
        .filter(|c| c.version == 2)
        .map(|c| slot_holders(&c.payload, world))
        .unwrap_or_default();
    // The workers' packets first, then the deposits' values in the same resource data.
    let xdata = dump
        .chunk(CHUNK_XDATA, 0)
        // The buildings' packets are patched whether or not a worker is alive: the engine keeps a
        // building's x-data with the building (RACE-014), not with its builders.
        .filter(|c| {
            c.version == 3 && !(world.rts.workers.is_empty() && world.rts.records.is_empty())
        })
        .map(|c| {
            let mut out = patch_xdata(&c.payload, world, written, added, &holders);
            if let Some(source) = dump
                .chunk(CHUNK_FIGURES, 0)
                .and_then(|c| sf_game::savegame::FigureStream::parse(&c.payload).ok())
            {
                drop_left_slots(&mut out, &source, world, &holders);
            }
            out
        });
    out.extend(crate::depositsave::edits(
        dump, world, xdata, dropped, deposits,
    ));
    if !rts {
        return Ok(out);
    }
    if let Some(c) = dump.chunk(CHUNK_BUILDINGS, 0).filter(|c| c.version == 11) {
        if !world.rts.records.is_empty() {
            let (max_used, _) = read_buildings(&c.payload)?;
            out.push(ChunkEdit {
                id: c.id,
                payload: write_buildings(max_used, &world.rts.records),
            });
        }
    }
    if let Some(c) = dump.chunk(CHUNK_PLAYERS, 0).filter(|c| c.version == 23) {
        out.push(ChunkEdit {
            id: c.id,
            payload: patch_players(&c.payload, world)?,
        });
    }
    if let Some(c) = dump.chunk(CHUNK_SLOTS, 0).filter(|c| c.version == 2) {
        out.push(ChunkEdit {
            id: c.id,
            payload: patch_slots(&c.payload, world)?,
        });
    }
    // The building upgrade countdowns (0x32 v3, RTS-01-37): written when the world has any or
    // the source did.
    if let Some(c) = dump
        .chunk(crate::upgradesave::CHUNK_COUNTDOWNS, 0)
        .filter(|c| c.version == 3)
    {
        let payload = crate::upgradesave::write_countdowns(&world.rts.upgrading);
        if crate::upgradesave::read_countdowns(&c.payload) != world.rts.upgrading {
            out.push(ChunkEdit { id: c.id, payload });
        }
    }
    // The field list (0x29 v1): the ids in sowing order; an empty list is an empty chunk.
    if let Some(c) = dump.chunk(CHUNK_FIELDS, 0).filter(|c| c.version == 1) {
        let payload = write_fields(world);
        if payload != c.payload {
            out.push(ChunkEdit { id: c.id, payload });
        }
    }
    // The queues: an unchanged load keeps the source bytes (retail writes an empty map as an
    // empty encoding).
    if let Some(c) = dump.chunk(CHUNK_QUEUES, 0).filter(|c| c.version == 2) {
        let busy = world.rts.monuments.values().any(|m| !m.queue.is_empty());
        let was_busy = read_queues(&c.payload)?.values().any(|q| !q.is_empty());
        if busy || was_busy {
            out.push(ChunkEdit {
                id: c.id,
                payload: write_queues(world),
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// A source worker whose data the load derives from its job (a woodcutter's search or walk
    /// home, a stonecutter's, a shrine's) keeps its key 0 and gets no x-data packet; once the
    /// job no longer explains the data, a key is given.
    #[test]
    fn a_derived_worker_keeps_its_missing_xdata_key() {
        let mut world = World::new(
            sf_game::MapGrid::flat(32),
            sf_game::JobTable::from_millis(&[]),
        );
        world.insert(
            1,
            sf_game::Figure {
                owner: 1,
                cell: sf_game::Cell::new(5, 5),
                job: sf_game::JobRecord {
                    id: sf_game::JobId(27),
                    task: 2,
                    target: sf_game::JobTarget {
                        kind: 3,
                        index: 40,
                        x: 0,
                        y: 0,
                    },
                    walk_to: (5, 5),
                    ..sf_game::JobRecord::default()
                },
                ..sf_game::Figure::default()
            },
        );
        world.adopt_loaded_workers();
        let mut stream = sf_game::savegame::FigureStream {
            max_used: 1,
            records: BTreeMap::from([(1, sf_game::savegame::SavedFigure::blank())]),
        };
        let added = assign_worker_keys(
            &mut stream,
            Some(&[0, 0]),
            Some(&BTreeSet::new()),
            0,
            &world,
        );
        assert!(added.is_empty(), "a job-derived worker takes no packet");
        assert_eq!(word16(&stream.records[&1].image, JOB_XDATA_KEY), 0);
        // The job no longer names the work: the worker data is progress and takes a key.
        world.figure_mut(1).unwrap().job.target = sf_game::JobTarget::default();
        let added = assign_worker_keys(
            &mut stream,
            Some(&[0, 0]),
            Some(&BTreeSet::new()),
            0,
            &world,
        );
        assert_eq!(added, vec![(1, 1)]);
        assert_eq!(word16(&stream.records[&1].image, JOB_XDATA_KEY), 1);
    }

    #[test]
    fn a_building_record_round_trips() {
        let mut records = BTreeMap::new();
        records.insert(
            21,
            BuildingRecord {
                cell: sf_game::Cell::new(184, 282),
                owner: 1,
                kind: 75,
                race: 1,
                flags: 2,
                build_up: 140,
                build_max: 140,
                health: 1,
                life_current_max: 1,
                life_max: 70,
                angle: 355,
                max_workers: 1,
                level: 1,
                carried: {
                    let mut c = vec![114, 0, 0x68, 4];
                    c.extend_from_slice(&1u16.to_le_bytes());
                    c.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7]);
                    c.extend_from_slice(&[0; 8]);
                    c.extend_from_slice(&[190, 0, 26, 1]);
                    c
                },
                ..BuildingRecord::default()
            },
        );
        let bytes = write_buildings(21, &records);
        let (max, back) = read_buildings(&bytes).unwrap();
        assert_eq!(max, 21);
        assert_eq!(back, records);
        assert_eq!(write_buildings(max, &back), bytes);
    }

    /// RTS-01-10/-41: the level the add used is the record's byte `+0x33` (the writer 0x006C7F10
    /// puts it between the worker counts and the entry point) and survives the chunk.
    #[test]
    fn a_buildings_level_and_its_scaled_life_round_trip() {
        let mut records = BTreeMap::new();
        records.insert(
            7,
            BuildingRecord {
                cell: sf_game::Cell::new(164, 343),
                owner: 0,
                kind: 116,
                race: 2,
                flags: 3,
                build_max: 200,
                health: 468,
                life_current_max: 468,
                life_max: 468,
                angle: 0,
                level: 6,
                ..BuildingRecord::default()
            },
        );
        let bytes = write_buildings(7, &records);
        let (_, back) = read_buildings(&bytes).unwrap();
        let r = &back[&7];
        assert_eq!(r.level, 6);
        assert_eq!(r.life_max, 468);
        assert_eq!(r.health, 468);
        assert_eq!(back, records);
        assert_eq!(write_buildings(7, &back), bytes);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod template_record_tests {
    use super::*;

    /// The fresh builder's short record (`chunk_players`): `{1, 1, slot 1}` and 296 bytes.
    fn template() -> Vec<u8> {
        let mut p = vec![0u8; TEMPLATE_PLAYERS_LEN];
        p[0] = 1;
        p[2] = 1;
        p[4] = 1;
        // What `chunk_players` puts in the slot: the 100, a flag, the player's name at +175 (a
        // u32 length and UTF-16), a flag at +219.
        let slot = &mut p[6..];
        slot[0..4].copy_from_slice(&100u32.to_le_bytes());
        slot[4] = 1;
        slot[175..179].copy_from_slice(&6u32.to_le_bytes());
        for (k, u) in "Aaargh".encode_utf16().enumerate() {
            slot[179 + 2 * k..181 + 2 * k].copy_from_slice(&u.to_le_bytes());
        }
        slot[219] = 4;
        p
    }

    /// A real-shaped record for one player with empty names and lists (the reader's layout).
    fn real_shaped() -> Vec<u8> {
        let mut p = vec![1, 0, 1, 0, 1, 0];
        p.extend([0u8; 5]);
        p.extend(vec![0u8; GOODS * 8 + 8]);
        p.extend([0u8; 2]);
        p.extend(0u32.to_le_bytes()); // the name
        p.extend([0u8; 10]);
        for _ in 0..5 {
            p.extend(0u32.to_le_bytes());
        }
        p.extend(vec![0u8; 1 + 7 + 14 + 4]);
        p.extend(vec![0u8; COUNTER_RACES * COUNTER_CATEGORIES + 1]);
        p.extend([0u8; 2]);
        p.extend([0u8; 2]); // n
        p.extend([0u8; 2]); // m
        p.extend([0u8; 2]); // upgrades
        p.extend([0u8; 2]); // n8
        p.extend(vec![0u8; 8 + 2 + 7]);
        p
    }

    #[test]
    fn the_short_template_is_recognised_and_only_it() {
        let t = template();
        assert!(
            player_layout(&t).is_err(),
            "the reader's layout does not fit it"
        );
        assert!(is_template_player_record(&t));
        // One byte off either way is not the template.
        assert!(!is_template_player_record(&t[..t.len() - 1]));
        let mut longer = t.clone();
        longer.push(0);
        assert!(!is_template_player_record(&longer));
        // Another player count or slot is not the template.
        let mut two = t.clone();
        two[2] = 2;
        assert!(!is_template_player_record(&two));
    }

    #[test]
    fn a_real_shaped_record_reads_and_a_truncated_one_stays_an_error() {
        let real = real_shaped();
        assert!(
            player_layout(&real).is_ok(),
            "{:?}",
            player_layout(&real).err()
        );
        assert!(!is_template_player_record(&real));
        // Cut anywhere short of its end: an error, never taken for the template.
        for cut in [real.len() - 1, real.len() / 2, 40] {
            let short = &real[..cut];
            assert!(player_layout(short).is_err());
            assert!(!is_template_player_record(short));
        }
    }

    /// WORLD-01-5: a pending midnight entry rides in the player record of chunk `0x15` (the
    /// vector `+0x171`, writer 0x006A4720 / reader 0x006A2F40) and survives the patch in both
    /// directions; the layout stays readable for the original's reader.
    #[test]
    fn a_midnight_list_round_trips_through_the_players_chunk() {
        let entry = sf_game::midnight::MidnightRecord {
            unit: 0x50F,
            creature: 0x1F4,
            cell: sf_game::Cell::new(10, 10),
        };
        let payload = new_player_chunk(100, "HERO", 7);
        // A new game's list is empty: the count word sits where the layout says.
        let at = player_layout(&payload).unwrap()[0].midnight.0;
        assert_eq!(word16(&payload, at), 0);
        let mut world = World::new(
            sf_game::MapGrid::flat(8),
            sf_game::JobTable::from_millis(&[]),
        );
        world.rts.midnight.insert(1, vec![entry]);
        let patched = patch_players(&payload, &world).unwrap();
        let back = read_midnight_lists(&patched).unwrap();
        assert_eq!(back.get(&1).map(Vec::as_slice), Some(&[entry][..]));
        // The engine's record layout: unit, creature row, x, y, little-endian.
        let (from, to) = player_layout(&patched).unwrap()[0].midnight;
        assert_eq!(to - from, 2 + 8, "one entry");
        assert_eq!(&patched[from + 2..from + 4], &0x50Fu16.to_le_bytes());
        assert_eq!(&patched[from + 4..from + 6], &0x1F4u16.to_le_bytes());
        assert_eq!(&patched[from + 6..from + 8], &10u16.to_le_bytes());
        // Patching an up-to-date save changes nothing.
        let repatched = patch_players(&patched, &world).unwrap();
        assert_eq!(repatched, patched);
    }
}

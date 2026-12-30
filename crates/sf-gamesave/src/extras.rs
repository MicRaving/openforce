// SPDX-License-Identifier: GPL-3.0-or-later
//! What the world keeps that the engine's chunks do not hold (r42): the player-respawn requests,
//! the Shift-click order queues, the workers' x-data and the tuning record.
//!
//! The engine's figure record has the figure's formation id at `+507` and its walk waypoints in
//! the job record, but the scheduled respawn event, OpenForce's generalised order queue
//! ([`sf_game::figure::Figure::order_queue`], INPUT-01-21) and the workers' x-data counters have
//! no chunk this reader models. They are written as one OpenForce-owned image that rides after
//! the engine's list in outer chunk `0x1B5A` (see [`crate::platform`]'s trailer, version 2) and as
//! a chunk of a platform dump. The engine never asks for either, so the original loads our saves.
//!
//! The formations are no longer part of the image: they travel in the engine's own chunk `0x0E`
//! ([`sf_game::savegame::FormationTable`], FORMATION-01-02), and an image written by this build
//! holds none. The formation fields are still read: a save from before the chunk carries them
//! here, and a load from such an image restores them.
//!
//! An empty image is no image: a world with no respawn request, no queued order and no worker
//! mid-cut writes nothing, so a save of such a world stays byte-identical to its source.

use std::collections::BTreeSet;

use sf_game::campaign::PendingRespawn;
use sf_game::effects::{EffectAt, VisualEffect};
use sf_game::formation::{Formation, Formations, Member};
use sf_game::rts::WorkerData;
use sf_game::spells::{BuildingHit, Delivery, Payload, RecastStamps, SpellSlot, SpellTarget};
use sf_game::{Cell, JobId, JobRecord, JobTarget, PathCode, World};

use crate::SaveGameError;

mod regiontree;

/// The chunk id of the image in a platform dump (slot 0): outside every id the engine writes.
pub const DUMP_CHUNK: u16 = 0xF042;
/// The image version (2 adds the tuning record: the mods and the rules hash; 3 the workers'
/// x-data; 4 the mod-set hash; 5 the developer switches, fast build and requirements off; 6 the
/// monuments' rally flags on figures, RTS-01-45; 7 the allied-auras rule in the tuning record; 8
/// the spell state: the spell table, the cooldowns and the effect records, SAVE-01-R9; 9 the
/// scripts' info text on the screen, SAVE-01-T13; 10 the state a save lost: the healing-food
/// fractions, the foreign bind points, the interrupted gotos, the buildings' entry claims and
/// build backlog, the falling buildings and their count, the fast-build mode, the weather's slot
/// and the loot stream, SAVE-01-T16; 11 the hero a prologue game's creation screen made
/// (PLAY-01-17), so a save on the prologue's map can hand it over after a load, SAVE-01-T17; 12
/// the tracked seats' fog (SAVE-01-T18), so a loaded map keeps the ground the player explored;
/// 13 the loot the drop step had not landed yet, its orders and the open loot windows; 14 the
/// computer seats' decision state (SAVE-01-T19, AI-LOAD): the application's own record per seat,
/// carried verbatim so a loaded free game's seat continues the match it was playing; 15 the
/// computer seats' hero parts (SAVE-01-T26): their rune boards, hero records, memorised spells and
/// worn items, which the player database holds for the human (100) only - the engine has no
/// numbering for a second player, so they ride in this, our own, section; 16 the player's six
/// control groups, SAVE-01-T50, the application's own record; 17 the posts standing player
/// figures walk back to after a chase, O5-27; 18 the figures waiting for their plan under the
/// tick's plan budget, PERF-01-STAGGER-18; 19 the order-stagger switch itself, so a save says
/// whether its world spreads a group order's plans and a session resumes the host's value); 20
/// the unfinished sites placed from a worker's own plan row, which only their selection builds
/// (RTS-01-103); 21 the production-worker counters of the races above the engine's seven rows
/// (a faction of the race table, docs/spec/FACTION-01.md), which the engine's per-player record
/// has no room for); 22 the spell slot tag on an effect record (SPELL-01-46), so a lasting
/// spell's records are stopped at its end after a save and a load; 23 a map object as an effect
/// record's anchor (SPELL-01-51); 24 the coarse node graph when it was updated in place
/// (PATH-01-14: the figures' stored routes name its nodes); 25 the hunters' prey map (RTS-01-19),
/// so a hunter that had chosen its prey walks back to it after a load; 26 the chests' loot mark
/// repair on load (LOOT-01-10, rules174): a save from before 26 kept the source row's mark on a
/// looted chest, so `LootState::repair_loot_marks_before_26` clears the mark of a chest whose
/// store entry is empty; the image layout is unchanged; 27 "Formations fight on the way" and the
/// marches that fight (ours, FORMATION-01-11); 28 the info text's state, colours and flags
/// (UI-01-361) behind the version 9 section, which keeps its layout; 29 the spell table's
/// pending building hits (`SpellTable::building_hits`, SPELL-01-33), after the effect records
/// inside the spell state, so a siege hit in flight at a save lands after the load (SAVE-01-R9);
/// 30 the active bind point when a duplicate bind re-activated an earlier list entry
/// (`World::active_bind_points`, CAMPAIGN-01-13), written only when it differs from the list's
/// last entry; 31 ([`BIND_AND_FALL`]) the tick each player's dead avatar fell at
/// (CAMPAIGN-01-16c); from it on the hero block's `+0x5D` holds the human's active bind point as
/// the engine's does (CAMPAIGN-01-13). The reader gates each section by its number (version >= 28
/// for the info text, >= 30 for the active bind points, >= 31 for the falls), so version 27, 28,
/// 29 and 30 saves still load.
pub const VERSION: u16 = BIND_AND_FALL;

/// The version the falls came with: the last section of the image (31). The active bind points
/// are version 30 and the info text state is version 28; version 29 is the building hits inside
/// the spell state.
pub const BIND_AND_FALL: u16 = 31;

/// The script colours a save from before version 28 stands for (`kMnu_csWhite`, `kMnu_csYellow`).
const INFO_WHITE: u8 = 1;
const INFO_YELLOW: u8 = 30;
/// The bytes of the info text's version 28 state while no text waits.
#[cfg(test)]
const INFO_STATE_BYTES: usize = 1 + 1 + 8 + 4;

/// The version word of an image, `None` for a save without one (a retail save).
pub fn image_version(bytes: &[u8]) -> Option<u16> {
    Some(u16::from_le_bytes([*bytes.first()?, *bytes.get(1)?]))
}

/// A bound on every count in the image (a corrupt count must not allocate).
const MAX_ITEMS: usize = 1 << 20;
/// A bound on the seats' record (version 14): a long match's notes and memory, never a corrupt
/// length that allocates.
const MAX_SEATS_BYTES: u32 = 16 << 20;

fn bad(what: &str) -> SaveGameError {
    SaveGameError::Chunk(format!("world extras: {what}"))
}

#[derive(Default)]
struct Writer(Vec<u8>);

/// What a save records about the mods and the rules it was played under (round 47, second pass):
/// the mods in load order and the hash of the resolved [`sf_game::Rules`]. A default world (no
/// mods, default rules) records nothing, so a plain save stays byte-identical to its source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TuningRecord {
    /// The mods in load order.
    pub mods: Vec<String>,
    /// [`sf_game::Rules::hash`] at save time.
    pub rules_hash: u64,
    /// The mod set's stable hash (`sf_mod::ModSet::hash`, round 51): the mods' content, not only
    /// their ids. Empty on an image written before version 4.
    pub mods_hash: String,
    /// The allied-auras rule the game ran with (`Rules::allied_auras`, the AllyAuras mod's
    /// switch): a loaded game keeps it whatever the player's row says. False on an image written
    /// before version 7, so every older save runs the engine's owner-only rule.
    pub allied_auras: bool,
}

impl TuningRecord {
    /// A one-line warning when the world's rules differ from the save's (`None` when they match).
    pub fn mismatch(&self, world: &World) -> Option<String> {
        let hash_differs = !self.mods_hash.is_empty()
            && !world.mods_hash.is_empty()
            && self.mods_hash != world.mods_hash;
        if self.rules_hash == world.rules.hash() && self.mods == world.mods && !hash_differs {
            return None;
        }
        let saved = if self.mods.is_empty() {
            "no mods".to_string()
        } else {
            self.mods.join(", ")
        };
        let now = if world.mods.is_empty() {
            "no mods".to_string()
        } else {
            world.mods.join(", ")
        };
        let set = |hash: &str| {
            if hash.is_empty() {
                String::new()
            } else {
                format!(" (mod set {hash})")
            }
        };
        Some(format!(
            "the save was made with {saved}{s} (rules {r:016x}); this run uses {now}{n} (rules {h:016x})",
            s = set(&self.mods_hash),
            r = self.rules_hash,
            n = set(&world.mods_hash),
            h = world.rules.hash()
        ))
    }
}

fn put_str(w: &mut Writer, text: &str) {
    w.count(text.len());
    w.0.extend_from_slice(text.as_bytes());
}

fn get_str(r: &mut Reader<'_>) -> Result<String, SaveGameError> {
    let n = r.count()?;
    let bytes = r
        .bytes
        .get(r.at..r.at.checked_add(n).ok_or_else(|| bad("text length"))?)
        .ok_or_else(|| bad("text cut short"))?;
    r.at += n;
    String::from_utf8(bytes.to_vec()).map_err(|_| bad("a mod id is not text"))
}

/// The tuning a world would record, or `None` for the defaults.
pub fn tuning_of(world: &World) -> Option<TuningRecord> {
    if world.mods.is_empty() && world.rules.is_default() && world.mods_hash.is_empty() {
        return None;
    }
    Some(TuningRecord {
        mods: world.mods.clone(),
        rules_hash: world.rules.hash(),
        mods_hash: world.mods_hash.clone(),
        allied_auras: world.rules.allied_auras,
    })
}

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn count(&mut self, n: usize) {
        self.u32(u32::try_from(n).unwrap_or(u32::MAX));
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], SaveGameError> {
        let end = self.at.checked_add(N).ok_or_else(|| bad("offset"))?;
        let slice = self
            .bytes
            .get(self.at..end)
            .ok_or_else(|| bad("cut short"))?;
        self.at = end;
        slice.try_into().map_err(|_| bad("cut short"))
    }
    fn u8(&mut self) -> Result<u8, SaveGameError> {
        Ok(self.take::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16, SaveGameError> {
        Ok(u16::from_le_bytes(self.take()?))
    }
    fn i32(&mut self) -> Result<i32, SaveGameError> {
        Ok(i32::from_le_bytes(self.take()?))
    }
    fn u32(&mut self) -> Result<u32, SaveGameError> {
        Ok(u32::from_le_bytes(self.take()?))
    }
    fn u64(&mut self) -> Result<u64, SaveGameError> {
        Ok(u64::from_le_bytes(self.take()?))
    }
    /// A count, refused above the bound.
    fn count(&mut self) -> Result<usize, SaveGameError> {
        let n = self.u32()? as usize;
        if n > MAX_ITEMS {
            return Err(bad("a count is above the bound"));
        }
        Ok(n)
    }
}

fn put_job(w: &mut Writer, j: &JobRecord) {
    w.u16(j.id.0);
    w.u8(j.task);
    w.u16(j.flags);
    w.u8(j.pathing_mode);
    w.u8(j.target.kind);
    w.u16(j.target.index);
    w.u16(j.target.x);
    w.u16(j.target.y);
    w.u16(j.action_type);
    w.u16(j.action_sub);
    w.u8(j.walking_mode);
    w.u16(j.walk_to.0);
    w.u16(j.walk_to.1);
}

fn get_job(r: &mut Reader<'_>) -> Result<JobRecord, SaveGameError> {
    Ok(JobRecord {
        id: JobId(r.u16()?),
        task: r.u8()?,
        flags: r.u16()?,
        pathing_mode: r.u8()?,
        target: JobTarget {
            kind: r.u8()?,
            index: r.u16()?,
            x: r.u16()?,
            y: r.u16()?,
        },
        action_type: r.u16()?,
        action_sub: r.u16()?,
        walking_mode: r.u8()?,
        walk_to: (r.u16()?, r.u16()?),
    })
}

/// The formation section as images before chunk `0x0E` wrote it. Kept for the test that still
/// reads such an image; this build writes the section empty.
#[cfg(test)]
fn put_formation(w: &mut Writer, f: &Formation) {
    w.u16(f.id);
    w.u16(f.leader.0);
    w.u16(f.leader.1);
    w.u16(f.target.0);
    w.u16(f.target.1);
    w.u16(f.countdown);
    w.u16(f.fraction);
    w.u32(f.path.0);
    for b in [f.last_step, f.heading, f.flags, f.kind, f.mode] {
        w.u8(b);
    }
    w.count(f.history.len());
    for d in &f.history {
        w.u8(*d);
    }
    w.count(f.members.len());
    for (fig, m) in &f.members {
        w.u16(*fig);
        for v in [m.offset.0, m.offset.1, m.slot.0, m.slot.1] {
            w.u32(v as u32);
        }
        w.u8(u8::from(m.refresh));
    }
}

fn get_formation(r: &mut Reader<'_>) -> Result<Formation, SaveGameError> {
    let id = r.u16()?;
    let leader = (r.u16()?, r.u16()?);
    let target = (r.u16()?, r.u16()?);
    let countdown = r.u16()?;
    let fraction = r.u16()?;
    let path = PathCode(r.u32()?);
    let (last_step, heading, flags, kind, mode) = (r.u8()?, r.u8()?, r.u8()?, r.u8()?, r.u8()?);
    let mut history = std::collections::VecDeque::new();
    for _ in 0..r.count()? {
        history.push_back(r.u8()?);
    }
    let mut members = std::collections::BTreeMap::new();
    for _ in 0..r.count()? {
        let fig = r.u16()?;
        members.insert(
            fig,
            Member {
                offset: (r.i32()?, r.i32()?),
                slot: (r.i32()?, r.i32()?),
                refresh: r.u8()? != 0,
            },
        );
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
        // An image before the move to chunk 0x0E carries neither the unread word nor the quad
        // route: the old layout has no room for them.
        field_2a: 0,
        members,
        history,
        route: Vec::new(),
    })
}

/// The spell state a world holds (SAVE-01-R9): the spell table with its figure lists and the
/// effects in flight, the cooldowns, and the effect records.
#[derive(Default)]
struct SpellState {
    max_used: u16,
    slots: Vec<(u16, SpellSlot)>,
    lists: Vec<(u16, Vec<u16>)>,
    deliveries: Vec<Delivery>,
    raised: Vec<u16>,
    chains: Vec<(u16, Vec<u16>)>,
    recasts: Vec<(u16, RecastStamps)>,
    effects: Vec<(u32, VisualEffect)>,
    last_effect: u32,
    /// Version 29: the physical damage a spell's effect record carries onto a building
    /// (`SpellTable::building_hits`, SPELL-01-33), due at or after the save's tick.
    building_hits: Vec<BuildingHit>,
}

impl SpellState {
    fn is_empty(&self) -> bool {
        // The table's id counter and the effect number are state too: a world that cast once,
        // long ago, holds no slot but hands out the next slot above the one it gave (SAVE-01-T16).
        self.slots.is_empty()
            && self.deliveries.is_empty()
            && self.raised.is_empty()
            && self.chains.is_empty()
            && self.recasts.is_empty()
            && self.effects.is_empty()
            && self.building_hits.is_empty()
            && self.max_used == 0
            && self.last_effect == 0
    }
}

/// What the world's spells hold at this tick. A cooldown that has run out is the same as none, so
/// it is left out (a world that cast once long ago writes nothing). `avatar` is the figure a dump
/// leaves to the player database: what is on it, and its cooldowns and effects, stay out.
fn spell_state(world: &World, gone: &dyn Fn(u16) -> bool) -> SpellState {
    let table = &world.handlers.spell_table;
    let on_gone = |slot: &SpellSlot| slot.target.kind == 1 && gone(slot.target.figure);
    let slots: Vec<(u16, SpellSlot)> = table
        .iter()
        .filter(|(_, s)| !on_gone(s))
        .map(|(i, s)| {
            // A spell whose caster is gone goes on without one, as it does when the caster dies
            // (the engine's slot keeps no caster either then): no slot names a dropped figure.
            let mut s = s.clone();
            if s.source.kind == 1 && gone(s.source.figure) {
                s.source = SpellTarget::default();
            }
            (i, s)
        })
        .collect();
    let kept: BTreeSet<u16> = slots.iter().map(|(i, _)| *i).collect();
    let lists = table
        .figure_lists()
        .filter(|(figure, _)| !gone(*figure))
        .map(|(figure, list)| {
            (
                figure,
                list.iter().copied().filter(|s| kept.contains(s)).collect(),
            )
        })
        .filter(|(_, list): &(u16, Vec<u16>)| !list.is_empty())
        .collect();
    let deliveries = table
        .deliveries
        .iter()
        .filter(|d| d.target == 0 || !gone(d.target))
        .map(|d| {
            let mut d = *d;
            if d.source != 0 && gone(d.source) {
                d.source = 0;
            }
            d
        })
        .collect();
    let chains = table
        .chains
        .iter()
        .filter(|(slot, _)| kept.contains(slot))
        .map(|(slot, hit)| {
            (
                *slot,
                hit.iter()
                    .copied()
                    .filter(|h| !gone(*h))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    let tick = world.tick;
    // A stamp that has run out stays in the world (nothing prunes it; every reader compares its
    // tick), so a save carries it too: leaving it out made a reloaded world differ from the one
    // that never left (SAVE-01-T16). Every reader tests `until > tick`, so a stale stamp is none.
    let recasts = world
        .handlers
        .recasts
        .iter()
        .filter(|(caster, _)| !gone(**caster))
        .filter(|(_, stamps)| !stamps.spells.is_empty() || stamps.global > tick)
        .map(|(caster, stamps)| (*caster, stamps.clone()))
        .collect();
    let touches_gone = |at: EffectAt| matches!(at, EffectAt::Figure(f) if gone(f));
    let effects = world
        .visual_effects
        .iter()
        .filter(|(_, e)| !touches_gone(e.source) && !touches_gone(e.target))
        .map(|(k, e)| (k, *e))
        .collect();
    // A hit whose caster is gone lands on its building without one, as a delivery does.
    let building_hits = table
        .building_hits
        .iter()
        .map(|h| {
            let mut h = *h;
            if h.caster != 0 && gone(h.caster) {
                h.caster = 0;
            }
            h
        })
        .collect();
    SpellState {
        max_used: table.max_used(),
        slots,
        lists,
        deliveries,
        raised: table.raised.iter().copied().filter(|r| !gone(*r)).collect(),
        chains,
        recasts,
        effects,
        last_effect: world.visual_effects.last_number(),
        building_hits,
    }
}

fn put_spell_target(w: &mut Writer, t: &SpellTarget) {
    w.u8(t.kind);
    w.u16(t.figure);
    w.u16(t.x);
    w.u16(t.y);
}

fn get_spell_target(r: &mut Reader<'_>) -> Result<SpellTarget, SaveGameError> {
    Ok(SpellTarget {
        kind: r.u8()?,
        figure: r.u16()?,
        x: r.u16()?,
        y: r.u16()?,
    })
}

fn put_effect_at(w: &mut Writer, at: EffectAt) {
    match at {
        EffectAt::Nothing => w.u8(0),
        EffectAt::Figure(f) => {
            w.u8(1);
            w.u16(f);
        }
        EffectAt::Cell(c) => {
            w.u8(2);
            w.u16(c.x);
            w.u16(c.y);
        }
        // Version 23: a map object by its id (SPELL-01-51).
        EffectAt::Object(id) => {
            w.u8(3);
            w.u16(id);
        }
    }
}

fn get_effect_at(r: &mut Reader<'_>) -> Result<EffectAt, SaveGameError> {
    Ok(match r.u8()? {
        0 => EffectAt::Nothing,
        1 => EffectAt::Figure(r.u16()?),
        2 => EffectAt::Cell(Cell::new(r.u16()?, r.u16()?)),
        3 => EffectAt::Object(r.u16()?),
        _ => return Err(bad("an effect record's anchor kind")),
    })
}

fn put_u16_list(w: &mut Writer, list: &[u16]) {
    w.count(list.len());
    for v in list {
        w.u16(*v);
    }
}

fn get_u16_list(r: &mut Reader<'_>) -> Result<Vec<u16>, SaveGameError> {
    let mut out = Vec::new();
    for _ in 0..r.count()? {
        out.push(r.u16()?);
    }
    Ok(out)
}

fn put_spell_state(w: &mut Writer, s: &SpellState, version: u16) {
    w.u16(s.max_used);
    w.count(s.slots.len());
    for (index, slot) in &s.slots {
        w.u16(*index);
        w.u16(slot.to_do);
        w.u16(slot.spell);
        w.u16(slot.line);
        w.u16(slot.job);
        put_spell_target(w, &slot.source);
        put_spell_target(w, &slot.target);
        w.u8(slot.flags);
        w.count(slot.xdata.len());
        for (key, value) in &slot.xdata {
            w.u8(*key);
            w.u32(*value);
        }
    }
    w.count(s.lists.len());
    for (figure, list) in &s.lists {
        w.u16(*figure);
        put_u16_list(w, list);
    }
    w.count(s.deliveries.len());
    for d in &s.deliveries {
        w.u64(d.due);
        w.u16(d.source);
        w.u16(d.target);
        w.u16(d.at.x);
        w.u16(d.at.y);
        w.u16(d.spell);
        match d.payload {
            Payload::SubSpell(v) => {
                w.u8(0);
                w.u16(v);
            }
            Payload::Physical(v) => {
                w.u8(1);
                w.u16(v);
            }
        }
        w.u8(u8::from(d.direct));
        match d.follow_up {
            Some(v) => {
                w.u8(1);
                w.u16(v);
            }
            None => w.u8(0),
        }
        w.u8(u8::from(d.spell_damage));
    }
    put_u16_list(w, &s.raised);
    w.count(s.chains.len());
    for (slot, hit) in &s.chains {
        w.u16(*slot);
        put_u16_list(w, hit);
    }
    w.count(s.recasts.len());
    for (caster, stamps) in &s.recasts {
        w.u16(*caster);
        w.u64(stamps.global);
        w.count(stamps.spells.len());
        for (spell, until) in &stamps.spells {
            w.u16(*spell);
            w.u64(*until);
        }
    }
    w.u32(s.last_effect);
    w.count(s.effects.len());
    for (key, e) in &s.effects {
        w.u32(*key);
        w.u16(e.kind);
        w.u16(e.line);
        w.u16(e.spell);
        // Version 22: the slot tag (0 = no slot), so a lasting spell's records still end with it
        // after a save and a load (SPELL-01-46).
        w.u16(e.slot);
        put_effect_at(w, e.source);
        put_effect_at(w, e.target);
        w.u64(e.start);
        w.u32(e.length);
        match e.stopped {
            Some(at) => {
                w.u8(1);
                w.u64(at);
            }
            None => w.u8(0),
        }
    }
    if version >= 29 {
        w.count(s.building_hits.len());
        for h in &s.building_hits {
            w.u64(h.due);
            w.u16(h.caster);
            w.u16(h.building);
            w.u16(h.damage);
        }
    }
}

fn get_spell_state(r: &mut Reader<'_>, version: u16) -> Result<SpellState, SaveGameError> {
    let mut s = SpellState {
        max_used: r.u16()?,
        ..SpellState::default()
    };
    for _ in 0..r.count()? {
        let index = r.u16()?;
        let mut slot = SpellSlot {
            to_do: r.u16()?,
            spell: r.u16()?,
            line: r.u16()?,
            job: r.u16()?,
            source: get_spell_target(r)?,
            target: get_spell_target(r)?,
            flags: r.u8()?,
            ..SpellSlot::default()
        };
        for _ in 0..r.count()? {
            slot.xdata.insert(r.u8()?, r.u32()?);
        }
        s.slots.push((index, slot));
    }
    for _ in 0..r.count()? {
        let figure = r.u16()?;
        s.lists.push((figure, get_u16_list(r)?));
    }
    for _ in 0..r.count()? {
        let due = r.u64()?;
        let (source, target) = (r.u16()?, r.u16()?);
        let at = Cell::new(r.u16()?, r.u16()?);
        let spell = r.u16()?;
        let payload = match (r.u8()?, r.u16()?) {
            (0, v) => Payload::SubSpell(v),
            (1, v) => Payload::Physical(v),
            _ => return Err(bad("a delivery's payload kind")),
        };
        let direct = r.u8()? != 0;
        let follow_up = if r.u8()? != 0 { Some(r.u16()?) } else { None };
        let spell_damage = r.u8()? != 0;
        s.deliveries.push(Delivery {
            due,
            source,
            target,
            at,
            spell,
            payload,
            direct,
            follow_up,
            spell_damage,
        });
    }
    s.raised = get_u16_list(r)?;
    for _ in 0..r.count()? {
        let slot = r.u16()?;
        s.chains.push((slot, get_u16_list(r)?));
    }
    for _ in 0..r.count()? {
        let caster = r.u16()?;
        let mut stamps = RecastStamps {
            global: r.u64()?,
            ..RecastStamps::default()
        };
        for _ in 0..r.count()? {
            stamps.spells.insert(r.u16()?, r.u64()?);
        }
        s.recasts.push((caster, stamps));
    }
    s.last_effect = r.u32()?;
    for _ in 0..r.count()? {
        let key = r.u32()?;
        let (kind, line, spell) = (r.u16()?, r.u16()?, r.u16()?);
        // Version 22: the slot tag; an older image has none (0).
        let slot = if version >= 22 { r.u16()? } else { 0 };
        let (source, target) = (get_effect_at(r)?, get_effect_at(r)?);
        let (start, length) = (r.u64()?, r.u32()?);
        let stopped = if r.u8()? != 0 { Some(r.u64()?) } else { None };
        s.effects.push((
            key,
            VisualEffect {
                kind,
                line,
                spell,
                slot,
                source,
                target,
                start,
                length,
                stopped,
            },
        ));
    }
    if version >= 29 {
        for _ in 0..r.count()? {
            s.building_hits.push(BuildingHit {
                due: r.u64()?,
                caster: r.u16()?,
                building: r.u16()?,
                damage: r.u16()?,
            });
        }
    }
    Ok(s)
}

/// Put a saved spell state into the world. The slots a figure's list names exist in the table, the
/// effect records keep their numbers (a lasting spell's slot names its glow by number).
fn restore_spell_state(world: &mut World, s: SpellState) {
    let table = &mut world.handlers.spell_table;
    table.restore_slots(s.max_used, s.slots, s.lists);
    table.deliveries = s.deliveries;
    table.raised = s.raised.into_iter().collect();
    table.chains = s.chains.into_iter().collect();
    table.building_hits = s.building_hits;
    world.handlers.recasts = s.recasts.into_iter().collect();
    world.visual_effects.restore(s.effects, s.last_effect);
}

/// The image of the world's respawn requests, order queues and the tuning record; empty when the
/// world holds none of them and runs the shipped rules with no mods. The formations travel in the
/// engine's own chunk `0x0E` and the workers' x-data in the engine's resource-data chunk
/// (`rtssave::patch_xdata`): a copy here would change the bytes of an unchanged save.
pub fn capture(world: &World) -> Vec<u8> {
    capture_with(world, &[])
}

/// [`capture`] for a save that also carries a prologue game's created hero (PLAY-01-17): the
/// bytes are the application's own record of its `AvatarChoice` (versioned there); the image only
/// carries them, and a load hands them back ([`prologue_of_image`]). An empty record writes none.
pub fn capture_with(world: &World, prologue: &[u8]) -> Vec<u8> {
    image(world, false, &[], prologue, &[], &[], Skip::default())
}

/// [`capture_with`] for a save that also carries a running match's computer seats (SAVE-01-T19):
/// the bytes are the application's own record (`sf_ai::brain::save`), which this image only
/// carries; a load hands them back ([`seats_of_image`]). An empty record writes none, so a
/// campaign save and a save of a game with no computer seat stay byte-identical to their source.
pub fn capture_with_seats(world: &World, prologue: &[u8], seats: &[u8]) -> Vec<u8> {
    image(world, false, &[], prologue, seats, &[], Skip::default())
}

/// [`capture_with_seats`] for a save that also carries the player's control groups
/// (SAVE-01-T50): the application's own record, which this image only carries; a load hands it
/// back ([`groups_of_image`]). An empty record writes none.
/// `skip`: what the image leaves out because the source save's own chunks carry it ([`Skip`]).
pub(crate) fn capture_full(
    world: &World,
    prologue: &[u8],
    seats: &[u8],
    groups: &[u8],
    skip: Skip,
) -> Vec<u8> {
    image(world, false, &[], prologue, seats, groups, skip)
}

/// What an image leaves out because the chunks of the **retail** save the world came from say it
/// already: the next load reads the very bytes the original wrote, and an unchanged world then
/// writes its source file byte for byte.
///
/// What is left out is decided by the caller's explicit state (whether the running state was taken
/// over by `apply_rts` and still equals the source's), never inferred from the world being empty:
/// a world played on until every spell and effect ended is empty too.
#[derive(Clone, Copy, Default)]
pub(crate) struct Skip {
    /// The world's graph is the one the source's chunk `0x34` carries (PATH-01-14).
    pub tree: bool,
    /// Leave the falling buildings to the source's chunk `0x30` (SAVE-01-T60).
    pub leave_falling: bool,
    /// Leave the spells and effects to the source's chunks `0x17` and `0x0F` (SAVE-01-T60).
    pub leave_spells: bool,
    /// The source's engine chunks carry running state that an emitted image must override. When
    /// set, the world's spell state is written even when it is empty (its presence flag set, the
    /// empty table restoring over the source), so a save with no running state left cannot fall
    /// back to the source's spells, deliveries, building hits, effects or falling buildings.
    pub explicit_running: bool,
}

/// [`capture`] with the workers' x-data (`WorkerData`): the platform dump's image, because a map's
/// dump is built from the map and carries no per-figure x-data packet for the workers' chain.
pub fn capture_dump(world: &World) -> Vec<u8> {
    image(world, true, &[], &[], &[], &[], Skip::default())
}

/// [capture_dump] for a dump that leaves the figures in left out (the avatar, which goes to
/// the player database, and the figures that do not stay on the map, SAVE-01-R10). A dump also
/// leaves out whatever refers to a figure that is no longer in the world: a queue, a worker's
/// data, a rally flag, a spell on it, its cooldowns and effect records (SAVE-01-R9). The
/// formations' members are filtered by the dump's own writer (`platform::capture`).
pub fn capture_dump_without(world: &World, left: &[u16]) -> Vec<u8> {
    image(world, true, left, &[], &[], &[], Skip::default())
}

fn image(
    world: &World,
    dump: bool,
    left: &[u16],
    prologue: &[u8],
    seats: &[u8],
    groups: &[u8],
    skip: Skip,
) -> Vec<u8> {
    let with_workers = dump;
    let gone = |h: u16| {
        dump && (left.contains(&h) || world.figure(h).is_none_or(sf_game::Figure::is_free))
    };
    // The spell state is left out only when the caller says the source's engine chunks are still
    // the state (not taken over, or taken over and unchanged). When the world is authoritative
    // and the source carries running state, an empty state is written explicitly: the presence
    // flag with an empty table overrides the source chunks on the next load.
    let spells = if skip.leave_spells {
        None
    } else {
        let state = spell_state(world, &gone);
        (skip.explicit_running || !state.is_empty()).then_some(state)
    };
    let respawns = world.pending_respawns();
    let queues: Vec<(u16, &std::collections::VecDeque<JobRecord>)> = world
        .figures()
        .filter(|(i, f)| !f.order_queue.is_empty() && !gone(*i))
        .map(|(i, f)| (i, &f.order_queue))
        .collect();
    let workers = if with_workers {
        let mut workers = worker_xdata(world);
        workers.retain(|(index, _)| !gone(*index));
        workers
    } else {
        Vec::new()
    };
    let tuning = tuning_of(world);
    // The tip box is the player's screen, not the map: a map's dump leaves it out.
    let info_text =
        (!dump && world.info_text != sf_game::InfoText::default()).then(|| world.info_text.clone());
    let rally: Vec<(u16, u16)> = world
        .rts
        .rally_follow
        .iter()
        .filter(|(_, figure)| !gone(**figure))
        .map(|(m, f)| (*m, *f))
        .collect();
    // The state a save used to lose (version 10, SAVE-01-T16). Everything that names a figure
    // that a dump does not carry is left out, as the queues and the workers' x-data are.
    //
    // The healing-food fractions are **not** written any more: they live in the player record
    // (chunk `0x15` `+0xAB`, SAVE-01-58), and writing them twice made a retail save
    // that only got resaved grow a trailer (the engine chunks had state our image repeated). The
    // field stays in the format for an image from before that change, which `apply` still reads.
    let regen_food: Vec<(u16, [u32; 2])> = Vec::new();
    let foreign_bind: Vec<(u16, Vec<sf_game::BindPoint>)> = world
        .foreign_bind_points
        .iter()
        .map(|(p, list)| (*p, list.clone()))
        .collect();
    // The active bind points that differ from the list's last entry (version 30, CAMPAIGN-01-13):
    // a re-bind of an earlier stone makes it active without moving it in the list; retail saves
    // keep the last entry active and write nothing here.
    let active_bind: Vec<(u16, sf_game::BindPoint)> = world
        .active_bind_points
        .iter()
        .filter(|(p, active)| world.bind_points_of(**p).last() != Some(*active))
        .map(|(p, active)| (*p, *active))
        .collect();
    // The goto to take up again is the figure record's own previous job (+625, FIG-JOB-04), so
    // the trailer carries no second copy; `apply` still reads one from an older image.
    let continuing: Vec<(u16, JobRecord)> = Vec::new();
    let entry_claims: Vec<(u16, u16, u16, u16)> = world
        .rts
        .entry_claims
        .iter()
        .filter(|(_, figure)| !gone(**figure))
        .map(|((building, x, y), figure)| (*building, *x, *y, *figure))
        .collect();
    let backlog: Vec<(u16, Vec<u16>)> = world
        .rts
        .build_backlog
        .iter()
        .filter(|(worker, _)| !gone(**worker))
        .map(|(worker, list)| (*worker, list.iter().copied().collect()))
        .collect();
    let falling: Vec<(u16, u64)> = if skip.leave_falling {
        Vec::new()
    } else {
        world
            .rts
            .falling
            .iter()
            .map(|(building, due)| (*building, *due))
            .collect()
    };
    // The corpses' poses (ours, the falling and settling body): the figure record keeps no bit of
    // them, and a reloaded corpse that stood up again would differ from the one that never left.
    let corpse_poses: Vec<(u16, sf_game::CorpsePose)> = world
        .figures()
        .filter(|(i, f)| f.corpse.is_some() && !gone(*i))
        .filter_map(|(i, f)| f.corpse.map(|p| (i, p)))
        .collect();
    // The figures waiting for their plan (version 18, PERF-01-STAGGER-18), in queue order: a
    // save taken in the middle of a big group's order finishes as the run that never saved.
    let waiting: Vec<u16> = world
        .plan_queue()
        .into_iter()
        .filter(|slot| !gone(*slot))
        .collect();
    // The order-stagger switch (version 19, PERF-01-STAGGER-18, owner 11-24): whether this world
    // spreads a group order's start-of-walk plans over ticks.
    let order_stagger = world.order_stagger();
    // "Formations fight on the way" (version 27, FORMATION-01-11).
    let formation_fight = world.formation_fight();
    let dev_empty = world.rts.dev_fast_build.is_empty()
        && world.rts.dev_ignore_requirements.is_empty()
        && rally.is_empty();
    let seat_heroes = seat_heroes(world);
    // The worker-row sites (version 20, RTS-01-103). Buildings, not figures: a dump keeps all.
    let selection_sites: Vec<u16> = world.rts.selection_sites.iter().copied().collect();
    // The production-worker counters of the races the engine's seven-row block cannot hold
    // (version 21, FACTION-01): a faction's buildings produce like a shipped race's and the
    // counter sets a unit's extra production ticks, so a save must carry it.
    let faction_counters: Vec<(u16, u8, u8, u8)> = world
        .rts
        .production_workers
        .iter()
        .filter(|((_, race, _), n)| *race >= crate::rtssave::COUNTER_RACES as u8 && **n != 0)
        .map(|((player, race, category), n)| (*player, *race, *category, *n))
        .collect();
    // The coarse node graph (version 24, PATH-01-14): the world keeps it up to date in place,
    // so after a change of blocking its node numbers are not a load's fresh build's, and the
    // stored routes name them. A table a build would make again is not written.
    let built = sf_game::quad::QuadTree::build(&world.grid);
    let region_tree = (!skip.tree && world.quads != built).then_some((&world.quads, &built));
    // The hunters' prey map (version 25, RTS-01-19): a hunter that chose its prey before the save
    // walks back to it after the load, which its job target alone does not give (a hunter waiting
    // in its search has no job target). A dump leaves out an entry naming a figure it does not
    // carry, as the queues and the workers' x-data go. An entry the load re-derives from the
    // hunter's job target (`adopt_loaded_hunters`) is left out too, so a save whose prey the job
    // target already names stays byte-identical to its source.
    let hunts: Vec<(u16, u16)> = world
        .rts
        .hunts
        .iter()
        .filter(|(hunter, prey)| !gone(**hunter) && !gone(**prey))
        .filter(|(hunter, prey)| {
            !world.figure(**hunter).is_some_and(|f| {
                !f.is_free()
                    && sf_game::rts::hunters::jobs::ALL.contains(&f.job.id)
                    && f.job.target.kind == 1
                    && f.job.target.index == **prey
            })
        })
        .map(|(hunter, prey)| (*hunter, *prey))
        .collect();
    if dev_empty
        && region_tree.is_none()
        && respawns.is_empty()
        && queues.is_empty()
        && workers.is_empty()
        && tuning.is_none()
        && spells.is_none()
        && info_text.is_none()
        && regen_food.is_empty()
        && foreign_bind.is_empty()
        // The active bind points (version 30) and the falls (version 31, [`BIND_AND_FALL`]).
        && active_bind.is_empty()
        && world.avatar_fell().is_empty()
        && continuing.is_empty()
        && entry_claims.is_empty()
        && backlog.is_empty()
        && falling.is_empty()
        && corpse_poses.is_empty()
        && world.handlers.rolls.last_hit_roll() == 0
        && world.handlers.save_state().0.is_empty()
        && world.handlers.save_state().1.is_empty()
        && prologue.is_empty()
        // The tracked seats' fog and the loot the drop step had not landed (SAVE-01-T18).
        && world.visibility.seats().next().is_none()
        && !world.visibility.is_enabled()
        && world.loot.pending_drops().is_empty()
        && world.loot.loot_orders().next().is_none()
        && world.loot.opened_loot().is_empty()
        && !world.rts.fast_build
        && world.rts.fallen_count == 0
        && world.weather.slot == sf_game::weather::NO_SLOT
        // The computer seats' decision state (version 14, SAVE-01-T19).
        && seats.is_empty()
        // The computer seats' hero parts (version 15, SAVE-01-T26).
        && seat_heroes.is_empty()
        // The player's control groups (version 16, SAVE-01-T50).
        && groups.is_empty()
        // The posts of chasing player figures (version 17, O5-27).
        && world.hunt_origin.is_empty()
        // The figures waiting for their plan (version 18, PERF-01-STAGGER-18).
        && waiting.is_empty()
        // The order-stagger switch (version 19, PERF-01-STAGGER-18).
        && !order_stagger
        // "Formations fight on the way" (version 27, FORMATION-01-11).
        && !formation_fight
        // The worker-row sites (version 20, RTS-01-103).
        && selection_sites.is_empty()
        // A faction's production counters (version 21, FACTION-01).
        && faction_counters.is_empty()
        // The hunters' prey map (version 25, RTS-01-19).
        && hunts.is_empty()
        // A load seeds the controller's stream from the map's step (SAVE-01-T4); a world that has
        // not drawn from it since then writes nothing, so an unchanged save stays byte-identical.
        && world.loot.rng == sf_game::loot::loot_stream(world.tick as u16)
    {
        return Vec::new();
    }
    let mut w = Writer::default();
    w.u16(VERSION);
    w.count(respawns.len());
    for r in respawns {
        w.u16(r.player);
        w.u64(r.due);
        w.u8(u8::from(r.requested));
    }
    // The formation section: no counters and no formation. The formations travel in the engine's
    // chunk 0x0E now (FORMATION-01-02); the fields stay so the image's layout is unchanged, and
    // an image from this build always says "no formations".
    w.u16(0);
    w.u8(0);
    w.u8(0);
    w.count(0);
    w.count(queues.len());
    for (handle, queue) in queues {
        w.u16(handle);
        w.count(queue.len());
        for job in queue {
            put_job(&mut w, job);
        }
    }
    // The tuning record (version 2): the mods and the rules hash, or "the defaults".
    match &tuning {
        Some(record) => {
            w.u8(1);
            w.count(record.mods.len());
            for id in &record.mods {
                put_str(&mut w, id);
            }
            w.u64(record.rules_hash);
            // The mod-set hash (version 4): the mods' content, not only their ids.
            put_str(&mut w, &record.mods_hash);
            // The allied-auras rule (version 7): the game keeps it when the save is loaded.
            w.u8(u8::from(record.allied_auras));
        }
        None => w.u8(0),
    }
    // The workers' x-data the job records do not carry (version 3).
    w.count(workers.len());
    for (index, d) in &workers {
        w.u16(*index);
        w.u16(d.area.x);
        w.u16(d.area.y);
        w.u16(d.target);
        w.u16(d.work);
        w.u8(d.phase);
        w.u16(d.deliver_to);
        w.u16(d.ring);
        w.u8(d.plants);
        w.u8(d.repair_strokes);
    }
    // The developer switches (version 5): the players with fast build, then with requirements off.
    for set in [
        &world.rts.dev_fast_build,
        &world.rts.dev_ignore_requirements,
    ] {
        w.count(set.len());
        for player in set {
            w.u16(*player);
        }
    }
    // The rally flags on figures (version 6): monument object, then the figure.
    w.count(rally.len());
    for (monument, figure) in &rally {
        w.u16(*monument);
        w.u16(*figure);
    }
    // The spell state (version 8): the table, the cooldowns, the effect records. A present but
    // empty state overrides the source's chunks; absent (0) leaves them alone.
    match &spells {
        None => w.u8(0),
        Some(state) => {
            w.u8(1);
            put_spell_state(&mut w, state, VERSION);
        }
    }
    // The info text (version 9): what is up, its end, the queue.
    match &info_text {
        None => w.u8(0),
        Some(info) => {
            w.u8(1);
            // Its end as version 9 knew it: never for a text that stays.
            w.u64(if info.timed {
                info.shown_until
            } else {
                u64::MAX
            });
            w.u64(info.shown_until);
            put_str(&mut w, &info.shown.tag);
            put_str(&mut w, &info.shown.text);
            w.count(info.queue.len());
            for line in &info.queue {
                put_str(&mut w, &line.tag);
                put_str(&mut w, &line.text);
            }
        }
    }
    // The state a save lost (version 10, SAVE-01-T16).
    put_u32_map(&mut w, &regen_food);
    w.count(foreign_bind.len());
    for (player, list) in &foreign_bind {
        w.u16(*player);
        w.count(list.len());
        for p in list {
            w.u32(p.platform);
            w.u16(p.x);
            w.u16(p.y);
        }
    }
    w.count(continuing.len());
    for (figure, job) in &continuing {
        w.u16(*figure);
        put_job(&mut w, job);
    }
    w.count(entry_claims.len());
    for (building, x, y, figure) in &entry_claims {
        w.u16(*building);
        w.u16(*x);
        w.u16(*y);
        w.u16(*figure);
    }
    w.count(backlog.len());
    for (worker, list) in &backlog {
        w.u16(*worker);
        put_u16_list(&mut w, list);
    }
    w.count(falling.len());
    for (building, due) in &falling {
        w.u16(*building);
        w.u64(*due);
    }
    w.count(corpse_poses.len());
    for (figure, p) in &corpse_poses {
        w.u16(*figure);
        w.u8(p.fall);
        w.u16(p.roll as u16);
        w.u16(p.yaw as u16);
        w.u16(p.slide.0 as u16);
        w.u16(p.slide.1 as u16);
        w.u8(p.settle_ticks);
        w.u64(p.settle_from);
        w.u16(p.push.0 as u16);
        w.u16(p.push.1 as u16);
        w.u16(p.rest_cell.x);
        w.u16(p.rest_cell.y);
    }
    w.u16(world.handlers.rolls.last_hit_roll());
    w.u8(u8::from(world.rts.fast_build));
    w.u32(world.rts.fallen_count);
    w.u8(world.weather.slot);
    let (a, b, c) = world.loot.rng.words();
    for v in [a, b, c] {
        w.u16(v);
    }
    // The stagger resumes and the first-attack-cycle marks (SAVE-01-T16).
    let (resume, fresh_attack) = world.handlers.save_state();
    w.count(resume.len());
    for (figure, attacker) in resume {
        w.u16(*figure);
        w.u16(*attacker);
    }
    w.count(fresh_attack.len());
    for figure in fresh_attack {
        w.u16(*figure);
    }
    // The prologue's created hero (version 11, SAVE-01-T17): the application's record, verbatim.
    w.count(prologue.len());
    w.0.extend_from_slice(prologue);
    // The tracked seats' fog (version 12, SAVE-01-T18): the explored grid, its lit and decay
    // planes and the pending decay ticks. A save that kept only the dump's fog would restore a
    // map the player had not yet explored, and the world hash would differ from the one that
    // never left.
    w.u8(u8::from(world.visibility.is_enabled()));
    let fog_seats: Vec<(u16, &sf_game::fog::FogOfWar)> = world
        .visibility
        .seats()
        .filter_map(|s| world.visibility.seat(s).map(|f| (s, f)))
        .collect();
    w.count(fog_seats.len());
    for (seat, fog) in fog_seats {
        w.u16(seat);
        let bytes = fog.encode();
        w.count(bytes.len());
        w.0.extend_from_slice(&bytes);
    }
    // The loot the drop step had not landed yet, the loot orders in force and the open windows
    // (version 13, SAVE-01-T18): a save between a death and the corpse's drop would otherwise
    // reload without the corpse's loot at all.
    w.count(world.loot.pending_drops().len());
    for drop in world.loot.pending_drops() {
        w.u64(drop.due);
        w.u16(drop.corpse);
        w.u8(u8::from(drop.keep));
        w.count(drop.items.len());
        for item in &drop.items {
            w.u16(*item);
        }
    }
    let orders: Vec<(u16, u16)> = world.loot.loot_orders().collect();
    w.count(orders.len());
    for (looter, corpse) in orders {
        w.u16(looter);
        w.u16(corpse);
    }
    let opened = world.loot.opened_loot();
    w.count(opened.len());
    for (looter, corpse) in opened {
        w.u16(*looter);
        w.u16(*corpse);
    }
    // The computer seats' decision state (version 14, SAVE-01-T19): the application's record of
    // each seat's brain and memory, verbatim.
    w.u32(u32::try_from(seats.len()).unwrap_or(u32::MAX));
    w.0.extend_from_slice(seats);
    // The seats' hero parts (version 15, SAVE-01-T26): their rune boards, hero records, memorised
    // spells and worn items, which the player database holds for the human only.
    put_seat_heroes(&mut w, &seat_heroes);
    // The player's control groups (version 16, SAVE-01-T50): the application's record, verbatim.
    w.u32(u32::try_from(groups.len()).unwrap_or(u32::MAX));
    w.0.extend_from_slice(groups);
    // The posts of chasing player figures (version 17, O5-27), in slot order.
    w.count(world.hunt_origin.len());
    for (slot, cell) in &world.hunt_origin {
        w.u16(*slot);
        w.u16(cell.x);
        w.u16(cell.y);
    }
    // The figures waiting for their plan (version 18, PERF-01-STAGGER-18), in queue order.
    w.count(waiting.len());
    for slot in &waiting {
        w.u16(*slot);
    }
    // The order-stagger switch (version 19, PERF-01-STAGGER-18, owner 11-24).
    w.u8(u8::from(order_stagger));
    // The worker-row sites (version 20, RTS-01-103), in index order.
    w.count(selection_sites.len());
    for site in &selection_sites {
        w.u16(*site);
    }
    // A faction's production-worker counters (version 21, FACTION-01), by player, race and
    // category: only the races the engine's own block does not carry, only non-zero counts.
    w.count(faction_counters.len());
    for (player, race, category, n) in &faction_counters {
        w.u16(*player);
        w.u8(*race);
        w.u8(*category);
        w.u8(*n);
    }
    // The coarse node graph (version 24, PATH-01-14).
    regiontree::put(&mut w, region_tree);
    // The hunters' prey map (version 25, RTS-01-19), by hunter, in hunter order.
    w.count(hunts.len());
    for (hunter, prey) in &hunts {
        w.u16(*hunter);
        w.u16(*prey);
    }
    // "Formations fight on the way" (version 27, FORMATION-01-11), with the marches, by id.
    w.u8(u8::from(formation_fight));
    w.count(world.formation_assaults.len());
    for (id, a) in &world.formation_assaults {
        w.u16(*id);
        w.u16(a.stall);
        w.u16(a.deaf);
        w.u16(a.regroup);
        w.u8(u8::from(a.fought));
    }
    // The info text's state (version 28, UI-01-361): INFO_STATE_BYTES, then two per waiting text.
    let info = info_text.unwrap_or_default();
    w.u8(u8::from(info.timed));
    w.u8(info.shown.colour);
    w.u64(info.next_from);
    w.count(info.queue.len());
    for line in &info.queue {
        w.u8(line.colour);
        w.u8(u8::from(line.timed));
    }
    // The active bind points that are not the list's last entry (version 30, CAMPAIGN-01-13):
    // written after the version-27 formation and version-28 info text sections; version 29 is
    // inside the spell state. Version 31's falls follow them.
    w.count(active_bind.len());
    for (player, point) in &active_bind {
        w.u16(*player);
        w.u32(point.platform);
        w.u16(point.x);
        w.u16(point.y);
    }
    // The tick each player's dead avatar fell at (version 31, [`BIND_AND_FALL`]), by player.
    w.count(world.avatar_fell().len());
    for (player, tick) in world.avatar_fell() {
        w.u16(*player);
        w.u64(*tick);
    }
    w.0
}

/// Put a save's node graph over the one the load built from the cells. An image without one (an
/// older save, or a graph a build makes again) leaves the built one, whose node numbers are the
/// ones such a save's routes name.
fn restore_region_tree(
    world: &mut World,
    stored: Option<&regiontree::StoredTree>,
) -> Result<(), SaveGameError> {
    let Some(stored) = stored else {
        return Ok(());
    };
    // Built from the cells here: the graph the world holds may be a stored one already.
    let built = sf_game::quad::QuadTree::build(&world.grid);
    world.quads = stored
        .resolve(&built)
        .ok_or_else(|| bad("the node graph does not fit the map"))?;
    Ok(())
}

/// Whether the image carries a node graph (the version-24 trailer, PATH-01-14).
pub fn has_region_tree(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    parse_image(bytes)
        .ok()
        .is_some_and(|image| image.region_tree.is_some())
}

/// The node graph a save's chunk `0x34` carries (the engine's in-place table), for a map of
/// `side` cells; `None` when the table does not fit.
pub fn engine_tree(payload: &[u8], side: u16) -> Option<sf_game::quad::QuadTree> {
    let mut r = Reader {
        bytes: payload,
        at: 0,
    };
    let (nodes, free) = regiontree::get_table(&mut r).ok()?;
    sf_game::quad::QuadTree::from_nodes(nodes, free, side)
}

/// Put a save's own chunk `0x34` graph into the world (PATH-01-14): the engine writes its
/// in-place node table there, so a save without our image (a retail save, or one from before
/// version 24) still carries the numbers its figures' routes name. A table that does not fit the
/// loaded cells leaves the built graph and answers false.
pub fn restore_engine_tree(world: &mut World, payload: &[u8]) -> bool {
    let side = world.quads.node(0).map_or(0, |n| n.size);
    let Some(tree) = engine_tree(payload, side) else {
        return false;
    };
    world.quads = tree;
    true
}

/// A map of `u16 -> [u32; 2]` (the healing-food fractions).
fn put_u32_map(w: &mut Writer, map: &[(u16, [u32; 2])]) {
    w.count(map.len());
    for (key, [a, b]) in map {
        w.u16(*key);
        w.u32(*a);
        w.u32(*b);
    }
}

/// The workers whose x-data the load would not reconstruct from their job records alone, in
/// figure order: a cut half-way through a tree (`work`), a take ready (`phase`), a store to
/// deliver to, a farmer's ring, a forester's plant run, a builder's repair strokes, and a search
/// area that is not the figure's own cell. `adopt_loaded_workers` re-derives the rest.
fn worker_xdata(world: &World) -> Vec<(u16, WorkerData)> {
    world
        .rts
        .workers
        .iter()
        .filter(|(index, d)| !derived_by_load(world, **index, d))
        .map(|(index, d)| (*index, *d))
        .collect()
}

/// Whether a load re-derives this worker's data from the figure (then it needs no image entry
/// and no x-data packet key).
pub(crate) fn derived_by_load(world: &World, index: u16, d: &WorkerData) -> bool {
    if d.work != 0
        || d.phase != 0
        || d.deliver_to != 0
        || d.ring != 0
        || d.plants != 0
        || d.repair_strokes != 0
    {
        return false;
    }
    let Some(figure) = world.figure(index) else {
        return true;
    };
    if figure.job.target.kind == 3 {
        // A gatherer: the area is the object's cell (SAVE-01-T8's derive).
        world
            .rts
            .objects
            .resources
            .get(&figure.job.target.index)
            .is_none_or(|o| o.cell == d.area)
    } else {
        // A search with no object yet: the load searches around the figure's own cell.
        d.area == figure.cell && d.target == 0
    }
}

/// The loot the drop step had not landed, its orders and the open windows (version 13).
type LootLate = (
    Vec<sf_game::loot::PendingDrop>,
    Vec<(u16, u16)>,
    Vec<(u16, u16)>,
);

/// A computer seat's hero parts (version 15, SAVE-01-T26): what the player database carries for
/// the human (100) and cannot carry for a second player, because the engine and the retail corpus
/// only know the human's rows (21 corpus saves, every item and hero row names player 100). The
/// seats are OpenForce's own (SAVE-01-T19), so their parts ride here.
#[derive(Default)]
struct SeatHeroes {
    player: u16,
    /// The player's rune board, `None` when the seat has none.
    board: Option<sf_game::heroes::RuneBoard>,
    /// The hero records by hero slot (`0x95` bytes each, the database's layout).
    records: Vec<(u8, sf_game::heroes::HeroRecord)>,
    /// The memorised spells by character (0 the avatar, `k + 1` hero slot `k`).
    memory: Vec<(u8, [u16; sf_game::spellmemory::MEMORY_SLOTS])>,
    /// The worn item words by character.
    equipment: Vec<(u8, [u16; 16])>,
}

/// The hero parts of every player but the human, in player order: the seats the player database
/// has no rows for. Empty for a campaign game, so a campaign save stays byte-identical.
fn seat_heroes(world: &World) -> Vec<SeatHeroes> {
    let human = sf_game::avatar::HERO_OWNER;
    let mut players: std::collections::BTreeSet<u16> = std::collections::BTreeSet::new();
    players.extend(world.heroes.boards.keys().copied());
    players.extend(world.heroes.records.keys().map(|(p, _)| *p));
    players.extend(world.heroes.memory.keys().map(|(p, _)| *p));
    players.extend(world.heroes.equipment.keys().map(|(p, _)| *p));
    players
        .into_iter()
        .filter(|p| *p != human)
        .map(|player| SeatHeroes {
            player,
            board: world.heroes.boards.get(&player).copied(),
            records: world
                .heroes
                .records
                .iter()
                .filter(|((p, _), _)| *p == player)
                .map(|((_, slot), rec)| (*slot, rec.clone()))
                .collect(),
            memory: world
                .heroes
                .memory
                .iter()
                .filter(|((p, _), _)| *p == player)
                .map(|((_, ch), mem)| (*ch, *mem))
                .collect(),
            equipment: world
                .heroes
                .equipment
                .iter()
                .filter(|((p, _), _)| *p == player)
                .map(|((_, ch), worn)| (*ch, *worn))
                .collect(),
        })
        .collect()
}

fn put_seat_heroes(w: &mut Writer, seats: &[SeatHeroes]) {
    w.count(seats.len());
    for seat in seats {
        w.u16(seat.player);
        match &seat.board {
            None => w.u8(0),
            Some(board) => {
                w.u8(1);
                for item in board.heroes {
                    w.u16(item);
                }
                for item in board.workers {
                    w.u16(item);
                }
            }
        }
        w.count(seat.records.len());
        for (slot, record) in &seat.records {
            w.u8(*slot);
            w.0.extend_from_slice(&crate::herosave::encode_record(record));
        }
        w.count(seat.memory.len());
        for (character, memory) in &seat.memory {
            w.u8(*character);
            for item in memory {
                w.u16(*item);
            }
        }
        w.count(seat.equipment.len());
        for (character, worn) in &seat.equipment {
            w.u8(*character);
            for item in worn {
                w.u16(*item);
            }
        }
    }
}

fn get_seat_heroes(r: &mut Reader<'_>) -> Result<Vec<SeatHeroes>, SaveGameError> {
    use sf_game::heroes::HERO_SLOTS;
    let mut out = Vec::new();
    for _ in 0..r.count()? {
        let player = r.u16()?;
        let board = if r.u8()? != 0 {
            let mut board = sf_game::heroes::RuneBoard::default();
            for item in &mut board.heroes {
                *item = r.u16()?;
            }
            for item in &mut board.workers {
                *item = r.u16()?;
            }
            Some(board)
        } else {
            None
        };
        let mut records = Vec::new();
        for _ in 0..r.count()? {
            let slot = r.u8()?;
            if usize::from(slot) >= HERO_SLOTS {
                return Err(bad("a hero slot is past the board"));
            }
            let bytes = r.take::<{ crate::herosave::RECORD_BYTES }>()?;
            let record = crate::herosave::decode_record(&bytes)
                .ok_or_else(|| bad("a hero record does not read"))?;
            records.push((slot, record));
        }
        let mut memory = Vec::new();
        for _ in 0..r.count()? {
            let character = r.u8()?;
            let mut slots = [0u16; sf_game::spellmemory::MEMORY_SLOTS];
            for item in &mut slots {
                *item = r.u16()?;
            }
            memory.push((character, slots));
        }
        let mut equipment = Vec::new();
        for _ in 0..r.count()? {
            let character = r.u8()?;
            let mut worn = [0u16; 16];
            for item in &mut worn {
                *item = r.u16()?;
            }
            equipment.push((character, worn));
        }
        out.push(SeatHeroes {
            player,
            board,
            records,
            memory,
            equipment,
        });
    }
    Ok(out)
}

/// Put the seats' hero parts into the world (version 15): a board, the records, the memorised
/// spells and the worn items of every player but the human. A load has none of them yet, so this
/// only adds; an image from before version 15 leaves the world as it is.
fn apply_seat_heroes(world: &mut World, seats: Vec<SeatHeroes>) {
    for seat in seats {
        if let Some(board) = seat.board {
            world.heroes.boards.insert(seat.player, board);
        }
        for (slot, record) in seat.records {
            world.heroes.records.insert((seat.player, slot), record);
        }
        for (character, memory) in seat.memory {
            world.heroes.memory.insert((seat.player, character), memory);
        }
        for (character, worn) in seat.equipment {
            world
                .heroes
                .equipment
                .insert((seat.player, character), worn);
        }
    }
}

/// What one image holds, as [`parse_image`] reads it.
#[derive(Default)]
struct Image {
    /// The image's version word (1..=VERSION): the load's version steps read it.
    version: u16,
    respawns: Vec<PendingRespawn>,
    counters: (u16, u8, u8),
    /// The formations of an image written before the move to chunk `0x0E`; empty in every image
    /// this build writes.
    formations: Vec<Formation>,
    queues: Vec<(u16, std::collections::VecDeque<JobRecord>)>,
    tuning: Option<TuningRecord>,
    workers: Vec<(u16, WorkerData)>,
    dev_fast_build: Vec<u16>,
    dev_ignore_requirements: Vec<u16>,
    rally_follow: Vec<(u16, u16)>,
    spells: Option<SpellState>,
    info_text: Option<sf_game::InfoText>,
    // Version 10 (SAVE-01-T16).
    has_late: bool,
    regen_food: Vec<(u16, [u32; 2])>,
    foreign_bind_points: Vec<(u16, Vec<sf_game::BindPoint>)>,
    active_bind_points: Vec<(u16, sf_game::BindPoint)>,
    continuing_goto: Vec<(u16, JobRecord)>,
    entry_claims: Vec<(u16, u16, u16, u16)>,
    build_backlog: Vec<(u16, Vec<u16>)>,
    falling: Vec<(u16, u64)>,
    corpse_poses: Vec<(u16, sf_game::CorpsePose)>,
    last_hit_roll: u16,
    fast_build: bool,
    fallen_count: u32,
    weather_slot: u8,
    loot_rng: Option<(u16, u16, u16)>,
    stagger_resume: Vec<(u16, u16)>,
    fresh_attack: Vec<u16>,
    /// The prologue's created hero, the application's own record (version 11).
    prologue: Vec<u8>,
    /// The fog switch and the tracked seats' grids (version 12).
    visibility: Option<(bool, Vec<(u16, sf_game::fog::FogOfWar)>)>,
    /// Pending drops, loot orders and open loot windows (version 13).
    loot_late: Option<LootLate>,
    /// The computer seats' decision state, the application's own record (version 14).
    seats: Vec<u8>,
    /// The computer seats' hero parts (version 15, SAVE-01-T26).
    seat_heroes: Vec<SeatHeroes>,
    /// The player's control groups, the application's own record (version 16, SAVE-01-T50).
    groups: Vec<u8>,
    /// The posts of chasing player figures (version 17, O5-27).
    hunt_origin: Vec<(u16, u16, u16)>,
    /// The figures waiting for their plan (version 18, PERF-01-STAGGER-18), in queue order.
    plan_queue: Vec<u16>,
    /// Whether the world spreads a group order's plans over ticks (version 19,
    /// PERF-01-STAGGER-18, `Game.OrderStagger`).
    order_stagger: bool,
    /// The worker-row sites (version 20, RTS-01-103), in index order.
    selection_sites: Vec<u16>,
    /// The production-worker counters of the races above the engine's block (version 21,
    /// FACTION-01): `(player, race, category, count)`.
    faction_counters: Vec<(u16, u8, u8, u8)>,
    /// The coarse node graph, when the save carries one (version 24, PATH-01-14).
    region_tree: Option<regiontree::StoredTree>,
    /// The hunters' prey map (version 25, RTS-01-19): `(hunter, prey)` in hunter order.
    hunts: Vec<(u16, u16)>,
    /// "Formations fight on the way" and its marches (version 27, FORMATION-01-11).
    formation_fight: bool,
    assaults: Vec<(u16, sf_game::formation::assault::Assault)>,
    /// The tick each player's dead avatar fell at ([`BIND_AND_FALL`], CAMPAIGN-01-16c).
    avatar_fell: Vec<(u16, u64)>,
}

/// Keep the stored active map in step with the fallback (the last list entry) for every player:
/// the map is the one hashed field (`World::active_bind_points`), so a world loaded from a save
/// and the world that wrote it must store the same effective point (CAMPAIGN-01-13).
fn fill_active_bind_fallbacks(world: &mut World) {
    if let Some(last) = world.bind_points.last().copied() {
        world
            .active_bind_points
            .entry(sf_game::avatar::HERO_OWNER)
            .or_insert(last);
    }
    let foreign: Vec<(u16, sf_game::BindPoint)> = world
        .foreign_bind_points
        .iter()
        .filter_map(|(player, list)| list.last().copied().map(|last| (*player, last)))
        .collect();
    for (player, last) in foreign {
        world.active_bind_points.entry(player).or_insert(last);
    }
}

/// Put an image back into a world whose figures are loaded. An empty image changes nothing. The
/// tuning record the save carried is returned for the caller to compare (a warning, not a refusal).
pub fn apply(world: &mut World, bytes: &[u8]) -> Result<Option<TuningRecord>, SaveGameError> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let image = parse_image(bytes)?;
    restore_region_tree(world, image.region_tree.as_ref())?;
    // The entries give a tick of the fall for an older image; the image's own ticks replace it.
    world.set_pending_respawns(image.respawns);
    if image.version >= BIND_AND_FALL {
        world.set_avatar_fell(image.avatar_fell.into_iter().collect());
    }
    world.active_bind_points.extend(image.active_bind_points);
    world.rts.dev_fast_build = image.dev_fast_build.into_iter().collect();
    world.rts.dev_ignore_requirements = image.dev_ignore_requirements.into_iter().collect();
    world.rts.rally_follow = image.rally_follow.into_iter().collect();
    if let Some(spells) = image.spells {
        restore_spell_state(world, spells);
    }
    if let Some(info) = image.info_text {
        world.info_text = info;
    }
    // The formations of an image written before chunk 0x0E existed. An image from this build
    // carries none, and the world keeps what the engine's chunk restored: an empty section must
    // not wipe them.
    if !image.formations.is_empty() {
        for f in &image.formations {
            for fig in f.members.keys() {
                if let Some(figure) = world.figure_mut(*fig) {
                    figure.formation = f.id;
                }
            }
        }
        world.formations = Formations::restore(image.formations, image.counters);
    }
    for (handle, queue) in image.queues {
        if let Some(figure) = world.figure_mut(handle) {
            figure.order_queue = queue;
        }
    }
    // The saved x-data wins over what the derive from the job records filled in; a working
    // gatherer's object stays reserved, as `adopt_loaded_workers` marks it.
    for (index, data) in image.workers {
        let Some(figure) = world.figure(index) else {
            continue;
        };
        if figure.is_free() {
            continue;
        }
        let gathering = data.target != 0
            && figure.job.target.kind == 3
            && figure.job.target.index == data.target;
        if gathering && figure.job.task != 0 {
            world.rts.reserved.insert(data.target);
        }
        world.rts.workers.insert(index, data);
    }
    // The state a save used to lose (version 10, SAVE-01-T16). An image from before version 10
    // has none of it and leaves the world's own state.
    if image.has_late {
        // The food fractions moved into the player record (SAVE-01-58): an image
        // written by this build carries none, so the values the engine chunk set stay. An image
        // from before the move carries them and has the first word.
        if !image.regen_food.is_empty() {
            world.set_regen_food(image.regen_food.into_iter().collect());
        }
        world.foreign_bind_points = image.foreign_bind_points.into_iter().collect();
        fill_active_bind_fallbacks(world);
        for (figure, job) in image.continuing_goto {
            if let Some(f) = world.figure_mut(figure) {
                f.previous_job = JobRecord {
                    flags: job.flags & !sf_game::job::job_flags::MANUAL_JOB_CHANGE,
                    ..job
                };
            }
        }
        for (building, x, y, figure) in image.entry_claims {
            world.set_entry_claim(building, sf_game::Cell::new(x, y), figure);
        }
        for (worker, list) in image.build_backlog {
            world
                .rts
                .build_backlog
                .insert(worker, list.into_iter().collect());
        }
        world.rts.falling = image.falling.into_iter().collect();
        for (figure, pose) in image.corpse_poses {
            if let Some(f) = world.figure_mut(figure) {
                f.corpse = Some(pose);
            }
        }
        world.handlers.rolls.set_last_hit_roll(image.last_hit_roll);
        world.rts.fast_build = image.fast_build;
        world.rts.fallen_count = image.fallen_count;
        world.weather.slot = image.weather_slot;
        world.handlers.set_save_state(
            image.stagger_resume.into_iter().collect(),
            image.fresh_attack.into_iter().collect(),
        );
    }
    if let Some((a, b, c)) = image.loot_rng {
        world.loot.rng = sf_game::GameRng::from_words(a, b, c);
    }
    // The tracked seats' fog (version 12, SAVE-01-T18): the world comes back with the ground the
    // player had explored, not with the map's dump.
    if let Some((enabled, seats)) = image.visibility {
        if enabled {
            // The switch only; the grids below are the save's own.
            world.visibility.enable(&[], 0);
        }
        for (seat, fog) in seats {
            world.visibility.set_seat(seat, fog);
        }
    }
    // The loot the drop step had not landed yet (version 13, SAVE-01-T18).
    if let Some((drops, orders, opened)) = image.loot_late {
        world.loot.restore_pending_drops(drops);
        world.loot.restore_loot_orders(orders.into_iter().collect());
        world.loot.restore_opened_loot(opened);
    }
    // The seats' hero parts (version 15, SAVE-01-T26): their rune boards, hero records, memorised
    // spells and worn items.
    apply_seat_heroes(world, image.seat_heroes);
    // The chasing figures' posts (version 17): an older image has none.
    world.hunt_origin = image
        .hunt_origin
        .into_iter()
        .map(|(slot, x, y)| (slot, sf_game::Cell::new(x, y)))
        .collect();
    // The figures waiting for their plan (version 18, PERF-01-STAGGER-18): an older image has
    // none, and its figures plan where they always did. The switch itself (version 19) comes
    // back with them, so a save made while the option was on resumes it and its queue drains.
    world.set_plan_queue(image.plan_queue);
    world.set_order_stagger(image.order_stagger);
    // "Formations fight on the way" (version 27): an older image has none, and it is off.
    world.set_formation_fight(image.formation_fight);
    world.formation_assaults = image.assaults.into_iter().collect();
    // The worker-row sites (version 20): an older image has none.
    world.rts.selection_sites = image.selection_sites.into_iter().collect();
    // A faction's production counters (version 21, FACTION-01).
    for (player, race, category, n) in image.faction_counters {
        world
            .rts
            .production_workers
            .insert((player, race, category), n);
    }
    // The hunters' prey map (version 25, RTS-01-19): the save's entries win over what
    // `adopt_loaded_hunters` read from the job targets, and an older image has none.
    for (hunter, prey) in image.hunts {
        world.rts.hunts.insert(hunter, prey);
    }
    // The chests' loot marks (version 26, LOOT-01-10): an image from before 26 kept the source
    // row's mark on a looted chest, so only chests that still hold items or have no store entry
    // keep their mark; an empty store entry is treated as looted (the old data cannot tell it
    // from a chest whose roll gave nothing).
    if image.version < 26 {
        world.loot.repair_loot_marks_before_26();
    }
    Ok(image.tuning)
}
/// Put a save's healing-food fractions, foreign bind points and the RTS state the image carries
/// back: entry claims, build backlog, falling buildings, the fast-build mode and the fallen count
/// (SAVE-01-T16). [`apply`] does this too, but a *savegame* load has the app build the map's RTS
/// state after `load` (`World::init_rts` replaces it) and then apply the save's own RTS chunks
/// (`SaveSession::apply_rts`), so that path calls this again afterwards.
pub fn apply_rts_parts(world: &mut World, bytes: &[u8]) -> Result<(), SaveGameError> {
    if bytes.is_empty() {
        return Ok(());
    }
    let image = parse_image(bytes)?;
    // Again: applying the save's RTS chunks may have rebuilt the graph from the cells.
    restore_region_tree(world, image.region_tree.as_ref())?;
    if !image.has_late {
        return Ok(());
    }
    world.set_regen_food(image.regen_food.into_iter().collect());
    world.foreign_bind_points = image.foreign_bind_points.into_iter().collect();
    for (player, point) in image.active_bind_points {
        world.active_bind_points.insert(player, point);
    }
    fill_active_bind_fallbacks(world);
    world.adopt_entry_claims(
        image
            .entry_claims
            .into_iter()
            .map(|(building, x, y, figure)| ((building, x, y), figure))
            .collect(),
    );
    world.rts.build_backlog = image
        .build_backlog
        .into_iter()
        .map(|(worker, list)| (worker, list.into_iter().collect()))
        .collect();
    world.rts.falling = image.falling.into_iter().collect();
    world.rts.fast_build = image.fast_build;
    world.rts.fallen_count = image.fallen_count;
    world.rts.selection_sites = image.selection_sites.into_iter().collect();
    // A faction's production counters (version 21, FACTION-01).
    for (player, race, category, n) in image.faction_counters {
        world
            .rts
            .production_workers
            .insert((player, race, category), n);
    }
    // The hunters' prey map (version 25, RTS-01-19), as in [`apply`].
    for (hunter, prey) in image.hunts {
        world.rts.hunts.insert(hunter, prey);
    }
    Ok(())
}

/// The tuning a save recorded, read from its extras image alone: `None` when it recorded none (a
/// version-1 image or a default world). A malformed image is an error, which the caller reads as
/// "no record" (SAVE-01-T8: a broken trailer is named, not guessed at).
pub fn tuning_of_image(bytes: &[u8]) -> Result<Option<TuningRecord>, SaveGameError> {
    if bytes.is_empty() {
        return Ok(None);
    }
    Ok(parse_image(bytes)?.tuning)
}

/// The buildings an image says are inside their sink window (`falling`, SAVE-01-T16): the ids the
/// fall scheduled a teardown for. A caller reads it where the engine's own building table cannot
/// tell whether a building is gone or sinking (`rtssave`'s ground sweep, SAVE-01-T55). An empty
/// image, or one from before version 10, has none.
pub fn falling_of_image(bytes: &[u8]) -> Result<Vec<(u16, u64)>, SaveGameError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    Ok(parse_image(bytes)?.falling)
}

/// The inverse of [`capture`].
fn parse_image(bytes: &[u8]) -> Result<Image, SaveGameError> {
    let mut r = Reader { bytes, at: 0 };
    let version = r.u16()?;
    if !(1..=VERSION).contains(&version) {
        return Err(bad(&format!(
            "version {version}, this build reads 1..={VERSION}"
        )));
    }
    let mut respawns = Vec::new();
    for _ in 0..r.count()? {
        respawns.push(PendingRespawn {
            player: r.u16()?,
            due: r.u64()?,
            requested: r.u8()? != 0,
        });
    }
    let counters = (r.u16()?, r.u8()?, r.u8()?);
    let mut formations = Vec::new();
    for _ in 0..r.count()? {
        formations.push(get_formation(&mut r)?);
    }
    let mut queues = Vec::new();
    for _ in 0..r.count()? {
        let handle = r.u16()?;
        let mut queue = std::collections::VecDeque::new();
        for _ in 0..r.count()? {
            queue.push_back(get_job(&mut r)?);
        }
        queues.push((handle, queue));
    }
    // The tuning record (version 2; a version-1 image has none).
    let tuning = if version >= 2 && r.u8()? != 0 {
        let mut mods = Vec::new();
        for _ in 0..r.count()? {
            mods.push(get_str(&mut r)?);
        }
        let rules_hash = r.u64()?;
        // The mod-set hash (version 4; an older image has none).
        let mods_hash = if version >= 4 {
            get_str(&mut r)?
        } else {
            String::new()
        };
        // The allied-auras rule (version 7; an older image runs the engine's rule, off).
        let allied_auras = if version >= 7 { r.u8()? != 0 } else { false };
        Some(TuningRecord {
            mods,
            rules_hash,
            mods_hash,
            allied_auras,
        })
    } else {
        None
    };
    // The workers' x-data (version 3; a version-1 or -2 image has none).
    let mut workers = Vec::new();
    if version >= 3 {
        for _ in 0..r.count()? {
            let index = r.u16()?;
            let area = Cell::new(r.u16()?, r.u16()?);
            let target = r.u16()?;
            let work = r.u16()?;
            let phase = r.u8()?;
            let deliver_to = r.u16()?;
            let ring = r.u16()?;
            let plants = r.u8()?;
            let repair_strokes = r.u8()?;
            workers.push((
                index,
                WorkerData {
                    area,
                    target,
                    work,
                    phase,
                    deliver_to,
                    ring,
                    plants,
                    repair_strokes,
                },
            ));
        }
    }
    // The developer switches (version 5; an older image has none).
    let mut dev: [Vec<u16>; 2] = [Vec::new(), Vec::new()];
    if version >= 5 {
        for list in &mut dev {
            for _ in 0..r.count()? {
                list.push(r.u16()?);
            }
        }
    }
    // The rally flags on figures (version 6; an older image has none).
    let mut rally_follow = Vec::new();
    if version >= 6 {
        for _ in 0..r.count()? {
            rally_follow.push((r.u16()?, r.u16()?));
        }
    }
    // The spell state (version 8; an older image has none and a world keeps what it has).
    let spells = if version >= 8 && r.u8()? != 0 {
        Some(get_spell_state(&mut r, version)?)
    } else {
        None
    };
    // The info text (version 9; an older image has none and a world keeps what it has).
    let info_text = if version >= 9 && r.u8()? != 0 {
        let until = r.u64()?;
        let shown_until = r.u64()?;
        // Before version 28 only the newest text's end was kept, no colour: the texts that stay
        // are the tutorial's yellow ones (`GdsActions.lua`), the others are white.
        let line = |tag, text, timed| sf_game::InfoLine {
            tag,
            text,
            colour: if timed { INFO_WHITE } else { INFO_YELLOW },
            timed,
        };
        let (tag, text) = (get_str(&mut r)?, get_str(&mut r)?);
        let mut queue = Vec::new();
        for _ in 0..r.count()? {
            queue.push(line(get_str(&mut r)?, get_str(&mut r)?, true));
        }
        let stays = until == u64::MAX;
        if let Some(last) = queue.last_mut().filter(|_| stays) {
            *last = line(
                std::mem::take(&mut last.tag),
                std::mem::take(&mut last.text),
                false,
            );
        }
        let timed = !(stays && queue.is_empty());
        Some(sf_game::InfoText {
            shown: line(tag, text, timed),
            timed,
            shown_until,
            next_from: 0,
            queue,
        })
    } else {
        None
    };
    // The state a save used to lose (version 10, SAVE-01-T16): an older image has none of it and
    // leaves the world's own.
    let mut late = Image::default();
    if version >= 10 {
        late.has_late = true;
        for _ in 0..r.count()? {
            let player = r.u16()?;
            late.regen_food.push((player, [r.u32()?, r.u32()?]));
        }
        for _ in 0..r.count()? {
            let player = r.u16()?;
            let mut list = Vec::new();
            for _ in 0..r.count()? {
                list.push(sf_game::BindPoint {
                    platform: r.u32()?,
                    x: r.u16()?,
                    y: r.u16()?,
                });
            }
            late.foreign_bind_points.push((player, list));
        }
        for _ in 0..r.count()? {
            let figure = r.u16()?;
            late.continuing_goto.push((figure, get_job(&mut r)?));
        }
        for _ in 0..r.count()? {
            let building = r.u16()?;
            let (x, y, figure) = (r.u16()?, r.u16()?, r.u16()?);
            late.entry_claims.push((building, x, y, figure));
        }
        for _ in 0..r.count()? {
            let worker = r.u16()?;
            late.build_backlog.push((worker, get_u16_list(&mut r)?));
        }
        for _ in 0..r.count()? {
            let building = r.u16()?;
            late.falling.push((building, r.u64()?));
        }
        for _ in 0..r.count()? {
            let figure = r.u16()?;
            let fall = r.u8()?;
            let roll = r.u16()? as i16;
            let yaw = r.u16()? as i16;
            let slide = (r.u16()? as i16, r.u16()? as i16);
            let settle_ticks = r.u8()?;
            let settle_from = r.u64()?;
            let push = (r.u16()? as i16, r.u16()? as i16);
            let rest_cell = sf_game::Cell::new(r.u16()?, r.u16()?);
            late.corpse_poses.push((
                figure,
                sf_game::CorpsePose {
                    fall,
                    roll,
                    yaw,
                    slide,
                    settle_ticks,
                    settle_from,
                    push,
                    rest_cell,
                },
            ));
        }
        late.last_hit_roll = r.u16()?;
        late.fast_build = r.u8()? != 0;
        late.fallen_count = r.u32()?;
        late.weather_slot = r.u8()?;
        late.loot_rng = Some((r.u16()?, r.u16()?, r.u16()?));
        for _ in 0..r.count()? {
            let figure = r.u16()?;
            late.stagger_resume.push((figure, r.u16()?));
        }
        for _ in 0..r.count()? {
            late.fresh_attack.push(r.u16()?);
        }
    }
    // The prologue's created hero (version 11, SAVE-01-T17).
    let prologue = if version >= 11 {
        let n = r.count()?;
        let bytes = r
            .bytes
            .get(
                r.at..r
                    .at
                    .checked_add(n)
                    .ok_or_else(|| bad("prologue hero length"))?,
            )
            .ok_or_else(|| bad("the prologue hero is cut short"))?;
        r.at += n;
        bytes.to_vec()
    } else {
        Vec::new()
    };
    // The tracked seats' fog (version 12, SAVE-01-T18); an older image has none and keeps whatever
    // the load restored from the map's dump.
    let visibility = if version >= 12 {
        let enabled = r.u8()? != 0;
        let mut seats = Vec::new();
        for _ in 0..r.count()? {
            let seat = r.u16()?;
            let n = r.count()?;
            let bytes = r
                .bytes
                .get(r.at..r.at.checked_add(n).ok_or_else(|| bad("fog length"))?)
                .ok_or_else(|| bad("a seat's fog is cut short"))?;
            r.at += n;
            let fog = sf_game::fog::FogOfWar::decode(bytes)
                .ok_or_else(|| bad("a seat's fog does not decode"))?;
            seats.push((seat, fog));
        }
        Some((enabled, seats))
    } else {
        None
    };
    // The loot the drop step had not landed yet (version 13, SAVE-01-T18).
    let loot_late = if version >= 13 {
        let mut drops = Vec::new();
        for _ in 0..r.count()? {
            let due = r.u64()?;
            let corpse = r.u16()?;
            let keep = r.u8()? != 0;
            let mut items = Vec::new();
            for _ in 0..r.count()? {
                items.push(r.u16()?);
            }
            drops.push(sf_game::loot::PendingDrop {
                due,
                corpse,
                items,
                keep,
            });
        }
        let mut orders = Vec::new();
        for _ in 0..r.count()? {
            orders.push((r.u16()?, r.u16()?));
        }
        let mut opened = Vec::new();
        for _ in 0..r.count()? {
            opened.push((r.u16()?, r.u16()?));
        }
        Some((drops, orders, opened))
    } else {
        None
    };
    // The computer seats' decision state (version 14, SAVE-01-T19). An older image has none: the
    // loader's seats keep the empty brains they get today.
    let seats = if version >= 14 {
        let n = r.u32()?;
        if n > MAX_SEATS_BYTES {
            return Err(bad("the seats' record is above its bound"));
        }
        let n = n as usize;
        let bytes = r
            .bytes
            .get(r.at..r.at.checked_add(n).ok_or_else(|| bad("seats length"))?)
            .ok_or_else(|| bad("the seats' record is cut short"))?;
        r.at += n;
        bytes.to_vec()
    } else {
        Vec::new()
    };
    // The seats' hero parts (version 15, SAVE-01-T26). An older image has none: the load leaves
    // the world's own (empty) hero tables for them.
    let seat_heroes = if version >= 15 {
        get_seat_heroes(&mut r)?
    } else {
        Vec::new()
    };
    // The player's control groups (version 16, SAVE-01-T50). An older image has none: the groups
    // load empty.
    let groups = if version >= 16 {
        let n = r.u32()?;
        if n > MAX_SEATS_BYTES {
            return Err(bad("the control groups' record is above its bound"));
        }
        let n = n as usize;
        let bytes = r
            .bytes
            .get(r.at..r.at.checked_add(n).ok_or_else(|| bad("groups length"))?)
            .ok_or_else(|| bad("the control groups' record is cut short"))?;
        r.at += n;
        bytes.to_vec()
    } else {
        Vec::new()
    };
    // The chasing figures' posts (version 17, O5-27). An older image has none.
    let mut hunt_origin = Vec::new();
    if version >= 17 {
        for _ in 0..r.count()? {
            hunt_origin.push((r.u16()?, r.u16()?, r.u16()?));
        }
    }
    // The figures waiting for their plan (version 18, PERF-01-STAGGER-18). An older image has
    // none: its figures plan where they always did.
    let mut plan_queue = Vec::new();
    if version >= 18 {
        for _ in 0..r.count()? {
            plan_queue.push(r.u16()?);
        }
    }
    // The order-stagger switch (version 19, PERF-01-STAGGER-18). An older image reads off: the
    // engine's rule, which is what every world before the option ran.
    let order_stagger = if version >= 19 { r.u8()? != 0 } else { false };
    // The worker-row sites (version 20, RTS-01-103). An older image has none: every site is
    // topped up, as before.
    let mut selection_sites = Vec::new();
    if version >= 20 {
        for _ in 0..r.count()? {
            selection_sites.push(r.u16()?);
        }
    }
    // A faction's production counters (version 21, FACTION-01).
    let mut faction_counters = Vec::new();
    if version >= 21 {
        for _ in 0..r.count()? {
            faction_counters.push((r.u16()?, r.u8()?, r.u8()?, r.u8()?));
        }
    }
    // The coarse node graph (version 24, PATH-01-14). An older image has none.
    let region_tree = if version >= 24 {
        regiontree::get(&mut r)?
    } else {
        None
    };
    // The hunters' prey map (version 25, RTS-01-19).
    let mut hunts = Vec::new();
    if version >= 25 {
        for _ in 0..r.count()? {
            hunts.push((r.u16()?, r.u16()?));
        }
    }
    // "Formations fight on the way" (version 27, FORMATION-01-11).
    let mut formation_fight = false;
    let mut assaults = Vec::new();
    if version >= 27 {
        formation_fight = r.u8()? != 0;
        for _ in 0..r.count()? {
            let id = r.u16()?;
            assaults.push((
                id,
                sf_game::formation::assault::Assault {
                    stall: r.u16()?,
                    deaf: r.u16()?,
                    regroup: r.u16()?,
                    fought: r.u8()? != 0,
                },
            ));
        }
    }
    let mut info_text = info_text;
    if version >= 28 {
        let (timed, colour, next_from) = (r.u8()? != 0, r.u8()?, r.u64()?);
        let mut looks = Vec::new();
        for _ in 0..r.count()? {
            looks.push((r.u8()?, r.u8()? != 0));
        }
        if let Some(info) = info_text.as_mut() {
            info.timed = timed;
            info.shown.colour = colour;
            info.shown.timed = timed;
            info.next_from = next_from;
            for (line, (colour, timed)) in info.queue.iter_mut().zip(looks) {
                line.colour = colour;
                line.timed = timed;
            }
        }
    }
    // The active bind points that differ from the list's last entry (version 30): written after
    // the version-27 formation and version-28 info text sections; version 29 is inside the spell
    // state read earlier.
    let mut active_bind_points = Vec::new();
    if version >= 30 {
        for _ in 0..r.count()? {
            let player = r.u16()?;
            let point = sf_game::BindPoint {
                platform: r.u32()?,
                x: r.u16()?,
                y: r.u16()?,
            };
            active_bind_points.push((player, point));
        }
    }
    // The tick each dead avatar fell at (version 31, [`BIND_AND_FALL`]).
    let mut avatar_fell = Vec::new();
    if version >= BIND_AND_FALL {
        for _ in 0..r.count()? {
            avatar_fell.push((r.u16()?, r.u64()?));
        }
    }
    if r.at != bytes.len() {
        return Err(bad("bytes follow the image"));
    }
    let [dev_fast_build, dev_ignore_requirements] = dev;
    Ok(Image {
        version,
        respawns,
        counters,
        formations,
        queues,
        tuning,
        workers,
        dev_fast_build,
        dev_ignore_requirements,
        rally_follow,
        spells,
        info_text,
        prologue,
        visibility,
        loot_late,
        seats,
        seat_heroes,
        groups,
        hunt_origin,
        plan_queue,
        order_stagger,
        selection_sites,
        faction_counters,
        region_tree,
        hunts,
        formation_fight,
        assaults,
        avatar_fell,
        active_bind_points,
        ..late
    })
}

/// The prologue game's created hero a save carries (version 11, PLAY-01-17), as the application
/// wrote it: empty for a save without one and for an image from before version 11 (such a save
/// loads as it did - the campaign arrives with the prologue's own avatar).
pub fn prologue_of_image(bytes: &[u8]) -> Result<Vec<u8>, SaveGameError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    Ok(parse_image(bytes)?.prologue)
}

/// The computer seats' decision state a save carries (version 14, SAVE-01-T19), as the
/// application wrote it: empty for a save without one and for an image from before version 14
/// (such a save loads as it did - the loader's seats start with the empty brains it makes).
pub fn seats_of_image(bytes: &[u8]) -> Result<Vec<u8>, SaveGameError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    Ok(parse_image(bytes)?.seats)
}

/// The player's control groups a save carries (version 16, SAVE-01-T50), as the application wrote
/// them: empty for a save without any and for an image from before version 16 (such a save loads
/// with empty groups).
pub fn groups_of_image(bytes: &[u8]) -> Result<Vec<u8>, SaveGameError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    Ok(parse_image(bytes)?.groups)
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
    fn a_job_survives_the_image() {
        let job = JobRecord {
            id: JobId(7),
            task: 2,
            flags: 0x41,
            pathing_mode: 1,
            target: JobTarget {
                kind: 1,
                index: 9,
                x: 10,
                y: 11,
            },
            action_type: 10000,
            action_sub: 3,
            walking_mode: 2,
            walk_to: (40, 50),
        };
        let mut w = Writer::default();
        put_job(&mut w, &job);
        let mut r = Reader { bytes: &w.0, at: 0 };
        assert_eq!(get_job(&mut r).unwrap(), job);
        assert_eq!(r.at, w.0.len());
    }

    #[test]
    fn a_workers_xdata_survives_the_image() {
        let mut world = world_with(3);
        // Figure 2 is mid-cut on a tree and carries a store to deliver to; figure 3 searches
        // around its own cell, which the load derives again.
        let mid_cut = WorkerData {
            area: Cell::new(20, 20),
            target: 40,
            work: 750,
            phase: 1,
            deliver_to: 7,
            ring: 3,
            plants: 2,
            repair_strokes: 4,
        };
        world.rts.workers.insert(2, mid_cut);
        let own_cell = world.figure(3).unwrap().cell;
        world.rts.workers.insert(
            3,
            WorkerData {
                area: own_cell,
                ..WorkerData::default()
            },
        );
        let image = capture_dump(&world);
        assert!(!image.is_empty());
        let save_image = capture(&world);
        assert!(
            save_image.is_empty(),
            "the save path carries the workers' x-data in the engine's resource-data chunk"
        );
        let mut loaded = world_with(3);
        apply(&mut loaded, &image).unwrap();
        assert_eq!(loaded.rts.workers.get(&2), Some(&mid_cut));
        assert!(
            !loaded.rts.workers.contains_key(&3),
            "a worker the load re-derives costs no bytes"
        );
        assert_eq!(tuning_of_image(&image).unwrap(), None);
    }

    #[test]
    fn a_version_2_image_still_reads() {
        // The version before the workers' x-data: respawns, counters, formations and queues,
        // then the tuning record and nothing else.
        let mut w = Writer::default();
        w.u16(2);
        w.count(0);
        w.u16(0);
        w.u8(0);
        w.u8(0);
        w.count(0);
        w.count(0);
        w.u8(1);
        w.count(1);
        put_str(&mut w, "balance");
        w.u64(0x1234_5678);
        let mut world = world_with(1);
        let tuning = apply(&mut world, &w.0).unwrap().expect("the record");
        assert_eq!(tuning.mods, ["balance"]);
        assert_eq!(tuning.rules_hash, 0x1234_5678);
        assert_eq!(
            tuning.mods_hash, "",
            "an image before version 4 has no set hash"
        );
        assert!(world.rts.workers.is_empty());
    }

    /// LOOT-01-10 (rules174): an extras image written before version 26 leaves the old mark of a
    /// looted chest on the heap; the load clears it for an empty store entry only, keeping the
    /// marks of a chest with items and of one with no store entry.
    #[test]
    fn an_image_before_26_clears_the_mark_of_an_empty_chest_only() {
        let mut world = world_with(1);
        world.info_text.shown.text = "x".into();
        let mut image = capture(&world);
        assert!(!image.is_empty());
        assert_eq!(
            u16::from_le_bytes([image[0], image[1]]),
            VERSION,
            "this build writes the current image version"
        );
        // The same layout at the old version word (26 adds no section), without version 27's flag
        // and march count, neither version 28's info text state (no text waits) nor the
        // version 30/31 tails (the active bind points and the falls).
        image.truncate(image.len() - FALL_TAIL - 1 - 4 - INFO_STATE_BYTES);
        image[0] = 25;
        image[1] = 0;
        let mut loaded = world_with(1);
        loaded.loot.set_chest_items(1, vec![5]);
        loaded.loot.empty_chest(2);
        loaded.loot.set_chest_items(3, Vec::new());
        for chest in [1u16, 2, 3, 4] {
            loaded.loot.restore_chest_mark(chest, true);
        }
        apply(&mut loaded, &image).unwrap();
        assert!(loaded.loot.chest_marked(1), "it holds items");
        assert!(!loaded.loot.chest_marked(2), "emptied by a take");
        assert!(
            !loaded.loot.chest_marked(3),
            "empty entry treated as looted"
        );
        assert!(loaded.loot.chest_marked(4), "never opened, no store entry");
    }

    /// The two empty counts versions 30 and 31 put at an image's end: the active bind points and
    /// the falls.
    const FALL_TAIL: usize = 4 + 4;

    /// CAMPAIGN-01-16c: the tick a dead avatar fell at rides in the image, so the wait in the
    /// bindstone counts from the death after a load too; an older image keeps the tick taken from the
    /// respawn entry.
    #[test]
    fn the_tick_of_the_fall_survives_the_image_and_an_older_one_guesses_it() {
        let mut world = world_with(1);
        world.tick = 700;
        world.set_pending_respawns(vec![PendingRespawn {
            player: 1,
            due: 700,
            requested: true,
        }]);
        world.set_avatar_fell([(1, 130)].into());
        let image = capture(&world);
        let mut loaded = world_with(1);
        loaded.tick = 700;
        apply(&mut loaded, &image).unwrap();
        assert_eq!(loaded.avatar_fell(), &[(1, 130)].into());
        assert_eq!(capture(&loaded), image, "the image is stable");
        // Version 27 ended before the section: a count, the entry of ten bytes, a count.
        let mut old = image;
        old.truncate(old.len() - INFO_STATE_BYTES - FALL_TAIL - 10);
        old[..2].copy_from_slice(&27u16.to_le_bytes());
        let mut earlier = world_with(1);
        earlier.tick = 700;
        apply(&mut earlier, &old).unwrap();
        assert_eq!(earlier.avatar_fell(), &[(1, 700)].into());
        // The avatar that lies dead with no entry yet makes an image too.
        world.set_pending_respawns(Vec::new());
        world.set_avatar_fell([(1, 130)].into());
        assert!(!capture(&world).is_empty());
    }

    /// An avatar that fell at tick 130 and whose death screen was closed at 300, by its stone.
    fn fallen_by_a_stone() -> World {
        let mut world = World::new(
            sf_game::MapGrid::flat(64),
            sf_game::JobTable::from_millis(&[]),
        );
        world.platform = 63;
        let stone = sf_game::rts::Monument::placed(&sf_game::rts::objects::SpecialObject {
            id: 8,
            kind: 0x301,
            cell: Cell::new(20, 20),
            angle: 0,
            capacity: 0,
        });
        world.rts.monuments.insert(8, stone);
        let avatar = world.spawn_figure(0, Cell::new(18, 20), 1).unwrap();
        world.figure_mut(avatar).unwrap().job.task = sf_game::figure::KIND_AVATAR;
        world.bind_at_start(1, Cell::new(20, 20));
        while world.tick < 130 {
            world.step(&mut sf_game::GridPlanner);
        }
        world.deal_damage(0, avatar, 0x7FFF);
        while world.tick < 300 {
            world.step(&mut sf_game::GridPlanner);
        }
        assert!(world.request_respawn(1));
        world
    }

    /// The tick the avatar of player 1 stands again.
    fn stands_at(mut world: World) -> u64 {
        for _ in 0..3_000 {
            world.step(&mut sf_game::GridPlanner);
            if !world.take_respawned().is_empty() {
                return world.tick;
            }
        }
        panic!("the avatar never came out");
    }

    /// CAMPAIGN-01-16c: a save and a load between the death and the rebirth change nothing about
    /// when the bindstone lets the avatar out. An image from before the section counts from the
    /// closed screen, as such a save always did.
    #[test]
    fn a_load_while_the_avatar_is_dead_keeps_the_tick_of_the_rebirth() {
        let image = capture(&fallen_by_a_stone());
        let loaded = |image: &[u8]| {
            let mut world = fallen_by_a_stone();
            world.set_pending_respawns(Vec::new());
            world.set_avatar_fell(Default::default());
            apply(&mut world, image).unwrap();
            world
        };
        let straight = stands_at(fallen_by_a_stone());
        assert_eq!(stands_at(loaded(&image)), straight);
        // An image from before the falls tail (version 30) counts from the closed screen, as such a
        // save always did: drop the version-31 falls block (count + one entry) and set version 30.
        let mut old = image;
        old.truncate(old.len() - 4 - 10);
        old[..2].copy_from_slice(&30u16.to_le_bytes());
        assert!(stands_at(loaded(&old)) > straight);
    }

    /// CAMPAIGN-01-13: the other players' active bind points ride in the image; the human's is
    /// the hero block's.
    #[test]
    fn the_other_players_active_bind_points_survive_the_image() {
        let (a, b) = (Cell::new(5, 6), Cell::new(20, 21));
        let mut world = world_with(1);
        world.activate_bind_point_for(1, sf_game::BindPoint::at(63, a));
        assert!(capture(&world).is_empty(), "the human's alone adds no byte");
        world.activate_bind_point_for(2, sf_game::BindPoint::at(63, a));
        world.activate_bind_point_for(2, sf_game::BindPoint::at(63, b));
        world.activate_bind_point_for(2, sf_game::BindPoint::at(63, a));
        let image = capture(&world);
        let mut loaded = world_with(1);
        apply(&mut loaded, &image).unwrap();
        assert_eq!(
            loaded.active_bind_point_for(2),
            Some(sf_game::BindPoint::at(63, a)),
            "not the list's last entry"
        );
        assert_eq!(loaded.bind_points_of(2).len(), 2);
        assert_eq!(loaded.active_bind_point_for(1), None);
    }

    #[test]
    fn a_cut_image_is_refused() {
        let mut w = Writer::default();
        w.u16(VERSION);
        w.u32(3);
        let mut world = sf_game::World::new(
            sf_game::MapGrid::flat(16),
            sf_game::JobTable::from_millis(&[]),
        );
        assert!(apply(&mut world, &w.0).is_err());
        let mut huge = Writer::default();
        huge.u16(VERSION);
        huge.u32(u32::MAX);
        assert!(apply(&mut world, &huge.0).is_err());
    }

    /// SAVE-01-T50: the control groups ride in the image (version 16) and come back verbatim; a
    /// version-15 image has none, and an image with only groups is no empty image.
    #[test]
    fn the_control_groups_survive_the_image_and_older_images_have_none() {
        let world = world_with(2);
        let groups = vec![1u8, 2, 0, 5, 0, 6, 0];
        let image = capture_full(&world, &[], &[], &groups, Skip::default());
        assert!(!image.is_empty(), "groups alone make an image");
        assert_eq!(groups_of_image(&image).unwrap(), groups);
        assert!(capture_full(&world, &[], &[], &[], Skip::default()).is_empty());
        // The same image as version 15 wrote it: no groups record at the end, and none of the
        // records the later versions put after it (the hunt posts' and the plan queue's counts,
        // then the order-stagger switch, the worker-row sites' count and the faction counters').
        let mut old = image.clone();
        old.truncate(
            old.len()
                - INFO_STATE_BYTES
                - FALL_TAIL
                - 1
                - 4
                - 4
                - groups.len()
                - 4
                - 4
                - 1
                - 4
                - 4
                - 1
                - 4,
        );
        old[..2].copy_from_slice(&15u16.to_le_bytes());
        assert!(groups_of_image(&old).unwrap().is_empty());
        let mut cut = image;
        cut.truncate(cut.len() - 1);
        assert!(groups_of_image(&cut).is_err(), "a cut record is refused");
    }

    /// O5-27: the posts of chasing player figures ride in the image (version 17), come back
    /// verbatim, an image alone with them is no empty image, and a version-16 image has none.
    #[test]
    fn the_hunt_posts_survive_the_image_and_older_images_have_none() {
        let mut world = world_with(2);
        world.hunt_origin.insert(2, sf_game::Cell::new(20, 21));
        let image = capture_full(&world, &[], &[], &[], Skip::default());
        assert!(!image.is_empty(), "a post alone makes an image");
        let mut loaded = world_with(2);
        apply(&mut loaded, &image).unwrap();
        assert_eq!(loaded.hunt_origin, world.hunt_origin);
        // A version-16 image: the same bytes without the trailing record (the hunt post) and
        // without the versions after it (the plan queue's count, the order-stagger switch, the\n        // worker-row sites and the faction counters).
        let mut old = image.clone();
        old.truncate(
            old.len() - INFO_STATE_BYTES - FALL_TAIL - 1 - 4 - 4 - 6 - 4 - 1 - 4 - 4 - 1 - 4,
        );
        old[..2].copy_from_slice(&16u16.to_le_bytes());
        let mut other = world_with(2);
        other.hunt_origin.insert(1, sf_game::Cell::new(1, 1));
        apply(&mut other, &old).unwrap();
        assert!(other.hunt_origin.is_empty());
        let mut cut = image;
        cut.truncate(cut.len() - 1);
        assert!(apply(&mut loaded, &cut).is_err(), "a cut record is refused");
    }

    /// RTS-01-19: the hunters' prey map rides in the image (version 25), comes back, an image
    /// with only a prey entry is no empty image, a version-24 image has none, and a dump drops
    /// an entry that names a figure it does not carry.
    #[test]
    fn the_hunters_prey_map_survives_the_image_and_older_images_have_none() {
        let mut world = world_with(3);
        assert!(capture(&world).is_empty(), "nothing to write yet");
        world.rts.hunts.insert(2, 3);
        let image = capture(&world);
        assert!(!image.is_empty(), "a prey entry alone makes an image");
        let mut loaded = world_with(3);
        apply(&mut loaded, &image).unwrap();
        assert_eq!(loaded.rts.hunts, world.rts.hunts);
        // Version 24 stopped after the coarse node graph: the same bytes without the prey count
        // and its one entry.
        let mut old = image.clone();
        old.truncate(old.len() - INFO_STATE_BYTES - FALL_TAIL - 1 - 4 - 4 - 4);
        old[..2].copy_from_slice(&24u16.to_le_bytes());
        let mut other = world_with(3);
        other.rts.hunts.insert(1, 2);
        apply(&mut other, &old).unwrap();
        assert_eq!(
            other.rts.hunts.get(&1),
            Some(&2),
            "an older image has no prey entries and leaves what the load derived"
        );
        // A cut record is refused.
        let mut cut = image.clone();
        cut.truncate(cut.len() - 1);
        assert!(apply(&mut loaded, &cut).is_err());
        // A dump does not carry an entry naming a figure it leaves behind.
        let dump = capture_dump_without(&world, &[3]);
        assert!(dump.is_empty(), "the entry named a dropped prey");
        let kept = capture_dump(&world);
        let mut restored = world_with(3);
        apply(&mut restored, &kept).unwrap();
        assert_eq!(restored.rts.hunts, world.rts.hunts);
    }

    fn world_with(figures: u16) -> sf_game::World {
        let mut world = sf_game::World::new(
            sf_game::MapGrid::flat(48),
            sf_game::JobTable::from_millis(&[(JobId::GOTO, 790)]),
        );
        for i in 1..=figures {
            let cell = sf_game::Cell::new(8 + i, 8);
            let figure = sf_game::Figure {
                owner: 1,
                cell,
                destination: cell,
                ..sf_game::Figure::default()
            };
            world.insert(i, figure);
        }
        world
    }

    /// The respawn request and the order queue survive the image. The formations do not: they
    /// travel in the engine's chunk `0x0E` (FORMATION-01-02), so the image writes the section
    /// empty and a load leaves the world's formations alone (the chunk restored them before the
    /// image is applied).
    #[test]
    fn respawns_and_queues_survive_the_image() {
        let mut world = world_with(3);
        world.set_pending_respawns(vec![PendingRespawn {
            player: 1,
            due: 4242,
            requested: true,
        }]);
        // A formation that the image must not carry (its home is chunk 0x0E now).
        assert!(world.toggle_formation(&[1, 2, 3], 2));
        let queued = JobRecord {
            id: JobId::GOTO,
            walk_to: (30, 31),
            walking_mode: 1,
            ..JobRecord::default()
        };
        let second = JobRecord {
            walk_to: (33, 20),
            ..queued
        };
        let figure = world.figure_mut(2).unwrap();
        figure.order_queue.push_back(queued);
        figure.order_queue.push_back(second);

        let image = capture(&world);
        assert!(!image.is_empty());
        let mut loaded = world_with(3);
        apply(&mut loaded, &image).unwrap();
        assert_eq!(loaded.pending_respawns(), world.pending_respawns());
        assert!(
            loaded.formations.is_empty(),
            "the formation section is written empty"
        );
        let queue: Vec<_> = loaded
            .figure(2)
            .unwrap()
            .order_queue
            .iter()
            .copied()
            .collect();
        assert_eq!(queue, vec![queued, second]);
        assert_eq!(capture(&loaded), image, "the image is stable");
    }

    /// An image written before the move to chunk `0x0E` still carries its formations in the
    /// section, and a load restores them and each member's figure field (the version-1 layout).
    #[test]
    fn an_old_images_formations_still_restore() {
        let mut world = world_with(3);
        assert!(world.toggle_formation(&[1, 2, 3], 2));
        let f = world.formations.iter().next().unwrap().clone();
        let mut w = Writer::default();
        w.u16(1);
        w.count(0);
        let (last_id, pace, table) = world.formations.counters();
        w.u16(last_id);
        w.u8(pace);
        w.u8(table);
        w.count(1);
        put_formation(&mut w, &f);
        w.count(0);

        let mut loaded = world_with(3);
        apply(&mut loaded, &w.0).unwrap();
        let g = loaded.formations.iter().next().expect("the old record");
        assert_eq!(
            (g.id, g.kind, g.flags, &g.history),
            (f.id, f.kind, f.flags, &f.history)
        );
        assert_eq!(g.members, f.members);
        assert_eq!(g.field_2a, 0, "the old layout has no +0x2A word");
        assert!(g.route.is_empty(), "the old layout has no quad route");
        for i in 1..=3 {
            assert_eq!(loaded.figure(i).unwrap().formation, f.id, "figure {i}");
        }
    }

    #[test]
    fn the_dev_switches_survive_the_image_and_an_older_image_has_none() {
        let mut world = world_with(2);
        world.rts.dev_fast_build.insert(1);
        world.rts.dev_ignore_requirements.insert(1);
        world.rts.dev_ignore_requirements.insert(3);
        let image = capture(&world);
        assert!(!image.is_empty(), "the switches alone write an image");
        let mut loaded = world_with(2);
        apply(&mut loaded, &image).unwrap();
        assert_eq!(loaded.rts.dev_fast_build, world.rts.dev_fast_build);
        assert_eq!(
            loaded.rts.dev_ignore_requirements,
            world.rts.dev_ignore_requirements
        );
        assert_eq!(capture(&loaded), image, "the image is stable");
        // Turned off again, a world is back to no image (a plain save stays byte-identical).
        loaded.rts.dev_fast_build.clear();
        loaded.rts.dev_ignore_requirements.clear();
        assert!(capture(&loaded).is_empty());
    }

    /// The allied-auras rule rides in the tuning record (version 7): a save made with the row on
    /// keeps it, and a save from an older image (or with the rule off) reads as off.
    #[test]
    fn the_allied_auras_rule_rides_in_the_tuning_record() {
        let mut world = world_with(1);
        world.rules.allied_auras = true;
        let image = capture(&world);
        assert!(!image.is_empty(), "the rule alone writes a record");
        let record = tuning_of_image(&image).unwrap().expect("the record");
        assert!(record.allied_auras);
        assert_eq!(record.rules_hash, world.rules.hash());
        let mut loaded = world_with(1);
        let read = apply(&mut loaded, &image).unwrap().expect("the record");
        assert!(read.allied_auras);
        // The rule is off: the same world writes no image at all (the shipped rules).
        world.rules.allied_auras = false;
        assert!(capture(&world).is_empty());
        // An image from before version 7 has no bit and reads off.
        let mut w = Writer::default();
        w.u16(6);
        w.count(0);
        w.u16(0);
        w.u8(0);
        w.u8(0);
        w.count(0);
        w.count(0);
        w.u8(1);
        w.count(1);
        put_str(&mut w, "balance");
        w.u64(0x1234_5678);
        put_str(&mut w, "");
        w.count(0);
        w.count(0);
        w.count(0);
        w.count(0);
        let record = tuning_of_image(&w.0).unwrap().expect("the record");
        assert!(!record.allied_auras, "an older save runs the engine's rule");
    }

    #[test]
    fn a_fighting_march_rides_in_the_image() {
        let mut world = world_with(1);
        assert!(capture(&world).is_empty(), "off adds no byte");
        world.set_formation_fight(true);
        let march = sf_game::formation::assault::Assault {
            stall: 7,
            deaf: 3,
            regroup: 9,
            fought: true,
        };
        world.formation_assaults.insert(4, march);
        let image = capture(&world);
        let mut loaded = world_with(1);
        apply(&mut loaded, &image).unwrap();
        assert!(loaded.formation_fight());
        assert_eq!(loaded.formation_assaults, world.formation_assaults);
        world.set_formation_fight(false);
        assert!(capture(&world).is_empty());
    }

    /// The order-stagger switch rides in the image (version 19, PERF-01-STAGGER-18, owner 11-24):
    /// a save made with the option on says so (its queue drains under it), a world with the
    /// option off writes no image from the switch alone, and a version-18 image reads off - the
    /// engine's rule, which every world before the option ran.
    #[test]
    fn the_order_stagger_switch_rides_in_the_image() {
        let mut world = world_with(1);
        assert!(capture(&world).is_empty(), "off adds no byte");
        world.set_order_stagger(true);
        let image = capture(&world);
        assert!(!image.is_empty(), "the switch alone makes an image");
        let mut loaded = world_with(1);
        apply(&mut loaded, &image).unwrap();
        assert!(loaded.order_stagger());
        // An image from before version 19 has no switch and reads off.
        let mut old = image;
        old.truncate(old.len() - INFO_STATE_BYTES - FALL_TAIL - 1 - 4 - 1 - 4 - 4 - 1 - 4);
        old[..2].copy_from_slice(&18u16.to_le_bytes());
        let mut earlier = world_with(1);
        apply(&mut earlier, &old).unwrap();
        assert!(!earlier.order_stagger());
        // Off again: no image (a plain save stays byte-identical).
        world.set_order_stagger(false);
        assert!(capture(&world).is_empty());
    }

    /// RTS-01-103: the sites placed from a worker's row ride in the image (version 20), also in
    /// a left map's dump, and a version-19 image has none.
    #[test]
    fn the_worker_row_sites_survive_the_image_and_a_dump() {
        let mut world = world_with(1);
        world.keep_site_to_selection(3);
        let image = capture(&world);
        assert!(!image.is_empty(), "a worker-row site alone makes an image");
        for bytes in [image.clone(), capture_dump_without(&world, &[])] {
            let mut loaded = world_with(1);
            apply(&mut loaded, &bytes).unwrap();
            assert_eq!(loaded.rts.selection_sites, world.rts.selection_sites);
            loaded.rts.selection_sites.clear();
            apply_rts_parts(&mut loaded, &bytes).unwrap();
            assert_eq!(loaded.rts.selection_sites, world.rts.selection_sites);
        }
        // The version-19 image of the same world: without the count and the one index, and\n        // without the faction counters' count after it.
        let mut old = image;
        old.truncate(old.len() - INFO_STATE_BYTES - FALL_TAIL - 1 - 4 - 4 - 2 - 4 - 1 - 4);
        old[..2].copy_from_slice(&19u16.to_le_bytes());
        let mut earlier = world_with(1);
        apply(&mut earlier, &old).unwrap();
        assert!(earlier.rts.selection_sites.is_empty());
    }

    /// FACTION-01: a faction's production-worker counters live above the engine's seven rows and
    /// ride the image (version 21). A version-20 image still reads and leaves them empty.
    #[test]
    fn a_factions_production_counters_ride_the_image() {
        let mut world = world_with(2);
        world.rts.production_workers.insert((1, 7, 0), 3);
        world.rts.production_workers.insert((1, 7, 2), 1);
        // The engine's own rows are the RTS chunk's, not the image's.
        world.rts.production_workers.insert((1, 1, 0), 4);
        let image = capture(&world);
        assert_eq!(u16::from_le_bytes([image[0], image[1]]), VERSION);
        let mut loaded = world_with(2);
        apply(&mut loaded, &image).unwrap();
        assert_eq!(loaded.rts.production_workers.get(&(1, 7, 0)), Some(&3));
        assert_eq!(loaded.rts.production_workers.get(&(1, 7, 2)), Some(&1));
        assert_eq!(
            loaded.rts.production_workers.get(&(1, 1, 0)),
            None,
            "the engine's rows come from the RTS chunk"
        );
        // Version 20 wrote no faction block: drop it (a 4-byte count and two 5-byte entries)
        // and set the version back.
        let mut old = image
            [..image.len() - INFO_STATE_BYTES - FALL_TAIL - 1 - 4 - 4 - 2 * 5 - 1 - 4]
            .to_vec();
        old[0..2].copy_from_slice(&20u16.to_le_bytes());
        let mut earlier = world_with(2);
        apply(&mut earlier, &old).unwrap();
        assert!(!earlier.rts.production_workers.contains_key(&(1, 7, 0)));
    }

    /// PATH-01-14: a graph updated in place has its own node numbers, and the stored routes
    /// name them, so the image carries the table; an older image leaves the load's built one.
    #[test]
    fn the_node_graph_updated_in_place_survives_the_image() {
        use sf_game::map::cell_flags as cf;
        // A map side is a power of two (`world_with`'s 48 is not).
        let flat = || {
            sf_game::World::new(
                sf_game::MapGrid::flat(64),
                sf_game::JobTable::from_millis(&[]),
            )
        };
        let mut world = flat();
        assert!(capture(&world).is_empty(), "a built graph costs no byte");
        // Two placements of 36 cells (a 32-cell block stays one leaf round fewer blocked cells
        // than its side), the lower-left one first: a build splits the upper-right quadrant
        // first, so the table updated in place numbers its nodes another way.
        for (lo, hi) in [
            (Cell::new(5, 5), Cell::new(10, 10)),
            (Cell::new(50, 50), Cell::new(55, 55)),
        ] {
            for y in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    let at = Cell::new(x, y);
                    let state = world.grid.cell(at).copied().unwrap();
                    world
                        .grid
                        .set_dynamic(at, state.flags | cf::BLOCKED, 0, state.path_bits);
                }
            }
            world.blocking_changed(lo, hi);
        }
        let built = sf_game::quad::QuadTree::build(&world.grid);
        assert_ne!(world.quads, built, "the update keeps its own numbering");
        let image = capture(&world);
        // The load: the cells, a built graph, then the image.
        let mut loaded = flat();
        loaded.grid = world.grid.clone();
        loaded.rebuild_quads();
        apply(&mut loaded, &image).unwrap();
        assert_eq!(loaded.quads, world.quads);
        assert_eq!(capture(&loaded), image, "the image is stable");
        // A cut graph is refused, not half read.
        for cut in 1..40 {
            let mut other = flat();
            other.grid = world.grid.clone();
            other.rebuild_quads();
            assert!(
                apply(&mut other, &image[..image.len() - cut]).is_err(),
                "cut {cut}"
            );
        }
        // Over other cells the stored graph does not fit.
        let mut other = flat();
        assert!(apply(&mut other, &image).is_err());
        // A version-23 image ends before the flag: the built graph stays.
        loaded.rebuild_quads();
        let plain = capture(&loaded);
        assert!(plain.is_empty(), "a rebuilt graph is a build's");
        let mut world23 = flat();
        world23.rts.rally_follow.insert(7, 2);
        let mut old = capture(&world23);
        // The flag, and the prey map's count of version 25.
        old.truncate(old.len() - INFO_STATE_BYTES - FALL_TAIL - 1 - 4 - 1 - 4);
        old[..2].copy_from_slice(&23u16.to_le_bytes());
        let mut earlier = flat();
        let before = earlier.quads.clone();
        apply(&mut earlier, &old).unwrap();
        assert_eq!(earlier.quads, before);
        assert_eq!(earlier.rts.rally_follow.get(&7), Some(&2));
    }

    #[test]
    fn a_rally_flag_on_a_figure_survives_the_image() {
        let mut world = world_with(2);
        world.rts.rally_follow.insert(7, 2);
        world.rts.rally_follow.insert(9, 1);
        let image = capture(&world);
        assert!(!image.is_empty(), "a rally flag alone writes an image");
        let mut loaded = world_with(2);
        apply(&mut loaded, &image).unwrap();
        assert_eq!(loaded.rts.rally_follow, world.rts.rally_follow);
        assert_eq!(capture(&loaded), image, "the image is stable");
        loaded.rts.rally_follow.clear();
        assert!(capture(&loaded).is_empty());
    }

    /// The spell state (version 8): slots with their data, lists, flights, cooldowns and effect
    /// records survive the image under their numbers; an expired cooldown costs no byte; the dump
    /// of a map leaves out what is on the avatar; a version-7 image still reads and changes nothing.
    #[test]
    fn the_spell_state_survives_the_image() {
        let mut world = world_with(3);
        world.tick = 500;
        let mut slot = SpellSlot {
            index: 2,
            to_do: 40,
            spell: 7,
            line: 18,
            job: 5,
            source: SpellTarget::figure(1),
            target: SpellTarget::figure(2),
            flags: 3,
            ..SpellSlot::default()
        };
        slot.xdata.insert(0x05, 12);
        slot.xdata.insert(0x06, 4);
        let on_avatar = SpellSlot {
            index: 9,
            target: SpellTarget::figure(3),
            ..slot.clone()
        };
        world.handlers.spell_table.restore_slots(
            9,
            vec![(2, slot.clone()), (9, on_avatar)],
            vec![(2, vec![2]), (3, vec![9])],
        );
        world.handlers.spell_table.deliveries.push(Delivery {
            due: 520,
            source: 1,
            target: 2,
            at: Cell::new(9, 9),
            spell: 7,
            payload: Payload::Physical(30),
            direct: true,
            follow_up: Some(4),
            spell_damage: false,
        });
        // A raised corpse that is still a figure, and a stale entry of a slot nothing holds
        // (SAVE-01-R16: a dump names no figure that is not in the world).
        world.handlers.spell_table.raised.insert(2);
        world.handlers.spell_table.raised.insert(11);
        world.handlers.spell_table.chains.insert(2, vec![1, 2]);
        // Pending building hits (version 29, SPELL-01-33): one with a live caster and one whose
        // caster is gone (the hit lands without a caster, as a delivery does).
        world.handlers.spell_table.building_hits.push(BuildingHit {
            due: 530,
            caster: 1,
            building: 4,
            damage: 25,
        });
        world.handlers.spell_table.building_hits.push(BuildingHit {
            due: 540,
            caster: 11,
            building: 4,
            damage: 10,
        });
        let mut stamps = RecastStamps::default();
        stamps.spells.insert(7, 900);
        stamps.spells.insert(8, 100); // run out at tick 500: left out
        stamps.global = 520;
        world.handlers.recasts.insert(1, stamps);
        let glow = world.add_visual_effect(
            sf_game::effects::kind::SPELL_CAST,
            0,
            EffectAt::Figure(1),
            EffectAt::Figure(2),
            200,
        );
        world.add_visual_effect(1, 0, EffectAt::Nothing, EffectAt::Figure(3), 50);

        let image = capture_dump_without(&world, &[3]);
        let mut back = world_with(3);
        apply(&mut back, &image).unwrap();
        let table = &back.handlers.spell_table;
        assert_eq!(
            table.len(),
            1,
            "the slot on the avatar stays out of the dump"
        );
        assert_eq!(table.get(2), Some(&slot));
        assert_eq!(table.on_figure(2), &[2]);
        assert!(table.on_figure(3).is_empty());
        assert_eq!(table.deliveries.len(), 1);
        assert_eq!(table.deliveries[0].follow_up, Some(4));
        assert!(table.raised.contains(&2));
        assert!(!table.raised.contains(&11), "no figure holds slot 11");
        assert_eq!(table.chains.get(&2), Some(&vec![1, 2]));
        assert_eq!(
            table.building_hits,
            vec![
                BuildingHit {
                    due: 530,
                    caster: 1,
                    building: 4,
                    damage: 25
                },
                BuildingHit {
                    due: 540,
                    caster: 0,
                    building: 4,
                    damage: 10
                }
            ]
        );
        let kept = back.handlers.recasts.get(&1).unwrap();
        // Both stamps are kept, the expired one (100) too: nothing in the world prunes a stamp,
        // every reader compares its tick, and a save that dropped it made the reloaded world
        // differ from the one that never left (SAVE-01-T16 changed this from "an expired stamp is
        // left out"). An expired stamp reads as none either way.
        assert_eq!(kept.spells.len(), 2);
        assert_eq!(kept.spells.get(&7), Some(&900));
        assert_eq!(kept.spells.get(&8), Some(&100));
        assert_eq!(kept.global, 520);
        assert_eq!(
            back.visual_effects.len(),
            1,
            "the avatar's record stays out"
        );
        assert!(back.visual_effects.iter().any(|(k, _)| k == glow));
        assert_eq!(back.visual_effects.last_number(), 2);
        // The same world as a save keeps the avatar's slot too, and its image is stable.
        let save = capture(&world);
        let mut full = world_with(3);
        apply(&mut full, &save).unwrap();
        assert_eq!(full.handlers.spell_table.len(), 2);
        assert_eq!(full.handlers.spell_table.building_hits.len(), 2);
        assert_eq!(capture(&full), save, "the image is stable");
        // A world with no spell state adds nothing: no image at all.
        assert!(capture(&world_with(3)).is_empty());
        // A version-7 image ends before the spell flag and leaves a world's spells alone.
        let mut old = Writer::default();
        old.u16(7);
        old.count(0);
        old.u16(0);
        old.u8(0);
        old.u8(0);
        old.count(0);
        old.count(0);
        old.u8(0);
        old.count(0);
        old.count(0);
        old.count(0);
        old.count(0);
        let mut world = world_with(3);
        world
            .handlers
            .spell_table
            .restore_slots(1, vec![(1, slot)], vec![]);
        apply(&mut world, &old.0).unwrap();
        assert_eq!(world.handlers.spell_table.len(), 1);
    }

    #[test]
    fn a_world_without_any_writes_no_image() {
        assert!(capture(&world_with(2)).is_empty());
    }

    /// SAVE-01-T60: a present-but-empty spell state overrides the source's engine chunks. An
    /// empty world still writes no image by itself, but when the source carries running state
    /// (`explicit_running`) the presence flag (1) with an empty table is written and clears what
    /// a load had taken over before.
    #[test]
    fn a_present_but_empty_spell_state_overrides_the_source_chunks() {
        let mut loaded = world_with(2);
        loaded.handlers.spell_table.restore_slots(
            1,
            vec![(
                1,
                SpellSlot {
                    spell: 7,
                    line: 18,
                    job: 5,
                    target: SpellTarget::figure(1),
                    ..SpellSlot::default()
                },
            )],
            vec![(1, vec![1])],
        );
        loaded.add_visual_effect(
            sf_game::effects::kind::SPELL_CAST,
            7,
            EffectAt::Figure(1),
            EffectAt::Figure(2),
            100,
        );
        let empty = world_with(2);
        assert!(
            capture(&empty).is_empty(),
            "no running state writes no image"
        );
        let explicit = capture_full(
            &empty,
            &[],
            &[],
            &[],
            Skip {
                explicit_running: true,
                ..Skip::default()
            },
        );
        assert!(
            !explicit.is_empty(),
            "an explicit empty spell state is an image"
        );
        apply(&mut loaded, &explicit).unwrap();
        assert!(loaded.handlers.spell_table.is_empty());
        assert!(loaded.handlers.spell_table.deliveries.is_empty());
        assert!(loaded.handlers.spell_table.building_hits.is_empty());
        assert!(loaded.visual_effects.is_empty());
        assert!(loaded.handlers.recasts.is_empty());
    }

    /// SPELL-01-46: an effect record's **slot tag** (the engine's field 0x11) rides the image
    /// (version 22), so a lasting spell's record still ends with the spell after a reload. An image
    /// written before version 22 carries no tag and reads 0 (no slot).
    #[test]
    fn the_slot_tag_survives_a_save_round_trip() {
        let mut world = world_with(3);
        world.tick = 500;
        let slot = SpellSlot {
            spell: 7,
            line: 18,
            job: 5,
            source: SpellTarget::figure(1),
            target: SpellTarget::cell(Cell::new(9, 9)),
            ..SpellSlot::default()
        };
        world
            .handlers
            .spell_table
            .restore_slots(2, vec![(2, slot)], vec![]);
        let (key, _) = world.spawner_effect(2, 3, 400).expect("a position");
        let image = capture(&world);
        let mut back = world_with(3);
        // A load restores the clock chunk's step (lib.rs, the clock chunk read) before it applies
        // the extras image, so the reloaded world runs on the saved tick, not on tick 0.
        back.tick = 500;
        apply(&mut back, &image).unwrap();
        assert_eq!(
            back.visual_effects
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, r)| r.slot),
            Some(2),
            "the tag reloads"
        );
        // And the reloaded record still ends with its spell.
        back.end_spell(2);
        assert_eq!(
            back.visual_effects
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, r)| r.stopped),
            Some(Some(500)),
            "the spell's end stops the record it spawned before the save"
        );
        // The record as version 21 wrote it: no tag word, so the reader takes the source's kind
        // byte next and the record reads slot 0.
        let mut w = Writer::default();
        w.u16(0); // max_used
        w.count(0); // slots
        w.count(0); // figure lists
        w.count(0); // deliveries
        w.count(0); // raised
        w.count(0); // chains
        w.count(0); // recasts
        w.u32(0); // last_effect
        w.count(1); // one effect record
        w.u32(7);
        w.u16(3);
        w.u16(18);
        w.u16(7);
        put_effect_at(&mut w, EffectAt::Nothing);
        put_effect_at(&mut w, EffectAt::Cell(Cell::new(9, 9)));
        w.u64(500);
        w.u32(400);
        w.u8(0);
        let mut r = Reader { bytes: &w.0, at: 0 };
        let old = get_spell_state(&mut r, 21).expect("a version-21 spell state");
        assert_eq!(old.effects.len(), 1);
        assert_eq!(old.effects[0].1.slot, 0, "an older image has no tag");
        assert_eq!(old.effects[0].1.spell, 7);
        assert_eq!(old.effects[0].1.length, 400);
    }

    /// Version 23: a record anchored on a map object comes back with the object's id.
    #[test]
    fn a_map_object_anchor_round_trips() {
        for at in [
            EffectAt::Nothing,
            EffectAt::Figure(7),
            EffectAt::Cell(Cell::new(3, 4)),
            EffectAt::Object(512),
        ] {
            let mut w = Writer::default();
            put_effect_at(&mut w, at);
            let mut r = Reader { bytes: &w.0, at: 0 };
            assert_eq!(get_effect_at(&mut r).expect("an anchor"), at);
        }
    }

    /// SAVE-01-T56 / SAV-09: the three RTS parts of the version-10 image - the entry claims, the
    /// build backlog and the buildings in their sink window - come back through both entry points
    /// (`apply` on a load, `apply_rts_parts` after the app replaced the RTS state).
    #[test]
    fn the_entry_claims_the_backlog_and_the_sink_window_round_trip() {
        use sf_game::rts::construction::BuildingRecord;
        let mut world = world_with(2);
        world.rts.records.insert(
            5,
            BuildingRecord {
                owner: 1,
                kind: 4,
                health: 0,
                ..BuildingRecord::default()
            },
        );
        world.rts.falling.insert(5, 900);
        world.rts.entry_claims.insert((5, 4, 7), 2);
        world
            .rts
            .build_backlog
            .insert(2, [3u16, 8].into_iter().collect());
        let image = capture(&world);
        assert!(!image.is_empty(), "the state alone writes an image");
        let mut loaded = world_with(2);
        apply(&mut loaded, &image).unwrap();
        assert_eq!(loaded.rts.falling, world.rts.falling);
        assert_eq!(loaded.rts.entry_claims, world.rts.entry_claims);
        assert_eq!(loaded.rts.build_backlog, world.rts.build_backlog);
        assert_eq!(capture(&loaded), image, "the image is stable");
        // The app's path: `init_rts` replaced the state, then `apply_rts_parts` puts it back.
        let mut relaid = world_with(2);
        apply_rts_parts(&mut relaid, &image).unwrap();
        assert_eq!(relaid.rts.falling, world.rts.falling);
        assert_eq!(relaid.rts.entry_claims, world.rts.entry_claims);
        assert_eq!(relaid.rts.build_backlog, world.rts.build_backlog);
    }

    /// CAMPAIGN-01-13 (spells219 point 4, round 2 version 30): the active bind point is written
    /// in the image (version 30) only when it differs from the list's last entry; both load entry
    /// points restore it, and a world whose active point is the last entry writes no image.
    #[test]
    fn the_active_bind_point_follows_the_list_through_the_image() {
        use sf_game::BindPoint;
        let mut world = world_with(1);
        let first = BindPoint::at(63, Cell::new(62, 249));
        let second = BindPoint::at(63, Cell::new(187, 293));
        world.bind_points = vec![first, second];
        world
            .active_bind_points
            .insert(sf_game::avatar::HERO_OWNER, first);
        let image = capture(&world);
        assert!(
            !image.is_empty(),
            "a reactivated earlier point makes an image"
        );
        let mut loaded = world_with(1);
        loaded.bind_points = vec![first, second];
        apply(&mut loaded, &image).unwrap();
        assert_eq!(loaded.bind_points, vec![first, second]);
        assert_eq!(loaded.active_bind_point(), Some(first));
        let mut relaid = world_with(1);
        relaid.bind_points = vec![first, second];
        apply_rts_parts(&mut relaid, &image).unwrap();
        assert_eq!(relaid.active_bind_point(), Some(first));
        world
            .active_bind_points
            .insert(sf_game::avatar::HERO_OWNER, second);
        assert!(
            capture(&world).is_empty(),
            "the last entry active needs no image field"
        );
    }

    /// SAVE-01-82 / CAMPAIGN-01-13: the active-bind tail block is version 30's, the falls tail
    /// is version 31's and version 28 is the info text state (29 is inside the spell state).
    /// The writer stamps 31; a 27, 28, 29 or 30 save still loads, and versions before 30 fall
    /// back to the list's last entry.
    #[test]
    fn the_active_bind_block_is_version_30_and_older_version_words_ignore_it() {
        use sf_game::BindPoint;
        let mut world = world_with(1);
        let first = BindPoint::at(63, Cell::new(62, 249));
        let second = BindPoint::at(63, Cell::new(187, 293));
        world.bind_points = vec![first, second];
        world
            .active_bind_points
            .insert(sf_game::avatar::HERO_OWNER, first);
        world.set_avatar_fell([(1, 130)].into());
        let image = capture(&world);
        assert_eq!(
            u16::from_le_bytes([image[0], image[1]]),
            VERSION,
            "the writer stamps the current version"
        );
        assert_eq!(VERSION, 31);
        // Tail sizes: a counted entry block is u32 count plus one entry; the info text state is
        // INFO_STATE_BYTES. Active-bind entry: {u16 player, u32 platform, u16 x, u16 y};
        // fall entry: {u16 player, u64 tick}.
        let active_block = 4 + 2 + 4 + 2 + 2;
        let fall_block = 4 + 2 + 8;
        let mut loaded = world_with(1);
        loaded.bind_points = vec![first, second];
        apply(&mut loaded, &image).unwrap();
        assert_eq!(loaded.active_bind_point(), Some(first));
        assert_eq!(loaded.avatar_fell(), &[(1, 130)].into());
        // Version 30: drops the version-31 falls block, keeps active-bind and the info state.
        let mut v30 = image.clone();
        v30.truncate(v30.len() - fall_block);
        v30[..2].copy_from_slice(&30u16.to_le_bytes());
        let mut loaded = world_with(1);
        loaded.bind_points = vec![first, second];
        apply(&mut loaded, &v30).unwrap();
        assert_eq!(loaded.active_bind_point(), Some(first));
        assert!(loaded.avatar_fell().is_empty());
        // Version 29 (spell-state building hits inside the spell state) and version 28 (info text
        // state) have neither tail: drop the active-bind block too and keep the same layout.
        for older in [28u16, 29] {
            let mut old = v30.clone();
            old.truncate(old.len() - active_block);
            old[..2].copy_from_slice(&older.to_le_bytes());
            let mut loaded = world_with(1);
            loaded.bind_points = vec![first, second];
            apply(&mut loaded, &old).unwrap();
            assert_eq!(
                loaded.active_bind_point(),
                Some(second),
                "version {older} has no version-30 tail block and falls back to the last entry"
            );
        }
        // Version 27: no info text state either.
        let mut v27 = v30;
        v27.truncate(v27.len() - active_block - INFO_STATE_BYTES);
        v27[..2].copy_from_slice(&27u16.to_le_bytes());
        let mut loaded = world_with(1);
        loaded.bind_points = vec![first, second];
        apply(&mut loaded, &v27).unwrap();
        assert_eq!(loaded.active_bind_point(), Some(second));
    }
}

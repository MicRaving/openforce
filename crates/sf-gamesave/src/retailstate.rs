// SPDX-License-Identifier: GPL-3.0-or-later
//! What was running when the **original** game wrote a save (SAVE-01-T60): the falling buildings,
//! the spell slots and the effect records, taken from the engine's own chunks.
//!
//! OpenForce keeps this state in its own image (`extras`, SAVE-01-R9 / SAVE-01-T16), so the
//! engine chunks are read only for a save or a map dump that carries no such image: a save of
//! ours still holds the bytes of the save it began from, and those are of another moment.
//!
//! - chunk `0x30` v1 (loader 0x006C76F0): the teardown countdowns, `{u16 building record, u16
//!   ticks left}` with no count word. The toolbox pass 0x006DAEF0 takes one off each per tick and
//!   tears the building down (0x006DAA30) when none is left (RTS-01-119).
//! - chunk `0x17` v7: the spell slots (`u16 highest index`, then `{u16 index, 27 bytes}`), with
//!   their figure lists as chains of the node pool, chunk `0x0D` v2 (`3 x u16`, then `{u16 index,
//!   u16 next, u16 previous, u16 value}`), and their data in the packets of chunk `0x18` v3
//!   (`u16 highest id`, then `{u16 id, 32 bytes}`). A figure's list starts at its record's `+443`.
//! - chunk `0x3D` v1: the figures each chain spell has reached.
//! - chunk `0x0F` v2: the effect records (`u16 highest index`, then `{u16 index, 44 bytes}`).

use std::collections::{BTreeMap, BTreeSet};

use sf_game::effects::{kind as fx, EffectAt, VisualEffect};
use sf_game::monument_bullet::Shot;
use sf_game::savegame::FigureStream;
use sf_game::spells::retail::Running;
use sf_game::spells::{BuildingHit, Delivery, Payload, SpellSlot, SpellTarget};
use sf_game::{Cell, World};
use sf_save::Dump;

/// The teardown countdowns' chunk.
const CHUNK_FALLING: u16 = 0x30;
/// The spell slots.
const CHUNK_SPELLS: u16 = 0x17;
/// The chain spells' reached figures.
const CHUNK_CHAINS: u16 = 0x3D;
/// The shared pool of list nodes.
const CHUNK_NODES: u16 = 0x0D;
/// The effect records.
const CHUNK_EFFECTS: u16 = 0x0F;
/// The key-value packets.
const CHUNK_PACKETS: u16 = 0x18;
/// The figure records.
const CHUNK_FIGURES: u16 = 0x10;

/// Where a figure's record keeps the first node of its spell list.
const FIGURE_SPELL_LIST: usize = 443;

/// The longest list or packet chain that is followed. The spell table holds 798 slots and a slot
/// at most a few packets; a chain that runs on longer is a damaged one that loops.
const LONGEST_CHAIN: usize = 1000;

/// The effect records that are not the world's in this build: a script's `SetEffect` (type 20)
/// lives in the script host ([`script_effects`]), and the special objects' own records (their
/// production, 7 and 22, and the player's bound place, 26) are drawn from the objects' state.
const NOT_THE_WORLDS: [u16; 4] = [7, SCRIPT_EFFECT, 22, 26];

/// The type of a script's effect record (0x006DDB80).
const SCRIPT_EFFECT: u16 = 20;

/// The spell lines whose landing asks key `0x33` whether it is for one target or for the ground
/// (0x006DDD10's first arm); every other line's landing is for its target alone.
const GROUND_LINES: [u16; 9] = [1, 0x0E, 0x8B, 0xB6, 0xB7, 0xEA, 0xEB, 0xEC, 0xEF];

/// The line of Conservation; the engine keeps its shield under key `0x0B` (0x00733130), this
/// build under `0x31`.
const CONSERVATION: u16 = 0x8C;

/// The keys of an effect record's packet (0x006DDD10, 0x006DCBA0, 0x006DDC70, 0x00729B30).
mod fxkey {
    pub const SPELL: u8 = 0x09;
    pub const SLOT: u8 = 0x11;
    pub const TARGET_KIND: u8 = 0x13;
    pub const TARGET: u8 = 0x1A;
    pub const SUB_SPELL: u8 = 0x1C;
    pub const FOLLOW_UP: u8 = 0x1D;
    pub const DAMAGE: u8 = 0x1E;
    pub const MANA: u8 = 0x21;
    pub const DAMAGE_TYPE: u8 = 0x24;
    pub const SOURCE: u8 = 0x2F;
    pub const SOURCE_KIND: u8 = 0x30;
    pub const DIRECT: u8 = 0x33;
}
/// The damage type of a landing that arrives as a spell's (0x006DCBA0).
const SPELL_DAMAGE: u32 = 0xA0;

fn word(b: &[u8], at: usize) -> Option<u16> {
    let bytes = b.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

/// The falling buildings of chunk `0x30` and the tick each is torn down at, for a world that
/// stands at the save's tick. A countdown for a building the world has no record of is left out:
/// the engine's teardown of an empty record changes nothing either.
///
/// The engine's pass subtracts first and tears down at 0, so a countdown of `n` ends in the `n`th
/// tick after the load; one of 0 ends in the first, like one of 1 (0x006C61D0 only subtracts from
/// a larger value and answers 0 otherwise).
pub(crate) fn falling(dump: &Dump, world: &World) -> BTreeMap<u16, u64> {
    let Some(chunk) = dump.chunk(CHUNK_FALLING, 0).filter(|c| c.version == 1) else {
        return BTreeMap::new();
    };
    chunk
        .payload
        .as_chunks::<4>()
        .0
        .iter()
        .filter_map(|row| {
            let (building, left) = (word(row, 0)?, word(row, 2)?);
            world
                .rts
                .records
                .contains_key(&building)
                .then(|| (building, world.tick + u64::from(left.max(1))))
        })
        .collect()
}

/// Let the buildings that were falling in the save go on falling. The world's building records
/// must be in.
fn restore_falling(dump: &Dump, world: &mut World) {
    let falling = falling(dump, world);
    world.rts.falling = falling;
}

fn long(b: &[u8], at: usize) -> Option<u32> {
    let bytes = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// The rows `{u16 index, N bytes}` of an indexed table that starts at `at`; a cut last row is
/// left out.
fn rows<const N: usize>(payload: &[u8], at: usize) -> impl Iterator<Item = (u16, &[u8; N])> {
    payload
        .get(at..)
        .unwrap_or_default()
        .chunks_exact(N + 2)
        .filter_map(|row| Some((word(row, 0)?, row.get(2..)?.try_into().ok()?)))
}

fn payload_of(dump: &Dump, chunk: u16, version: u16) -> Option<&[u8]> {
    dump.chunk(chunk, 0)
        .filter(|c| c.version == version)
        .map(|c| c.payload.as_slice())
}

/// The key-value packets of chunk `0x18`, and the lists of chunk `0x0D`.
struct Pools<'a> {
    packets: BTreeMap<u16, &'a [u8; 32]>,
    /// Each node's follower and value.
    nodes: BTreeMap<u16, (u16, u16)>,
}

impl<'a> Pools<'a> {
    fn of(dump: &'a Dump) -> Self {
        Pools {
            packets: payload_of(dump, CHUNK_PACKETS, 3)
                .map(|p| rows::<32>(p, 2).collect())
                .unwrap_or_default(),
            nodes: payload_of(dump, CHUNK_NODES, 2)
                .map(|p| {
                    rows::<6>(p, 6)
                        .filter_map(|(i, n)| Some((i, (word(n, 0)?, word(n, 4)?))))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// Every key of the packet chain that begins at `first` (0x00754210 walks the same chain; the
    /// first packet that has a key answers for it).
    fn values(&self, first: u16) -> BTreeMap<u8, u32> {
        let mut out = BTreeMap::new();
        let mut put = |key: Option<&u8>, value: Option<u32>| {
            if let (Some(key), Some(value)) = (key.filter(|k| **k != 0), value) {
                out.entry(*key).or_insert(value);
            }
        };
        let mut next = first;
        for _ in 0..LONGEST_CHAIN {
            let Some(packet) = self.packets.get(&next) else {
                break;
            };
            put(packet.get(2), packet.get(3).map(|v| u32::from(*v)));
            for k in 0..6 {
                put(packet.get(4 + k), word(*packet, 10 + 2 * k).map(u32::from));
            }
            for k in 0..2 {
                put(packet.get(0x16 + k), long(*packet, 0x18 + 4 * k));
            }
            next = word(*packet, 0).unwrap_or(0);
        }
        out
    }

    /// The values of the list that begins at node `first`, first to last.
    fn list(&self, first: u16) -> Vec<u16> {
        let mut out = Vec::new();
        let mut next = first;
        while let Some((follower, value)) = self.nodes.get(&next).filter(|_| next != 0) {
            if out.len() >= LONGEST_CHAIN {
                break;
            }
            out.push(*value);
            next = *follower;
        }
        out
    }
}

/// The seven bytes of a source or a target: `{u8 kind, u16 id, u16 x, u16 y}`.
fn anchor(b: &[u8], at: usize) -> SpellTarget {
    SpellTarget {
        kind: b.get(at).copied().unwrap_or(0),
        figure: word(b, at + 1).unwrap_or(0),
        x: word(b, at + 3).unwrap_or(0),
        y: word(b, at + 5).unwrap_or(0),
    }
}

fn stands(world: &World, figure: u16) -> bool {
    world.figure(figure).is_some_and(|f| !f.is_free())
}

/// The spells and effects that were running in the save. The world's figures, objects, buildings
/// and spell rows must be in, and its tick must be the save's.
///
/// A slot whose target figure is not in the world is left out: on a map the player left it is the
/// avatar's, which went on without it, and the figure that takes the number next is another one.
pub(crate) fn running(dump: &Dump, world: &World) -> Running {
    let mut out = Running::default();
    let spells = payload_of(dump, CHUNK_SPELLS, 7).unwrap_or_default();
    let effects = payload_of(dump, CHUNK_EFFECTS, 2).unwrap_or_default();
    out.max_used = word(spells, 0).unwrap_or(0);
    out.last_effect = word(effects, 0).map_or(0, u32::from);
    // The action slots of the unit figures (chunk `0x10` v27, record `+182`; SPELL-01-07): the
    // spells each memorised and the recast stamps of a cast. A hero or the avatar takes none.
    if let Some(chunk) = dump.chunk(CHUNK_FIGURES, 0).filter(|c| c.version == 27) {
        if let Ok(stream) = FigureStream::parse(&chunk.payload) {
            for (figure, saved) in &stream.records {
                if saved.image.get(505).is_some_and(|b| b & 2 != 0) {
                    out.raised.insert(*figure);
                }
                if world
                    .figure(*figure)
                    .is_some_and(sf_game::spells::actions::holds_unit_actions)
                {
                    out.actions
                        .insert(*figure, sf_game::spells::actions::actions_of(&saved.image));
                }
            }
        }
    }
    if spells.len() <= 2 && effects.len() <= 2 {
        return out;
    }
    let pools = Pools::of(dump);
    // The records each slot holds on its own list: only these end with it (0x0074B030).
    let mut shown: BTreeSet<(u16, u16)> = BTreeSet::new();
    for (index, b) in rows::<27>(spells, 2) {
        let (Some(to_do), Some(spell), Some(line), Some(job)) =
            (word(b, 0), word(b, 2), word(b, 4), word(b, 6))
        else {
            continue;
        };
        let target = anchor(b, 15);
        if spell == 0 || (target.kind == 1 && !stands(world, target.figure)) {
            continue;
        }
        let mut xdata = pools.values(word(b, 22).unwrap_or(0));
        if line == CONSERVATION {
            if let Some(shield) = xdata.remove(&0x0B) {
                xdata.insert(sf_game::spells::magic::CONSERVATION_SHIELD, shield);
            }
        }
        shown.extend(
            pools
                .list(word(b, 24).unwrap_or(0))
                .into_iter()
                .map(|effect| (index, effect)),
        );
        out.slots.insert(
            index,
            SpellSlot {
                index,
                to_do,
                spell,
                line,
                job,
                source: anchor(b, 8),
                target,
                xdata,
                flags: b.get(26).copied().unwrap_or(0),
            },
        );
    }
    if !out.slots.is_empty() {
        out.lists = figure_lists(dump, &pools, world);
        out.chains = chains(dump);
    }
    for (index, b) in rows::<44>(effects, 2) {
        take_effect(&mut out, &pools, world, &shown, index, b);
    }
    out.normalise();
    out
}

/// Each figure's spells, oldest first: the engine puts a new node at the head (0x006F673A).
fn figure_lists(dump: &Dump, pools: &Pools<'_>, world: &World) -> BTreeMap<u16, Vec<u16>> {
    let Some(Ok(figures)) = payload_of(dump, crate::CHUNK_FIGURES, crate::FIGURE_CHUNK_VERSION)
        .map(FigureStream::parse)
    else {
        return BTreeMap::new();
    };
    figures
        .records
        .iter()
        .filter(|(handle, _)| stands(world, **handle))
        .filter_map(|(handle, figure)| {
            let mut list = pools.list(word(&figure.image, FIGURE_SPELL_LIST)?);
            list.reverse();
            (!list.is_empty()).then_some((*handle, list))
        })
        .collect()
}

/// The figures the chain spells have reached, `u32 count` times `{u16 slot, u32 n, n x u16}`.
fn chains(dump: &Dump) -> BTreeMap<u16, Vec<u16>> {
    let payload = payload_of(dump, CHUNK_CHAINS, 1).unwrap_or_default();
    let mut out = BTreeMap::new();
    let mut at = 4usize;
    for _ in 0..long(payload, 0).unwrap_or(0) {
        let (Some(slot), Some(n)) = (word(payload, at), long(payload, at + 2)) else {
            break;
        };
        let end = usize::try_from(n)
            .ok()
            .and_then(|n| n.checked_mul(2))
            .and_then(|n| n.checked_add(at + 6));
        let Some(figures) = end.and_then(|end| payload.get(at + 6..end)) else {
            break;
        };
        out.insert(
            slot,
            figures
                .as_chunks::<2>()
                .0
                .iter()
                .map(|f| u16::from_le_bytes(*f))
                .collect(),
        );
        at += 6 + figures.len();
    }
    out
}

/// Where an effect record's anchor is. The specials and the buildings of this build are found by
/// their cell; `position` is the record's own, for one that is gone.
fn effect_at(world: &World, kind: u16, a: &SpellTarget, position: Cell) -> EffectAt {
    match a.kind {
        1 if a.figure != 0 => EffectAt::Figure(a.figure),
        2 => EffectAt::Cell(
            world
                .rts
                .records
                .get(&a.figure)
                .map_or(position, |r| r.cell),
        ),
        3 => {
            if kind != fx::MONUMENT_CLAIMED && world.map_objects.object(a.figure).is_some() {
                EffectAt::Object(a.figure)
            } else {
                EffectAt::Cell(
                    world
                        .rts
                        .monuments
                        .get(&a.figure)
                        .map_or(position, |m| m.cell),
                )
            }
        }
        4 | 5 => EffectAt::Cell(Cell::new(a.x, a.y)),
        _ => EffectAt::Nothing,
    }
}

/// One effect record of chunk `0x0F`: what is shown, and what it does when its length has run out
/// (0x006DE330: the sub-spell 0x006DDD10, then the damage 0x006DCBA0). A record on a figure that
/// is gone is freed by the engine's next pass without landing (0x006DE410).
fn take_effect(
    out: &mut Running,
    pools: &Pools<'_>,
    world: &World,
    shown: &BTreeSet<(u16, u16)>,
    index: u16,
    b: &[u8; 44],
) {
    let kind = word(b, 0).unwrap_or(0);
    if kind == 0 || NOT_THE_WORLDS.contains(&kind) {
        return;
    }
    let (target, source) = (anchor(b, 2), anchor(b, 9));
    if [&target, &source]
        .iter()
        .any(|a| a.kind == 1 && !stands(world, a.figure))
    {
        return;
    }
    let at = |offset: usize| {
        Cell::new(
            word(b, offset).unwrap_or(0),
            word(b, offset + 2).unwrap_or(0),
        )
    };
    let position = at(0x10);
    let start = u64::from(long(b, 0x14).unwrap_or(0));
    let stopped = long(b, 0x18).filter(|s| *s != 0).map(u64::from);
    let length = word(b, 0x1C).unwrap_or(0);
    let values = pools.values(word(b, 0x1E).unwrap_or(0));
    let value = |key: u8| values.get(&key).copied().unwrap_or(0);
    let short = |key: u8| (value(key) & 0xFFFF) as u16;
    let spell = short(fxkey::SPELL);
    let slot = short(fxkey::SLOT);
    out.effects.insert(
        u32::from(index),
        VisualEffect {
            kind,
            line: world.handlers.spells.row(spell).map_or(0, |r| r.line),
            spell,
            slot: if shown.contains(&(slot, index)) && out.slots.contains_key(&slot) {
                slot
            } else {
                0
            },
            source: effect_at(world, kind, &source, at(0x28)),
            target: effect_at(world, kind, &target, position),
            start,
            // The stop writes the length 1 into an open-ended record (0x006DCAA0); here such a
            // record keeps no length and its stop tick alone ends it.
            length: if stopped.is_some() && length == 1 {
                0
            } else {
                u32::from(length)
            },
            stopped,
        },
    );
    if length == 0 {
        return;
    }
    let due = start + u64::from(length);
    let from = if value(fxkey::SOURCE_KIND) == 1 {
        short(fxkey::SOURCE)
    } else {
        0
    };
    let (to, to_kind) = (short(fxkey::TARGET), value(fxkey::TARGET_KIND));
    let direct = short(fxkey::DIRECT) == 1;
    let follow_up = values
        .contains_key(&fxkey::FOLLOW_UP)
        .then(|| short(fxkey::FOLLOW_UP))
        .filter(|k| *k != 0);
    let delivery = |payload, direct, follow_up| Delivery {
        due,
        source: from,
        target: if direct { to } else { 0 },
        at: position,
        spell,
        payload,
        direct,
        follow_up,
        spell_damage: value(fxkey::DAMAGE_TYPE) == SPELL_DAMAGE,
    };
    let sub = short(fxkey::SUB_SPELL);
    let mut shows = follow_up;
    if sub != 0 {
        let line = world.handlers.spells.row(sub).map_or(0, |r| r.line);
        let single = direct || !GROUND_LINES.contains(&line);
        if !single || (to != 0 && to_kind == 1) {
            out.deliveries
                .push(delivery(Payload::SubSpell(sub), single, shows.take()));
        }
    }
    if !values.contains_key(&fxkey::DAMAGE) {
        return;
    }
    let damage = short(fxkey::DAMAGE);
    if !direct {
        out.deliveries
            .push(delivery(Payload::Physical(damage), false, shows.take()));
    } else if to != 0 && to_kind == 1 && kind == fx::MONUMENT_BULLET {
        out.shots.push(Shot {
            due,
            from: match effect_at(world, kind, &source, at(0x28)) {
                EffectAt::Object(id) => world.map_objects.object(id).map_or(at(0x28), |o| o.cell),
                EffectAt::Cell(cell) => cell,
                _ => at(0x28),
            },
            target: to,
            life: damage,
            mana: short(fxkey::MANA),
        });
    } else if to != 0 && to_kind == 1 {
        out.deliveries
            .push(delivery(Payload::Physical(damage), true, shows.take()));
    } else if to != 0 && to_kind == 2 {
        out.building_hits.push(BuildingHit {
            due,
            caster: from,
            building: to,
            damage,
        });
    }
}

/// Let what was running in the save go on: the falling buildings, the spells and the effects.
/// Answers one line for each spell this build does not run and had to end.
pub(crate) fn restore(dump: &Dump, world: &mut World) -> Vec<String> {
    restore_falling(dump, world);
    let running = running(dump, world);
    world.take_over_running(running)
}

/// Where a script's effect of a save of the original is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptEffectAt {
    Figure(u16),
    /// A map object, by its script id.
    Object(u32),
    Cell(u16, u16),
}

/// One effect a script had started (`SetEffect`) in a save of the original.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptEffect {
    pub at: ScriptEffectAt,
    /// Its number in the scripts' `EffectList` (1000 and up).
    pub number: u32,
    /// The tick it began at.
    pub since: u64,
    /// The tick it is over at; `None` for one without a length.
    pub until: Option<u64>,
}

/// The effects the scripts had started: the records of type 20, whose packet names the effect
/// under key 9 (0x006DDB80). A record that was stopped is left out: a script's `StopEffect` takes
/// its effect away at once here. An object without a script id cannot be named by a script; its
/// effect stands on its cell.
pub(crate) fn script_effects(dump: &Dump, world: &World) -> Vec<ScriptEffect> {
    let effects = payload_of(dump, CHUNK_EFFECTS, 2).unwrap_or_default();
    let mut records = rows::<44>(effects, 2)
        .filter(|(_, b)| word(*b, 0) == Some(SCRIPT_EFFECT))
        .peekable();
    if records.peek().is_none() {
        return Vec::new();
    }
    let pools = Pools::of(dump);
    records
        .filter_map(|(_, b)| {
            if long(b, 0x18)? != 0 {
                return None;
            }
            let number = *pools.values(word(b, 0x1E)?).get(&fxkey::SPELL)?;
            let target = anchor(b, 2);
            let at = match target.kind {
                1 if stands(world, target.figure) => ScriptEffectAt::Figure(target.figure),
                1 => return None,
                4 | 5 => ScriptEffectAt::Cell(target.x, target.y),
                _ => match world.map_objects.object(target.figure) {
                    Some(o) if target.kind == 3 && o.script_id != 0 => {
                        ScriptEffectAt::Object(o.script_id)
                    }
                    Some(o) if target.kind == 3 => ScriptEffectAt::Cell(o.cell.x, o.cell.y),
                    _ => ScriptEffectAt::Cell(word(b, 0x10)?, word(b, 0x12)?),
                },
            };
            let since = u64::from(long(b, 0x14)?);
            let length = u64::from(word(b, 0x1C)?);
            Some(ScriptEffect {
                at,
                number,
                since,
                until: (length > 0).then_some(since + length),
            })
        })
        .collect()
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
    use sf_game::figure::{KIND_AVATAR, KIND_HERO, KIND_UNIT};
    use sf_game::savegame::{FigureStream, SavedFigure};
    use sf_game::{Cell, Figure, JobTable, MapGrid};
    use sf_save::{Dump, SaveChunk};

    fn chunk(base: u16, slot: u16, version: u16, payload: Vec<u8>) -> SaveChunk {
        SaveChunk {
            id: (u32::from(slot) << 16) | u32::from(base),
            slot,
            base_id: base,
            flags: 0,
            data_size: payload.len() as u32,
            version,
            decompressed_size: 0,
            payload_offset: 0,
            payload,
        }
    }

    fn put_action(image: &mut [u8], slot: usize, kind: u16, id: u16, own: u32, other: u32) {
        let at = 182 + 12 * slot;
        image[at..at + 2].copy_from_slice(&kind.to_le_bytes());
        image[at + 2..at + 4].copy_from_slice(&id.to_le_bytes());
        image[at + 4..at + 8].copy_from_slice(&own.to_le_bytes());
        image[at + 8..at + 12].copy_from_slice(&other.to_le_bytes());
    }

    /// A figure record image with the list cleared to 0xFF, the plain blow, and for a caster the
    /// spell actions of SPELL-01-07's layout (Freeze line 9 spell 2461, Petrify line 25 spell 249).
    fn saved(casts: bool) -> SavedFigure {
        let mut saved = SavedFigure::blank();
        for b in &mut saved.image[182..182 + 180] {
            *b = 0xFF;
        }
        put_action(&mut saved.image, 0, 10000, 1, 0, 0);
        if casts {
            put_action(&mut saved.image, 1, 9, 2461, 900, 950);
            put_action(&mut saved.image, 2, 25, 249, 0, 950);
        }
        saved
    }

    fn world() -> World {
        let mut w = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        for (index, task, unit) in [
            (1u16, KIND_UNIT, 833u16),
            (2, KIND_HERO, 0),
            (3, KIND_AVATAR, 0),
            (4, KIND_UNIT, 833),
        ] {
            w.insert(
                index,
                Figure {
                    owner: 1,
                    cell: Cell::new(index, 1),
                    unit_id: unit,
                    job: sf_game::JobRecord {
                        task,
                        ..sf_game::JobRecord::default()
                    },
                    ..Figure::default()
                },
            );
        }
        w
    }

    fn dump_with_actions() -> Dump {
        let mut records = BTreeMap::new();
        records.insert(1, saved(true));
        records.insert(2, saved(true));
        records.insert(3, saved(true));
        records.insert(4, saved(false));
        let stream = FigureStream {
            max_used: 4,
            records,
        };
        Dump {
            outer_index: 0,
            file_name: "test.sav".into(),
            chunks: vec![
                chunk(CHUNK_FIGURES, 0, 27, stream.to_bytes().unwrap()),
                chunk(CHUNK_SPELLS, 0, 7, vec![0, 0]),
                chunk(CHUNK_EFFECTS, 0, 2, vec![0, 0]),
            ],
        }
    }

    #[test]
    fn the_unit_figures_action_slots_are_their_spells_and_recasts() {
        let dump = dump_with_actions();
        let mut w = world();
        let running = running(&dump, &w);
        assert_eq!(
            running.actions.keys().copied().collect::<Vec<_>>(),
            vec![1, 4]
        );
        assert!(!running.is_in(&w), "the world has not taken the bars yet");
        assert!(w.take_over_running(running.clone()).is_empty());
        assert_eq!(w.spellbook(1), &[2461, 249]);
        let stamps = w.handlers.recasts.get(&1).unwrap();
        assert_eq!(stamps.spells.get(&2461), Some(&900));
        assert_eq!(stamps.global, 950);
        assert!(w.spellbook(4).is_empty());
        assert!(
            !w.handlers.recasts.contains_key(&4),
            "no stamp on an idle caster"
        );
        assert!(
            w.spellbook(2).is_empty(),
            "a hero keeps its character's bar"
        );
        assert!(
            w.spellbook(3).is_empty(),
            "the avatar keeps its character's bar"
        );
        assert!(
            running.is_in(&w),
            "an untouched world still matches the dump"
        );
        // A cast since (the stamp moves) is state the extras image must carry.
        w.handlers.recasts.get_mut(&1).unwrap().global += 1;
        assert!(!running.is_in(&w));
    }

    /// A damaged save's chunks never panic: short payloads, all-ones counts and rows cut in the
    /// middle of a record read as far as they go.
    #[test]
    fn damaged_retail_chunks_are_read_without_a_panic() {
        for payload in [
            Vec::new(),
            vec![1],
            vec![0xFF; 3],
            vec![0xFF; 7],
            vec![0xFF; 100],
        ] {
            let dump = Dump {
                outer_index: 0,
                file_name: "damaged.sav".into(),
                chunks: vec![
                    chunk(CHUNK_FALLING, 0, 1, payload.clone()),
                    chunk(CHUNK_SPELLS, 0, 7, payload.clone()),
                    chunk(CHUNK_NODES, 0, 2, payload.clone()),
                    chunk(CHUNK_PACKETS, 0, 3, payload.clone()),
                    chunk(CHUNK_EFFECTS, 0, 2, payload.clone()),
                    chunk(CHUNK_CHAINS, 0, 1, payload.clone()),
                    chunk(CHUNK_FIGURES, 0, 27, payload.clone()),
                ],
            };
            let mut w = world();
            assert!(falling(&dump, &w).is_empty());
            assert!(script_effects(&dump, &w).is_empty());
            let running = running(&dump, &w);
            let _ = w.take_over_running(running);
            let _ = sf_game::spells::actions::actions_of(&payload);
        }
    }
}

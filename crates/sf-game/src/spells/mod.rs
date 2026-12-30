// SPDX-License-Identifier: GPL-3.0-or-later
//! Spells (SPELL-01): the spell data, the spell table and the handlers a Greyfell hero and its
//! neighbours use.
//!
//! - SPELL-01-01/-02: [`SpellRow`] is a row of GameData chunk 2002, [`LineRow`] a row of chunk
//!   2054 (the magic school that picks the resistance). Items name their spell in chunk 2018,
//!   units in chunk 2026 ([`SpellCatalog`]).
//! - SPELL-01-08/-09: [`SpellTable`] is the engine's spell table: slots 1..=798, the lowest free
//!   one taken, the handler chosen by the spell line ([`spell_job`]); a spell with a figure target
//!   is linked into that figure's spell list.
//! - SPELL-01-10: [`World::step_spells`] runs after the figure pass (CORE-01-06 stage 5) and visits
//!   the slots in index order; a slot whose countdown is 0 runs its handler.
//! - SPELL-01-12: [`resist_chance`].
//! - The handlers (SPELL-01-T2): [`handler_kind`] names the shape of each spell job's handler
//!   (bolt, burn, heal, curse or blessing, area, rain, missile, hold, cure, summon, ...) and the
//!   `Params[i]` it reads; `families.rs` runs each shape. Spells of the jobs not listed are
//!   stored but refused by [`World::can_cast`].
//! - The handlers add the effect records the drawing side shows (EFFECT-01-12): a hit, a damage
//!   tick, a resist, a fall, each with the length the engine gives it; a record that carries a
//!   sub-spell or damage lands in the effects stage ([`World::step_projectiles`]).
//!
//! Random draws (the resist roll) go through the world's [`crate::handlers::RollSource`], in
//! slot order, after every figure's turn of the tick.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// src/internal/core/sf_hooks.h, src/api/sf_general_structures.h: the order in which the type, end
// and damage handlers run on a spell slot, and the spell-data keys and job ids.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use sf_data::Database;

use crate::combat::{add_hate, set_aggro};
use crate::effects::{kind as fx, EffectAt};
use crate::figure::{figure_flags, Cell, Figure};
use crate::handlers::{distance_squared, GameEvent, HurtNews, IdleExit, ResistContext};
use crate::job::JobId;
use crate::script_events::end_reason;
use crate::stats::AttributeId;
use crate::world::World;

mod abilities;
pub mod actions;
pub mod ai;
pub mod damage;
mod essence;
mod families;
pub mod illusion;
pub mod kinds;
pub mod magic;
pub mod mind;
pub mod modjobs;
mod nature;
pub mod necro;
mod persist;
pub mod retail;
#[cfg(test)]
mod scenarios;

pub use abilities::{combat_art_item, COMBAT_ART_ITEMS};
pub use damage::Blow;
pub(crate) use families::UNSUMMON_DAMAGE;
pub use kinds::{handler_kind, Kind, IMPLEMENTED_JOBS};
pub use magic::Detection;
pub use modjobs::{ModAction, ModJob, ModJobHook, ModJobs, SlotEffects, SlotView, MOD_JOB_BASE};

/// The figure flag "has spells on it" (record +20 bit 0x20): set when a spell is linked into
/// the figure's list.
pub const HAS_SPELLS: u32 = 0x0000_0020;
/// The figure flag a Thorn Shield sets with [`HAS_SPELLS`] (0x00749BB0; meaning not established).
pub const SHIELDED: u32 = 0x0000_0040;
/// The figure flag of a caster whose aura runs (0x0072FD40 sets it, its end clears it).
pub const AURA_RUNNING: u32 = 0x0000_8000;

/// The highest slot index of the spell table (AddSpell 0x00728D60 gives up at 799).
pub const SPELL_CAPACITY: u16 = 798;

/// The job of Ice Burst 2 (0x0073E620), which makes no roll for the critical-magic set.
const ICE_BURST_TWO: u16 = 98;

/// The engine's global cooldown after any cast of a non-player caster, in ticks (SPELL-01-07).
pub const GLOBAL_RECAST_TICKS: u64 = 20;

/// The lines whose spell scales a carrier's resist stat in the resist roll (0x00717BA0 tests
/// 0x96 first, then 0x9A): the two Shelter/Patronize combat arts (SPELL-01-12).
pub const SHELTER_LINES: [u16; 2] = [0x96, 0x9A];

/// The lines a Refresh (0x00729F90) refuses a new cast of while the target carries any spell of
/// the same family: Pestilence alone (SPELL-01-11), and the six control lines together.
pub const REFRESH_REFUSE_FAMILIES: [&[u16]; 2] = [&[0x17], &[0x2E, 0x6C, 0x78, 0x7A, 0xC5, 0xED]];

/// The line whose Refresh ends an older spell only when the new one's first requirement level is
/// higher (0x0072A244, Manashield; the level is the spell row's `requirements[0][2]` byte).
pub const REFRESH_HIGHER_LEVEL_LINE: u16 = 0xDA;

/// The spell lines that call a creature into the world or turn the caster into one (0x0072B060).
pub const SUMMON_LINES: [u16; 15] = [
    0x14, 0x1D, 0x1F, 0x21, 0x5C, 0x6A, 0x6D, 0x85, 0x88, 0x8D, 0xBC, 0xC6, 0xCB, 0xCE, 0xD1,
];

/// The spell lines that take a figure over: the charms and dominations (0x0072AF60).
pub const DOMINATION_LINES: [u16; 6] = [0x2E, 0x6C, 0x78, 0x7A, 0xC5, 0xED];

/// The ability-line pairs whose Refresh also ends the partner's older spell (0x0072A09A:
/// War Cry <-> Berserk, Patronize <-> Shelter, Endurance <-> Durability).
pub const REFRESH_PARTNERS: [(u16, u16); 3] = [(0x94, 0x98), (0x96, 0x9A), (0x97, 0x9B)];

/// The lines whose Refresh ends the older spell of the same line before the new one takes hold
/// (the jump table at 0x0072A2F0 of 0x00729F90; SPELL-01-11).
pub const REFRESH_REPLACE_LINES: [u16; 55] = [
    0x04, 0x06, 0x0C, 0x0F, 0x10, 0x15, 0x19, 0x20, 0x22, 0x23, 0x24, 0x29, 0x2F, 0x30, 0x32, 0x34,
    0x38, 0x40, 0x41, 0x48, 0x4F, 0x63, 0x64, 0x65, 0x74, 0x75, 0x76, 0x7D, 0x82, 0x87, 0x8A, 0x8C,
    0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0x9B, 0x9C, 0x9D, 0x9E, 0xA1, 0xA4, 0xA7, 0xAF, 0xB3,
    0xBD, 0xC7, 0xD5, 0xDD, 0xDE, 0xE5, 0xE9,
];

/// Milliseconds to ticks as the engine converts them: `ms * 10 / 1000` (SPELL-01-01).
pub fn ms_to_ticks(ms: u32) -> u32 {
    u32::try_from(u64::from(ms) * 10 / 1000).unwrap_or(u32::MAX)
}

/// The magic schools of a spell line's `MagicBase` (SPELL-01-02).
pub mod school {
    pub const NONE: u8 = 0;
    pub const FIRE: u8 = 1;
    pub const ICE: u8 = 2;
    pub const BLACK: u8 = 3;
    pub const MIND: u8 = 4;
    /// Fire and ice blends: the lower of the two resistances acts.
    pub const ELEMENTAL: u8 = 5;
}

/// Who a spell may be cast at (`CastType1`, SPELL-01-01).
pub mod relation {
    pub const ENEMY: u8 = 1;
    pub const FRIEND: u8 = 2;
    pub const ANY: u8 = 3;
}

/// The bits of a slot's flag byte (SPELL-01-08).
pub mod slot_flags {
    /// The spell holds its target frozen (cleared when it lets go).
    pub const UNFREEZE: u8 = 0x1;
    pub const CHECK_SPELLS_BEFORE_JOB2: u8 = 0x2;
    pub const CHECK_SPELLS_BEFORE_CHECK_BATTLE: u8 = 0x4;
}

/// The spell-data keys the handlers here use (SFSF `SpellDataKey`).
pub mod key {
    /// An auxiliary counter (Ice Burst's freeze, Thorn Shield's "has run").
    pub const AUX_TICKS: u8 = 0x05;
    /// The effect record a lasting spell keeps (an aura's glow).
    pub const EFFECT_INDEX: u8 = 0x06;
    /// The tick counter of damage-over-time spells.
    pub const TICK_COUNT: u8 = 0x12;
    /// The damage of this spell is doubled (equipment set bonus).
    pub const DOUBLE_DAMAGE: u8 = 0x26;
    /// The attribute change a blessing applied (undone by it at the end).
    pub const STAT_MODIFIER: u8 = 0x0A;
    /// The conservation shield's saved absorb (Conservation, line 0x8C).
    pub const CONSERVATION_SHIELD: u8 = 0x0B;
    /// Pestilence's carried damage (line 0x17).
    pub const PESTILENCE_DAMAGE: u8 = 0x0E;
    pub const STAT_MODIFIER_2: u8 = 0x27;
    /// Rock Bullet's extra entity index (lines 0x8B / 0xEC; the engine's sixth AddSpell
    /// argument, SFSF `EFFECT_ENTITY_INDEX3`).
    pub const ENTITY_INDEX_3: u8 = 0x2D;
    pub const STAT_MODIFIER_3: u8 = 0x2B;
    pub const STAT_MODIFIER_4: u8 = 0x2C;
}

/// The xdata keys 0x00728D60 writes as zero when AddSpell enters a slot of `line` (SPELL-01-09).
/// The engine's switch is on the line, not the job, and the lines of one job can differ (job 20's
/// 0x13 / 0xE7 clear only 0x26; job 8's 0x0E / 0xEB clear 0x05, 0x12 and 0x26). The 0x2D of
/// lines 0x8B / 0xEC receives AddSpell's sixth argument; every caller here passes 0, so the key
/// enters as 0 like the others (the engine's bolt landing copies the projectile's own 0x2D).
pub(crate) fn initial_xdata_keys(line: u16) -> &'static [u8] {
    use key::*;
    match line {
        // 0x05 only (115 lines)
        0x4 | 0x6 | 0x9 | 0xA | 0xB | 0xC | 0xF | 0x10 | 0x11 | 0x14 | 0x15 | 0x16 | 0x19
        | 0x1D | 0x1F | 0x20 | 0x21 | 0x22 | 0x23 | 0x24 | 0x25 | 0x26 | 0x27 | 0x29 | 0x2E
        | 0x2F | 0x31 | 0x33 | 0x35 | 0x36 | 0x37 | 0x38 | 0x3F | 0x40 | 0x41 | 0x48 | 0x49
        | 0x4A | 0x4B | 0x4C | 0x4F | 0x55 | 0x56 | 0x5C | 0x5D | 0x60 | 0x63 | 0x64 | 0x65
        | 0x6A | 0x6C | 0x6D | 0x70 | 0x78 | 0x7A | 0x7D | 0x80 | 0x85 | 0x87 | 0x88 | 0x8A
        | 0x8D | 0x94 | 0x95 | 0x96 | 0x97 | 0x98 | 0x99 | 0x9A | 0x9B | 0x9C | 0x9D | 0x9E
        | 0xA1 | 0xA4 | 0xA5 | 0xA7 | 0xA8 | 0xA9 | 0xAD | 0xAE | 0xAF | 0xB2 | 0xB3 | 0xB8
        | 0xBB | 0xBC | 0xBD | 0xBE | 0xC1 | 0xC4 | 0xC5 | 0xC6 | 0xC8 | 0xC9 | 0xCA | 0xCB
        | 0xCC | 0xCD | 0xCE | 0xCF | 0xD0 | 0xD1 | 0xD2 | 0xD3 | 0xD4 | 0xD5 | 0xD6 | 0xD7
        | 0xD8 | 0xD9 | 0xDA | 0xDD | 0xDE | 0xED => &[AUX_TICKS],
        // 0x05 and the effect index 0x06 (job 73 auras and job 85)
        0x58 | 0x59 | 0x5B | 0x5E | 0x5F | 0x61 | 0x62 | 0x66 | 0x67 | 0x68 | 0x6B | 0x6E
        | 0x6F | 0x71 | 0x72 | 0x73 | 0x7F | 0x81 | 0x83 | 0x86 | 0x89 | 0x8E | 0xC0 | 0xDF
        | 0xE1 | 0xE2 | 0xE3 | 0xE4 => &[AUX_TICKS, EFFECT_INDEX],
        // 0x05 and the stat modifier 0x0A
        0x30 | 0x32 | 0x34 | 0x74 | 0x75 | 0x76 => &[AUX_TICKS, STAT_MODIFIER],
        // 0x12 and 0x26 (Fireburst, Poison, Fireball 2)
        0x1 | 0x5 | 0x93 | 0x9F | 0xEA => &[TICK_COUNT, DOUBLE_DAMAGE],
        // 0x05 and 0x26
        0x28 | 0x3A | 0xB6 | 0xB7 | 0xE6 => &[AUX_TICKS, DOUBLE_DAMAGE],
        // 0x05, 0x0A, 0x27, 0x2B and 0x2C (Mutation's five stat keys)
        0xC7 | 0xE5 | 0xE9 => &[
            AUX_TICKS,
            STAT_MODIFIER,
            STAT_MODIFIER_2,
            STAT_MODIFIER_3,
            STAT_MODIFIER_4,
        ],
        // 0x05, 0x12 and 0x26 (Icestrike 1)
        0xE | 0xEB => &[AUX_TICKS, TICK_COUNT, DOUBLE_DAMAGE],
        // 0x26 alone (Lifetap)
        0x13 | 0xE7 => &[DOUBLE_DAMAGE],
        // 0x2D alone (Rock Bullet sub-spells; the engine's sixth AddSpell argument)
        0x8B | 0xEC => &[ENTITY_INDEX_3],
        // 0x05, 0x0E and 0x26 (Pestilence)
        0x17 => &[AUX_TICKS, PESTILENCE_DAMAGE, DOUBLE_DAMAGE],
        // 0x05, 0x0A and 0x27 (Enlightenment)
        0x82 => &[AUX_TICKS, STAT_MODIFIER, STAT_MODIFIER_2],
        // 0x05 and 0x0B (Conservation)
        0x8C => &[AUX_TICKS, CONSERVATION_SHIELD],
        // 0x05 and 0x12 (Icestrike 2)
        0x91 => &[AUX_TICKS, TICK_COUNT],
        _ => &[],
    }
}

/// One number a handler used, with where it came from (`SpellTable::notes`, off by default): the
/// log of a proof run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpellNote {
    pub tick: u64,
    pub spell: u16,
    pub line: u16,
    /// The figure it concerns (0 = the spell's area).
    pub figure: u16,
    pub what: &'static str,
    pub value: i64,
    /// The row column or engine constant (with its address) the number comes from.
    pub source: &'static str,
}

/// One lasting spell of a figure as the detail view's portrait shows it (UI-01-81).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortraitEffect {
    /// The spell line, whose `ui_handle` is the icon.
    pub line: u16,
    /// The spell's `CastType1` is 1 (enemy): a debuff; otherwise a buff.
    pub debuff: bool,
}

/// What a landing effect carries (effect data keys 0x1C and 0x1E).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Payload {
    /// A spell cast from the source on each figure it reaches.
    SubSpell(u16),
    /// Physical damage.
    Physical(u16),
}

/// An effect record on its way that does something when it runs out (a missile, a fall, a
/// stone): 0x006DE330 lands it once `start + length < now`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delivery {
    /// It lands in the first effects stage after this tick.
    pub due: u64,
    pub source: u16,
    /// The figure of a direct delivery (key 0x1A), 0 for an area one.
    pub target: u16,
    /// Where an area delivery lands.
    pub at: Cell,
    /// The spell that launched it.
    pub spell: u16,
    pub payload: Payload,
    /// Key 0x33 = 1: to the target alone; otherwise to the 3x3 cells under it.
    pub direct: bool,
    /// Key 0x1D: the hit record shown where it lands (meteor, blizzard, stone hit).
    pub follow_up: Option<u16>,
    /// Physical damage dealt as spell damage (key 0x24 = 0xA0, Spark).
    pub spell_damage: bool,
}

/// The engine's table of cell offsets by distance (built at 0x006C1BA0): the centre, then for
/// each `(a, b)` with `a >= 1, 0 <= b < 85` in order of `a^2 + b^2` (the first found on a tie)
/// the four turns `(a, b), (-b, a), (-a, -b), (b, -a)`; 2,500 such steps. Areas pick cells from
/// its head: the first 9 are the 3x3 square, the first `4 r (r + 1) + 1` a rain's cells.
pub fn spiral() -> &'static [(i16, i16)] {
    static TABLE: OnceLock<Vec<(i16, i16)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut candidates: Vec<(i32, i32, i32)> = (0..85 * 85)
            .map(|k| {
                let a = 1 + k / 85;
                let b = k % 85;
                (a * a + b * b, a, b)
            })
            .collect();
        let mut out = Vec::with_capacity(1 + 4 * 2500);
        out.push((0, 0));
        for _ in 0..2500 {
            let Some((pick, _)) = candidates
                .iter()
                .enumerate()
                .filter(|(_, c)| c.0 != i32::MAX)
                .min_by_key(|(i, c)| (c.0, *i))
            else {
                break;
            };
            let Some(c) = candidates.get_mut(pick) else {
                break;
            };
            let (a, b) = (c.1 as i16, c.2 as i16);
            c.0 = i32::MAX;
            out.extend([(a, b), (-b, a), (-a, -b), (b, -a)]);
        }
        out
    })
}

/// Physical damage a spell's effect record carries onto a **building** (the siege auras' object
/// arm, SPELL-01-33): `0x006DC880` creates the record with a 20-tick delay and the effects
/// stage's object arm (`0x006DCBA0` -> `0x006D6D80`) applies it. It lands like a [`Delivery`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildingHit {
    /// It lands in the first effects stage after this tick.
    pub due: u64,
    pub caster: u16,
    pub building: u16,
    pub damage: u16,
}

/// One row of the spell table (GameData chunk 2002, 76 bytes; SPELL-01-01).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpellRow {
    pub id: u16,
    pub line: u16,
    /// Up to three `{ability, specialisation, level}` requirements.
    pub requirements: [[u8; 3]; 3],
    /// The three bytes after the requirements (bytes 13..16; Remove Curse reads them as a fourth
    /// requirement).
    pub spare: [u8; 3],
    pub mana: u16,
    pub cast_ms: u32,
    pub recast_ms: u32,
    /// Range in cells.
    pub min_range: u16,
    pub max_range: u16,
    /// `CastType1`: see [`relation`].
    pub relation: u8,
    /// `CastType2`: 1 a figure, 4 and 5 a map position.
    pub target_kind: u8,
    /// The handler-specific parameters.
    pub params: [u32; 10],
    pub effect_power: u16,
    pub effect_range: u16,
}

impl SpellRow {
    /// The row size in GameData.
    pub const BYTES: usize = 76;

    /// Decode a 76-byte row; `None` when it is short.
    pub fn from_bytes(b: &[u8]) -> Option<SpellRow> {
        let u16_at =
            |o: usize| -> Option<u16> { Some(u16::from_le_bytes([*b.get(o)?, *b.get(o + 1)?])) };
        let u32_at = |o: usize| -> Option<u32> {
            Some(u32::from_le_bytes([
                *b.get(o)?,
                *b.get(o + 1)?,
                *b.get(o + 2)?,
                *b.get(o + 3)?,
            ]))
        };
        let mut requirements = [[0u8; 3]; 3];
        for (i, req) in requirements.iter_mut().enumerate() {
            for (j, v) in req.iter_mut().enumerate() {
                *v = *b.get(4 + i * 3 + j)?;
            }
        }
        let mut params = [0u32; 10];
        for (i, p) in params.iter_mut().enumerate() {
            *p = u32_at(32 + 4 * i)?;
        }
        Some(SpellRow {
            id: u16_at(0)?,
            line: u16_at(2)?,
            requirements,
            spare: [*b.get(13)?, *b.get(14)?, *b.get(15)?],
            mana: u16_at(16)?,
            cast_ms: u32_at(18)?,
            recast_ms: u32_at(22)?,
            min_range: u16_at(26)?,
            max_range: u16_at(28)?,
            relation: *b.get(30)?,
            target_kind: *b.get(31)?,
            params,
            effect_power: u16_at(72)?,
            effect_range: u16_at(74)?,
        })
    }

    /// `Params[i]`, 0 past the end.
    pub fn param(&self, i: usize) -> u32 {
        self.params.get(i).copied().unwrap_or(0)
    }

    /// `Params[i]` as a damage word (truncated to 16 bits as the handlers do).
    pub fn param16(&self, i: usize) -> u16 {
        (self.param(i) & 0xFFFF) as u16
    }

    /// The recast time in ticks.
    pub fn recast_ticks(&self) -> u64 {
        u64::from(ms_to_ticks(self.recast_ms))
    }

    /// The row asks for a **friendly figure** (`CastType1` 2 friend, `CastType2` 1 figure,
    /// SPELL-01-01): the heals, blessings, buffs and summons. Such a spell is cast at the figure
    /// the bar points at, which is why a cell click needs no target (SPELL-01-30).
    pub fn friend_figure(&self) -> bool {
        self.relation == relation::FRIEND && self.target_kind == 1
    }

    /// Pain level 1 (spell 14, line 18), as the install has it: the stand-in when no GameData
    /// is loaded (tests, tools).
    pub fn pain() -> SpellRow {
        SpellRow {
            id: 14,
            line: 18,
            requirements: [[7, 1, 1], [0; 3], [0; 3]],
            spare: [0; 3],
            mana: 15,
            cast_ms: 1000,
            recast_ms: 2000,
            min_range: 1,
            max_range: 15,
            relation: relation::ENEMY,
            target_kind: 1,
            params: [10, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            effect_power: 100,
            effect_range: 0,
        }
    }
}

/// One row of the spell-line table (chunk 2054; SPELL-01-02).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineRow {
    pub id: u16,
    pub text_id: u16,
    /// The magic school ([`school`]).
    pub school: u8,
    /// The icon handle of the line (`UiHandle`).
    pub ui_handle: String,
    /// The line's lasting spells are auras (`Flags` bit 2, 0x04; 0x0066E3B0 reads it): the
    /// equipment set effects price them apart (ITEM-01-7), and the shipped data sets it on
    /// exactly the aura lines 88..115, 127, 129, 131, 192 and 223..228.
    pub aura: bool,
    /// The line's spells show an icon on a figure's portrait (`Flags` bit 4 = 0x10, 0x0066E470):
    /// the detail view draws one buff or debuff icon per lasting spell of such a line (UI-01-81).
    pub portrait: bool,
}

/// The spell data of an install.
#[derive(Clone, Debug, Default)]
pub struct SpellCatalog {
    rows: BTreeMap<u16, SpellRow>,
    lines: BTreeMap<u16, LineRow>,
    item_spells: BTreeMap<u16, u16>,
    /// Spell **scrolls** -> their spell, through the item-change table (chunk 2013: a scroll
    /// becomes the installed spell item, whose 2018 row names the spell). A third of the spell
    /// family (all of ItemType1 4) has no 2018 row of its own.
    scroll_spells: BTreeMap<u16, u16>,
    /// Item -> its three enchant effect spells (chunk 2014 `{ItemID, slot 1..3, SpellID}`, the
    /// table the engine's weapon-effect loader `0x0066A320` reads into `CGdResource+0x28`; slots
    /// 1..3 are the probed weapon effects of COMBAT-01-03).
    item_effects: BTreeMap<u16, [u16; 3]>,
    unit_spells: BTreeMap<u16, Vec<u16>>,
    /// Race -> (`SensitivityVSBlunt`, `SensitivityVSSlash`) of chunk 2022.
    sensitivity: BTreeMap<u8, (u8, u8)>,
    /// Race -> `Flags` (chunk 2022 byte 9; bit 3 an animal, bit 4 a race whose dead may rise).
    race_flags: BTreeMap<u8, u8>,
}

impl SpellCatalog {
    /// Read chunks 2002 (spells), 2054 (lines), 2018 (item -> spell), 2026 (unit spells) and the
    /// race sensitivities of 2022.
    pub fn from_database(db: &Database) -> Self {
        let mut catalog = SpellCatalog::default();
        if let Some(t) = db.table(2002) {
            for r in t.iter() {
                if let Some(row) = SpellRow::from_bytes(r.bytes()) {
                    catalog.rows.insert(row.id, row);
                }
            }
        }
        if let Some(t) = db.table(2054) {
            for r in t.iter() {
                let b = r.bytes();
                let Some(id) = r.u16("SpellLineID") else {
                    continue;
                };
                let handle = b.get(9..73).unwrap_or(&[]);
                let end = handle.iter().position(|c| *c == 0).unwrap_or(handle.len());
                let ui_handle = handle
                    .get(..end)
                    .map(|h| h.iter().map(|c| char::from(*c)).collect())
                    .unwrap_or_default();
                catalog.lines.insert(
                    id,
                    LineRow {
                        id,
                        text_id: match (b.get(2), b.get(3)) {
                            (Some(lo), Some(hi)) => u16::from_le_bytes([*lo, *hi]),
                            _ => 0,
                        },
                        school: b.get(5).copied().unwrap_or(0),
                        ui_handle,
                        aura: b.get(4).is_some_and(|f| f & 4 != 0),
                        portrait: b.get(4).is_some_and(|f| f & 0x10 != 0),
                    },
                );
            }
        }
        if let Some(t) = db.table(2018) {
            for r in t.iter() {
                if let (Some(item), Some(spell)) = (r.u16("ItemID"), r.u16("SpellID")) {
                    catalog.item_spells.insert(item, spell);
                }
            }
        }
        // A spell **scroll** (ItemType1 4) has no 2018 row: the item-change table 2013 names the
        // installed spell item it becomes when learned (SPELL-01-25), and that item's 2018 row
        // names the spell. Reading only 2018 left every scroll without a spell - the round-47
        // finding's "items read wrong, mostly spells" (all 1,904 scrolls).
        if let Some(t) = db.table(2013) {
            for r in t.iter() {
                let (Some(from), Some(to)) = (r.u16("ItemID"), r.u16("NewItemID")) else {
                    continue;
                };
                if catalog.item_spells.contains_key(&from) {
                    continue;
                }
                if let Some(spell) = catalog.item_spells.get(&to).copied() {
                    catalog.scroll_spells.insert(from, spell);
                }
            }
        }
        if let Some(t) = db.table(2026) {
            for r in t.iter() {
                if let (Some(unit), Some(spell)) = (r.u16("UnitID"), r.u16("SpellID")) {
                    catalog.unit_spells.entry(unit).or_default().push(spell);
                }
            }
        }
        // Chunk 2014: the item's effect (enchant) spells, up to three per item. The engine's own
        // loader `0x0066A320` reads the same 5-byte rows into the `CGdResource+0x28` map that
        // `0x006693B0` (SFSF `g_getWeaponEffects`) serves; only slots 1..3 are the value's three
        // effect words (slot 0 is the item id header; the shipped rows carry slots 1..3 only).
        if let Some(t) = db.table(2014) {
            for r in t.iter() {
                let b = r.bytes();
                let byte = |i: usize| b.get(i).copied();
                let u16_at = |i: usize| -> Option<u16> {
                    Some(u16::from_le_bytes([byte(i)?, byte(i + 1)?]))
                };
                let (Some(id), Some(slot), Some(spell)) = (u16_at(0), byte(2), u16_at(3)) else {
                    continue;
                };
                if (1..=3).contains(&slot) {
                    let slot = usize::from(slot - 1);
                    if let Some(word) = catalog
                        .item_effects
                        .entry(id)
                        .or_insert([0; 3])
                        .get_mut(slot)
                    {
                        *word = spell;
                    }
                }
            }
        }
        if let Some(t) = db.table(2022) {
            for r in t.iter() {
                if let Some(race) = r.u8("CreoID") {
                    catalog.race_flags.insert(race, r.u8("Flags").unwrap_or(0));
                    catalog.sensitivity.insert(
                        race,
                        (
                            r.u8("SensitivityVSBlunt").unwrap_or(100),
                            r.u8("SensitivityVSSlash").unwrap_or(100),
                        ),
                    );
                }
            }
        }
        catalog
    }

    /// Pain alone (line 18, black): what a world without GameData knows.
    pub fn builtin() -> Self {
        let mut catalog = SpellCatalog::default();
        catalog.insert_row(SpellRow::pain());
        catalog.insert_line(LineRow {
            id: 18,
            text_id: 0,
            school: school::BLACK,
            ui_handle: String::new(),
            aura: false,
            portrait: false,
        });
        catalog
    }

    pub fn insert_row(&mut self, row: SpellRow) {
        self.rows.insert(row.id, row);
    }

    pub fn insert_line(&mut self, line: LineRow) {
        self.lines.insert(line.id, line);
    }

    /// Put an item's spell (a spell item's chunk-2018 row; tests, tools). The loader reads 2018
    /// and the scrolls' 2013.
    pub fn insert_item_spell(&mut self, item: u16, spell: u16) {
        self.item_spells.insert(item, spell);
    }

    /// Put an item's effect list (tests); the loader reads chunk 2014.
    pub fn insert_item_effects(&mut self, item: u16, effects: [u16; 3]) {
        self.item_effects.insert(item, effects);
    }

    /// The items with effect spells (chunk 2014) and their three spell words.
    pub fn effect_items(&self) -> impl Iterator<Item = (u16, &[u16; 3])> {
        self.item_effects.iter().map(|(item, e)| (*item, e))
    }

    pub fn row(&self, spell: u16) -> Option<&SpellRow> {
        self.rows.get(&spell)
    }

    pub fn line(&self, line: u16) -> Option<&LineRow> {
        self.lines.get(&line)
    }

    /// Every spell row, in id order.
    pub fn rows(&self) -> impl Iterator<Item = &SpellRow> + '_ {
        self.rows.values()
    }

    /// Every spell line row, in id order.
    pub fn lines(&self) -> impl Iterator<Item = &LineRow> + '_ {
        self.lines.values()
    }

    /// The school of a spell (its line's `MagicBase`), 0 when unknown.
    pub fn school_of(&self, spell: u16) -> u8 {
        self.row(spell)
            .and_then(|r| self.line(r.line))
            .map_or(0, |l| l.school)
    }

    /// The spell an item (a spell scroll or an installed spell item) stands for: chunk 2018's
    /// row, or for a scroll the spell of the item it becomes (chunk 2013 -> 2018; SPELL-01-25).
    pub fn spell_of_item(&self, item: u16) -> Option<u16> {
        self.item_spells
            .get(&item)
            .or_else(|| self.scroll_spells.get(&item))
            .copied()
    }

    /// Every `(item, spell)` pair of chunk 2018, in item order (the installed spell items; the
    /// spell bar's items, not the scrolls).
    pub fn item_spells(&self) -> impl Iterator<Item = (u16, u16)> + '_ {
        self.item_spells.iter().map(|(i, s)| (*i, *s))
    }

    /// Every spell item, scrolls included: 2018's items and the scrolls that change into one
    /// (chunk 2013), by item id. What an item tooltip table and a scroll's tooltip walk.
    pub fn spell_items(&self) -> impl Iterator<Item = (u16, u16)> + '_ {
        let scrolls = self.scroll_spells.iter().map(|(i, s)| (*i, *s));
        self.item_spells
            .iter()
            .map(|(i, s)| (*i, *s))
            .chain(scrolls)
    }

    /// The spells a unit knows (chunk 2026), in the table's order.
    pub fn unit_spells(&self, unit: u16) -> &[u16] {
        self.unit_spells.get(&unit).map_or(&[], Vec::as_slice)
    }

    /// The race's `Flags` byte of chunk 2022 (0 when unknown).
    pub fn race_flags(&self, race: u8) -> u8 {
        self.race_flags.get(&race).copied().unwrap_or(0)
    }

    /// Set a race's `Flags` byte (tests, tools).
    pub fn set_race_flags(&mut self, race: u8, flags: u8) {
        self.race_flags.insert(race, flags);
    }

    /// The race's blunt and slash sensitivity in percent; 100/100 when unknown.
    pub fn sensitivity(&self, race: u8) -> (u8, u8) {
        self.sensitivity.get(&race).copied().unwrap_or((100, 100))
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// The spell job (handler) of a spell line (AddSpell's switch at 0x00728D60, SPELL-01-09); 0 for
/// a line without a handler (the spell is stored and never processed).
pub fn spell_job(line: u16) -> u16 {
    SPELL_JOBS
        .iter()
        .find(|(_, lines)| lines.contains(&line))
        .map_or(0, |(job, _)| *job)
}

/// The lines the spell bar casts on their caster at once, with no target pick (SPELL-01-29,
/// the owner's round-62 row "Self-cast spells"): the auras (`IsAuraSpell` 0x0072AE20's set,
/// [`magic::AURA_LINES`]) and the combat abilities (`IsCombatAbility` 0x0072AFB0's set - the
/// group abilities of lines 148..158 and the late arts 220..222). Every other spell - the
/// bolts, the heals, the single-target blessings - takes a target as before.
pub fn is_self_cast(line: u16) -> bool {
    matches!(line, 148..=158 | 220..=222) || magic::AURA_LINES.contains(&line)
}

/// The spell job of the Summon handler (0x007499B0, SPELL-01-09's job 23). Its lines are the
/// summons (Summon Goblin/Skeleton/Spectre, the elementals, the golems, the treewrath, the blade,
/// Transform Wolf/Bear): their rows ask for a friendly figure (CastType 2/1) and the handler puts
/// the creature by the **caster** whatever the target (0x007499B0 reads only the caster, +0x5F),
/// so the bars cast them at the selected figure under the general friendly-figure rule
/// (`SpellRow::friend_figure`, SPELL-01-30; round 68 handled only this family, SPELL-01-27).
/// [`spell_job`] answers 23 for them; no separate predicate is needed.
pub const SUMMON_JOB: u16 = 23;

/// `(spell job, lines)` of SPELL-01-09.
const SPELL_JOBS: &[(u16, &[u16])] = &[
    (1, &[1, 159, 234]),
    (2, &[2, 45, 166]),
    (3, &[3]),
    (4, &[5]),
    (5, &[7]),
    (6, &[6]),
    (7, &[85]),
    (8, &[14, 235]),
    (9, &[10]),
    (10, &[87]),
    (11, &[4]),
    (12, &[9]),
    (13, &[16]),
    (14, &[18, 240]),
    (15, &[21, 167]),
    (16, &[11]),
    (17, &[13, 239]),
    (18, &[12]),
    (19, &[15]),
    (20, &[19, 231]),
    (21, &[17]),
    (22, &[22]),
    (
        23,
        &[
            20, 29, 31, 33, 92, 106, 109, 133, 136, 141, 188, 198, 203, 206, 209,
        ],
    ),
    (24, &[25]),
    (25, &[23]),
    (26, &[24]),
    (27, &[28]),
    (28, &[32]),
    (29, &[34]),
    (30, &[83]),
    (31, &[35]),
    (32, &[36]),
    (33, &[37]),
    (34, &[38]),
    (35, &[39]),
    (36, &[40]),
    (37, &[41]),
    (38, &[43]),
    (39, &[44]),
    (40, &[48]),
    (41, &[49]),
    (42, &[47]),
    (43, &[50]),
    (44, &[51]),
    (45, &[52]),
    (46, &[53]),
    (47, &[54]),
    (48, &[56]),
    (49, &[58, 230]),
    (50, &[60]),
    (51, &[61]),
    (52, &[30]),
    (55, &[62]),
    (56, &[64]),
    (57, &[65]),
    (58, &[66]),
    (59, &[67, 232]),
    (60, &[68]),
    (61, &[79]),
    (62, &[72]),
    (63, &[70]),
    (64, &[75]),
    (65, &[73]),
    (66, &[69, 238]),
    (67, &[74]),
    (68, &[76]),
    (69, &[46]),
    (70, &[86]),
    (71, &[81]),
    (72, &[55]),
    (
        73,
        &[
            88, 89, 91, 94, 95, 97, 98, 102, 103, 104, 107, 110, 111, 113, 114, 115, 127, 129, 131,
            192, 223, 225, 226, 227, 228,
        ],
    ),
    (74, &[99]),
    (75, &[101]),
    (76, &[100]),
    (77, &[90]),
    (78, &[117]),
    (79, &[118]),
    (80, &[116]),
    (81, &[105]),
    (82, &[96]),
    (83, &[112]),
    (84, &[108]),
    (85, &[134, 137, 142]),
    (86, &[139, 236]),
    (87, &[135]),
    (88, &[138]),
    (89, &[125]),
    (90, &[130]),
    (91, &[132]),
    (92, &[126]),
    (93, &[123]),
    (94, &[120]),
    (95, &[122, 237]),
    (96, &[143]),
    (97, &[144]),
    (98, &[145]),
    (99, &[119]),
    (100, &[82]),
    (101, &[140]),
    (102, &[146]),
    (103, &[147]),
    (104, &[63]),
    (105, &[148]),
    (106, &[149]),
    (107, &[150]),
    (108, &[151]),
    (109, &[152]),
    (110, &[153]),
    (111, &[154]),
    (112, &[155]),
    (113, &[156]),
    (114, &[157]),
    (115, &[158]),
    (116, &[160]),
    (117, &[128]),
    (118, &[161]),
    (119, &[162]),
    (120, &[163]),
    (121, &[164]),
    (122, &[93]),
    (123, &[165]),
    (124, &[124]),
    (126, &[168]),
    (127, &[169]),
    (128, &[170]),
    (129, &[171]),
    (130, &[172]),
    (131, &[173]),
    (132, &[174]),
    (133, &[178]),
    (134, &[175]),
    (135, &[179]),
    (136, &[176]),
    (137, &[180]),
    (138, &[177]),
    (139, &[181]),
    (140, &[183]),
    (141, &[182]),
    (142, &[184]),
    (143, &[185]),
    (144, &[187]),
    (145, &[229]),
    (146, &[194]),
    (147, &[197]),
    (148, &[200]),
    (149, &[207]),
    (150, &[219]),
    (151, &[186]),
    (152, &[195]),
    (153, &[191]),
    (154, &[215]),
    (155, &[210]),
    (156, &[216]),
    (157, &[199, 233]),
    (158, &[220]),
    (159, &[221]),
    (160, &[222]),
    (161, &[218]),
    (
        162,
        &[190, 193, 196, 201, 202, 204, 205, 208, 212, 214, 217],
    ),
    (163, &[189]),
    (164, &[211]),
    (165, &[241]),
    (166, &[213]),
];

/// Spell job ids (SFSF `GdSpellJob`).
pub mod job {
    pub const FIRE_BURST: u16 = 1;
    pub const HEALING: u16 = 2;
    pub const ICE_STRIKE: u16 = 8;
    pub const FREEZE: u16 = 12;
    pub const PAIN: u16 = 14;
    pub const THORN_SHIELD: u16 = 42;
    pub const THORNS: u16 = 51;
    pub const MANA_DRAIN: u16 = 60;
    pub const SHOCK: u16 = 66;
    pub const ROCK_BULLET: u16 = 86;
}

/// Spell lines whose spells reflect a melee blow onto the attacker: Thorn Shield 0x2F and its
/// relatives (deal_damage 0x006F4A57 step 3).
const REFLECTING_LINES: [u16; 5] = [0x0C, 0x0F, 0x2F, 0xAF, 0xB3];
/// The six target unit ids Rock Bullet takes a tenth of the damage from (0x00745467's switch:
/// 0x8BC, 0x8BE, 0x8BF, 0x8C4, 0x8C5, 0x8C9 - the siege-body units, SPELL-01-22).
const ROCK_BULLET_TENTH_UNITS: [u16; 6] = [0x8BC, 0x8BE, 0x8BF, 0x8C4, 0x8C5, 0x8C9];
/// The unit whose death rings damage around it (0x006FA035, `Eng_Figure_Combat`).
const DEATH_RING_UNIT: u16 = 0x50E;
/// Remediless (line 0x29): a figure carrying it cannot be healed (0x0073C070).
pub(crate) const REMEDILESS_LINE: u16 = 0x29;
/// The twelve spell lines whose slots several figures carry, the "area shapes" of
/// SPELL-01-T2: Fog (10), Illuminate (0x0B), Acid Cloud (0x4B), War Cry / Patronize / Endurance
/// (0x94, 0x96, 0x97), area Roots (0xBB), Area of Darkness (0xC8), Freeze Area (0xCF), Feet of
/// Clay (0xD2), area Hypnotize (0xD7) and Confuse Area (0xD8). The death cleanup
/// (`0x00700A1E` -> `0x0072ABC0` -> `0x0072AD90`, a fixed comparison chain) keeps exactly these
/// slots when a figure carrying them dies; every other line is ended (SPELL-01-43).
pub const SHARED_SLOT_LINES: [u16; 12] = [
    10, 11, 0x4B, 0x94, 0x96, 0x97, 0xBB, 0xC8, 0xCF, 0xD2, 0xD7, 0xD8,
];

/// The lines whose EndSpell arm (0x0074B0A0) is `Done(slot, 1)` alone while living figures still
/// need the slot: the eleven chains (their first target carries the slot) and the area curses and
/// blessings. The carrier's death takes the slot off its list and the spell runs on. For the area
/// lines the engine's own loop 0x00700A1E never gets past the entry (their target is a cell, so
/// Done unlinks nobody); no unit, item or aura of the shipped data casts one, so only a mod meets
/// them here (SPELL-01-43).
pub const KEPT_SLOT_LINES: [u16; 19] = [
    0xBE, 0xC1, 0xC4, 0xC9, 0xCA, 0xCC, 0xCD, 0xD0, 0xD4, 0xD6, 0xD9, 0x11, 0x25, 0x26, 0x27, 0x28,
    0x31, 0x33, 0x35,
];

/// A spell's source or target: `kind` 1 is a figure, 4 and 5 are map positions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpellTarget {
    pub kind: u8,
    pub figure: u16,
    pub x: u16,
    pub y: u16,
}

impl SpellTarget {
    /// The figure `index`.
    pub fn figure(index: u16) -> Self {
        SpellTarget {
            kind: 1,
            figure: index,
            x: 0,
            y: 0,
        }
    }

    /// The map position `cell` (target kind 4).
    pub fn cell(cell: Cell) -> Self {
        SpellTarget {
            kind: 4,
            figure: 0,
            x: cell.x,
            y: cell.y,
        }
    }

    pub(crate) fn figure_index(&self) -> Option<u16> {
        (self.kind == 1 && self.figure != 0).then_some(self.figure)
    }
}

/// One slot of the spell table (27 bytes in the engine; SPELL-01-08).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpellSlot {
    /// The slot's own index in the table (1..=[`SPELL_CAPACITY`]). The table writes it when the
    /// slot enters and when a save restores it; it is not part of the engine's 27-byte record, it
    /// is the record's address. The effects a slot spawns carry it as their tag (field 0x11,
    /// 0x00729B30), so the spell's end stops them (0x0074B030, SPELL-01-46).
    pub index: u16,
    /// Ticks until the handler runs again.
    pub to_do: u16,
    pub spell: u16,
    pub line: u16,
    /// The handler ([`spell_job`]).
    pub job: u16,
    pub source: SpellTarget,
    pub target: SpellTarget,
    /// The slot's spell data by key ([`key`]); a key never written reads 0.
    pub xdata: BTreeMap<u8, u32>,
    /// [`slot_flags`].
    pub flags: u8,
}

impl SpellSlot {
    /// The value of a spell-data key, 0 when never written.
    pub fn get(&self, key: u8) -> u32 {
        self.xdata.get(&key).copied().unwrap_or(0)
    }
}

/// The spell table (CGdSpell).
#[derive(Clone, Debug, Default)]
pub struct SpellTable {
    slots: BTreeMap<u16, SpellSlot>,
    max_used: u16,
    /// Each figure's spell list: the slots linked to it (its target's, and an area spell's on
    /// every figure it holds), oldest first.
    lists: BTreeMap<u16, Vec<u16>>,
    /// Effects in flight that land with a sub-spell or damage, in launch order.
    pub deliveries: Vec<Delivery>,
    /// Effect records in flight onto a building (the siege auras' object arm, SPELL-01-33).
    pub building_hits: Vec<BuildingHit>,
    /// Record [`SpellNote`]s (a proof run's log).
    pub notes_on: bool,
    pub notes: Vec<SpellNote>,
    /// Corpses a Raise Dead used and the figures it raised (record byte 0x1F9 bit 2).
    pub raised: std::collections::BTreeSet<u16>,
    /// The figures each chain has reached, by slot (0x00731510's list).
    pub chains: BTreeMap<u16, Vec<u16>>,
    /// The minimap pings of Detect Magic / Detect Metal since the last read.
    pub detections: Vec<Detection>,
}

impl SpellTable {
    pub fn get(&self, index: u16) -> Option<&SpellSlot> {
        self.slots.get(&index)
    }

    fn get_mut(&mut self, index: u16) -> Option<&mut SpellSlot> {
        self.slots.get_mut(&index)
    }

    /// The live slots in index order.
    pub fn iter(&self) -> impl Iterator<Item = (u16, &SpellSlot)> {
        self.slots.iter().map(|(i, s)| (*i, s))
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// The highest index ever used.
    pub fn max_used(&self) -> u16 {
        self.max_used
    }

    /// The slots on `figure`, oldest first.
    pub fn on_figure(&self, figure: u16) -> &[u16] {
        self.lists.get(&figure).map_or(&[], Vec::as_slice)
    }

    fn lowest_free(&self) -> Option<u16> {
        (1..=SPELL_CAPACITY).find(|i| !self.slots.contains_key(i))
    }

    /// Link `slot` into `figure`'s spell list (0x006F673A), once.
    pub(crate) fn link(&mut self, figure: u16, slot: u16) {
        let list = self.lists.entry(figure).or_default();
        if !list.contains(&slot) {
            list.push(slot);
        }
    }

    /// Take `slot` off `figure`'s list (0x006FAD57); `true` when it was there.
    pub(crate) fn unlink(&mut self, figure: u16, slot: u16) -> bool {
        let Some(list) = self.lists.get_mut(&figure) else {
            return false;
        };
        let before = list.len();
        list.retain(|i| *i != slot);
        let removed = list.len() != before;
        if list.is_empty() {
            self.lists.remove(&figure);
        }
        removed
    }

    /// A fixture slot (tests only): put a slot with `line` in the table and link it to `figure`
    /// the way a cast does. No engine address - a test helper.
    #[cfg(test)]
    pub(crate) fn fixture_slot(&mut self, figure: u16, index: u16, line: u16) {
        self.slots.insert(
            index,
            SpellSlot {
                index,
                spell: 1,
                line,
                ..SpellSlot::default()
            },
        );
        self.max_used = self.max_used.max(index);
        self.link(figure, index);
    }

    /// The figures whose list holds `slot`, in figure order.
    pub fn holders(&self, slot: u16) -> Vec<u16> {
        self.lists
            .iter()
            .filter(|(_, l)| l.contains(&slot))
            .map(|(f, _)| *f)
            .collect()
    }
}

/// Why a cast order was refused ([`World::can_cast`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastError {
    UnknownSpell,
    /// The spell's job has no handler here ([`IMPLEMENTED_JOBS`]). None of the 3456 spell rows of
    /// the install reaches it (a headless walk over the spell table, 2026-11-23), so it only
    /// guards a job id the table might gain.
    NotImplemented,
    NoCaster,
    /// The target is missing, dead or not a valid spell target.
    BadTarget,
    /// The relation is wrong (an enemy spell at a friend or the reverse).
    WrongRelation,
    /// Message 0x21.
    NotEnoughMana,
    /// The spell (or the global cooldown) has not recharged.
    Recharging,
    /// The caster carries a silencing spell (lines 0x48, 0xD8).
    Silenced,
}

/// The chance in percent that `target` resists a spell of `school` from `source` (0x00717BA0,
/// SPELL-01-12), at the game's `difficulty` (RACE-01-18: base 50 for a player-owned target at
/// difficulty 1, 0 for an NPC target at difficulty 1, 5 for a player-owned target at difficulty 2,
/// 15 otherwise). `shelter_scale` is `Params[1]` of a Shelter-line spell (0x96, 0x9A) the target
/// carries, when it has one: the resist stat is scaled by it (`r * Params[1] / 100`, u16).
pub fn resist_chance(
    source: &Figure,
    target: &Figure,
    spell_school: u8,
    difficulty: u8,
    shelter_scale: Option<u32>,
) -> u16 {
    let stats = &target.stats;
    let r = match spell_school {
        school::FIRE => stats.get(AttributeId::ResistFire).max(),
        school::ICE => stats.get(AttributeId::ResistIce).max(),
        school::BLACK => stats.get(AttributeId::ResistBlack).max(),
        school::MIND => stats.get(AttributeId::ResistMind).max(),
        school::ELEMENTAL => stats
            .get(AttributeId::ResistFire)
            .max()
            .min(stats.get(AttributeId::ResistIce).max()),
        _ => 0,
    };
    // The floor is applied before the shelter scaling (the engine floors inside the school
    // switch, then multiplies).
    let mut r = u32::from(r).max(15);
    if let Some(scale) = shelter_scale {
        r = (r * scale / 100).min(0xFFFF);
    }
    let base: u32 = match difficulty {
        1 if target.owner != 0 => 50,
        1 => 0,
        2 if target.owner != 0 => 5,
        _ => 15,
    };
    let (src_level, tgt_level) = (u32::from(source.level), u32::from(target.level));
    let v = if tgt_level < src_level {
        base.saturating_sub(src_level - tgt_level)
    } else {
        base + 5 * (tgt_level - src_level)
    };
    let chance = match r {
        0..=30 => v * r / 30,
        31..=70 => v * r / 35,
        71..=120 => v * r / 40,
        121..=180 => v * r / 45,
        181..=250 => v * r / 50,
        251..=500 => v * 5,
        _ => 100,
    };
    u16::try_from(chance.min(100)).unwrap_or(100)
}

/// The engine's distance between two cells for flight times (0x00699EB0): the longer axis plus
/// 13/32 of the shorter one.
pub fn flight_distance(a: crate::figure::Cell, b: crate::figure::Cell) -> u32 {
    let dx = u32::from(a.x.abs_diff(b.x));
    let dy = u32::from(a.y.abs_diff(b.y));
    let (long, short) = if dx < dy { (dy, dx) } else { (dx, dy) };
    long + ((short * 13) >> 5)
}

/// The damage factor of a spell or a thorn blow against `target`, scaled by 10,000 (the spell
/// arm of 0x00717070): `10,000,000 / (armour + 100)`, split by the target race's blunt and
/// slash sensitivities with a "sharpness" of 100 for Thorns (line 0x3D) and arrow towers (0x8F),
/// 0 for everything else. At difficulty 2 an ownerless caster's quotient rises by 30 %
/// (`10,000,000 * 130 / 100`) — the same rule the weapon arms apply to an ownerless attacker
/// (RACE-01-18), and it acts on the spell arm too, before the armour divide.
pub fn spell_damage_factor(
    line: u16,
    target: &Figure,
    sensitivity: (u8, u8),
    monster_boost: bool,
) -> u64 {
    let mut q = 10_000_000u64;
    if monster_boost {
        q = q * 130 / 100;
    }
    let q = q / (u64::from(target.stats.armor.max()) + 100);
    let sharp: u64 = if matches!(line, 0x3D | 0x8F) { 100 } else { 0 };
    let q2 = q * sharp / 100;
    let (blunt, slash) = (u64::from(sensitivity.0), u64::from(sensitivity.1));
    ((q - q2) * blunt / 100 + q2 * slash / 100 + 5) / 10
}

/// Whether a figure can carry a spell (0x006FE704): its job record's kind is not one of
/// 6, 7, 22..=24 and 30, and a figure of kind 15 is not in one of the jobs 68, 69, 134 and 135
/// (SPELL-01-47).
pub fn valid_spell_target(f: &Figure) -> bool {
    let kind = f.job.task;
    !matches!(kind, 6 | 7 | 22..=24 | 30)
        && !(kind == 15 && matches!(f.job.id.0, 68 | 69 | 134 | 135))
}

/// The tail both provoke gates share (0x00729C90, and the hate block of 0x006F4A57): a target in
/// job 38, or walking in mode 1, takes nobody into its hate table.
pub(crate) fn ignores_provocation(target: &Figure) -> bool {
    target.job.id.0 == 38 || target.job.walking_mode == 1
}

/// A spell aimed at a map position (`CastType2` 4 or 5: areas, rains, waves).
pub fn is_position_spell(row: &SpellRow) -> bool {
    matches!(row.target_kind, 4 | 5)
}

/// Alive in the engine's sense (0x005BE4D0): a used slot without the dead or reserved bits.
pub(crate) fn alive(f: &Figure) -> bool {
    !f.is_free() && f.flags & (figure_flags::DEAD | figure_flags::RESERVED_ONLY) == 0
}

/// Whether `figure` carries another live spell of any line in `lines` but `except`
/// (0x006FD939's walk of the figure's spell list).
fn other_spell_of(table: &SpellTable, figure: u16, except: u16, lines: &[u16]) -> bool {
    table.on_figure(figure).iter().any(|i| {
        *i != except
            && table
                .get(*i)
                .is_some_and(|s| s.spell != 0 && lines.contains(&s.line))
    })
}

/// The live slots of `line` on `figure`, oldest first, `except` left out (0x006FD939).
fn older_spells_of(table: &SpellTable, figure: u16, except: u16, line: u16) -> Vec<u16> {
    table
        .on_figure(figure)
        .iter()
        .copied()
        .filter(|i| {
            *i != except
                && table
                    .get(*i)
                    .is_some_and(|s| s.spell != 0 && s.line == line)
        })
        .collect()
}

/// Whether a figure's spells are its unit row's: every unit figure except a hero (kind 9) and the
/// avatar (kind 10), whose spells are their character's.
pub(crate) fn has_unit_spells(f: &Figure) -> bool {
    !f.is_free()
        && f.unit_id != 0
        && !matches!(
            f.job.task,
            crate::figure::KIND_HERO | crate::figure::KIND_AVATAR
        )
}

impl World {
    // ---- the spell book ------------------------------------------------------------------

    /// The spells `figure` can cast, in its spell bar's order.
    pub fn spellbook(&self, figure: u16) -> &[u16] {
        self.handlers
            .spellbooks
            .get(&figure)
            .map_or(&[], Vec::as_slice)
    }

    /// Give `figure` its spells.
    pub fn set_spellbook(&mut self, figure: u16, spells: Vec<u16>) {
        self.handlers.spellbooks.insert(figure, spells);
    }

    /// The spells of a unit of `unit`'s row at a figure's `level` and `race` as the creation
    /// finaliser 0x00700C45 leaves them in the action slots: for a figure of races 0..=6 every row
    /// spell of chunk 2026 becomes `best_spell_of_line(spell, level)` (0x006F7C2B -> 0x0066DE20),
    /// and a spell with no row in reach is left out (the engine's slot then holds spell 0, which
    /// nothing casts). Races 7 and above keep the row's spells: 0x00700C45 has just stamped the
    /// kind 11, so its second way into 0x006F7C2B (kind 12) is never taken there. A world without
    /// a level table (a fixture) cannot ask for a rank and keeps the row's spells too.
    pub fn unit_spells_for(&self, unit: u16, level: u8, race: u8) -> Vec<u16> {
        let row = self
            .handlers
            .spells
            .unit_spells(unit)
            .iter()
            .copied()
            .filter(|s| *s != 0);
        if race >= 7 || self.xp.catalog.is_none() {
            return row.collect();
        }
        row.filter_map(|spell| self.best_spell_of_line(spell, level))
            .collect()
    }

    /// The spells a figure without a book fights with: `unit_spells_for` of its unit, level and
    /// race. A figure of the world has its book from its creation ([`World::insert`]); this is
    /// the answer for one made before the world had its spell table.
    pub fn figure_unit_spells(&self, figure: u16) -> Vec<u16> {
        let Some(f) = self.figure(figure) else {
            return Vec::new();
        };
        self.unit_spells_for(f.unit_id, f.level, f.race)
    }

    /// The spell part of the creation finaliser 0x00700C45 for `figure`: a unit figure gets its
    /// unit's spells at the level and race it has **now**, whatever it carried before. Called when
    /// a figure comes into the world and when a script changes its unit (0x006FCCB1); a later
    /// level or race change leaves the slots alone, as 0x006F7C2B has no other caller. A hero's
    /// and the avatar's spells come from their character (SPELL-01-25), not from here.
    pub fn give_unit_spells(&mut self, figure: u16) {
        self.handlers.spellbooks.remove(&figure);
        let Some(f) = self.figure(figure).filter(|f| has_unit_spells(f)) else {
            return;
        };
        let (unit, level, race) = (f.unit_id, f.level, f.race);
        if self.handlers.spells.unit_spells(unit).is_empty() {
            return;
        }
        let spells = self.unit_spells_for(unit, level, race);
        self.handlers.spellbooks.insert(figure, spells);
    }

    /// Give every figure without a spell book the spells it was created with: a unit figure its
    /// unit's spells at its level (`figure_unit_spells`; only a figure that was there before the
    /// world had its spell table still needs them), a summoned hero (kind 9) its character's
    /// memorised bar (DB `0x7DB`, SPELL-01-25) or, without one, its creature's spells (chunk 2067)
    /// and the memory they install. Ours runs it at the map build and at the save restore. A book
    /// that is already there (the creation's, a summon's, a save's action slots) is kept.
    pub fn learn_unit_spells(&mut self) {
        let units: Vec<(u16, u16, u8, u8)> = self
            .figures()
            .filter(|(_, f)| has_unit_spells(f))
            .map(|(i, f)| (i, f.unit_id, f.level, f.race))
            .collect();
        for (index, unit, level, race) in units {
            // A figure whose record's action slots carry spell actions takes its bar from them
            // (the original's bar lives in the slots, SPELL-01-50); an older save of ours and a
            // map-built figure with weapon actions only take the unit row's spells at its level.
            let from_slots = self.figure(index).and_then(|f| {
                f.actions
                    .iter()
                    .any(|a| a.is_spell() && a.id != 0)
                    .then(|| actions::book_and_recasts(&f.actions).0)
            });
            let spells = match from_slots {
                Some(book) => book,
                None => self.unit_spells_for(unit, level, race),
            };
            if !spells.is_empty() {
                self.handlers.spellbooks.entry(index).or_insert(spells);
            }
            // A map-built figure's weapon slots are the engine's creation list (0x006FF9F5); once
            // the book is learned the spell actions follow them in the slots (0x00700C45), so a
            // save's record and the world agree on the bar.
            let initial = self.figure(index).map(|f| {
                if f.actions
                    .iter()
                    .all(|a| *a == actions::FigureAction::empty())
                {
                    Some(actions::weapon_actions(
                        f,
                        f.job.task == crate::figure::KIND_AVATAR,
                    ))
                } else {
                    None
                }
            });
            if let Some(Some(slots)) = initial {
                if let Some(f) = self.figure_mut(index) {
                    f.actions = slots;
                }
            }
            self.refresh_unit_actions(index);
        }
        // A summoned hero is not a unit figure: its book is its character's (a load restores the
        // memory `0x7DB` but no book, so a loaded game's hero showed no spells until it was
        // re-summoned - r64).
        let heroes: Vec<(u16, u16, u8)> = self
            .figures()
            .filter(|(_, f)| !f.is_free() && f.job.task == crate::figure::KIND_HERO)
            .filter_map(|(i, _)| {
                let (player, slot) = self.hero_slot_of(i)?;
                Some((i, player, slot))
            })
            .collect();
        for (index, player, slot) in heroes {
            let character = slot.saturating_add(1);
            if self.handlers.spellbooks.contains_key(&index) {
                // A book that is already there (a summon's, a load's) is kept; the character-sheet
                // sync still adds the hero's own arts (`hero_ability_spells`, 0x00630340), which
                // needs the character's memory to rebuild the bar from.
                if self.has_spell_memory(player, character) {
                    self.hero_ability_spells(player, slot, index);
                }
                continue;
            }
            let spells = self
                .heroes
                .records
                .get(&(player, slot))
                .and_then(|r| {
                    self.heroes
                        .catalog
                        .as_ref()
                        .and_then(|c| c.creature(r.creo))
                })
                .map(|c| c.spells.clone())
                .unwrap_or_default();
            if !spells.is_empty() {
                self.set_spellbook(index, spells.clone());
            }
            self.hero_spell_memory(player, slot, index, &spells);
        }
    }

    /// Install the combat arts a hero's trained abilities grant (0x00624630, the character-sheet
    /// sync 0x00630340 and the trainer 0x00626770).
    ///
    /// The engine walks the ten ability slots in order and, for every level from 1 up to the
    /// slot's level, looks the level up in its combat-art table; an art that is not in the spell
    /// book yet is put on its lowest free book slot (page 9). Magic-school slots (abilities 4..7)
    /// have no table entry. The trainer calls with the flag **1**, which also writes the art into
    /// the spell memory (the bar); the sheet sync passes 0 and writes the book alone. Ours notifies
    /// on both paths: the memorise handler's own list 0x0062F070 refuses a drag of these eleven
    /// arts, so an art the sync only booked could never reach the bar. Returns the items this call
    /// added, in the order the engine's pass visits them.
    pub fn learn_ability_spells(&mut self, owner: u16) -> Vec<u16> {
        let slots: Vec<[u8; 3]> = self
            .xp
            .abilities(owner)
            .map(<[[u8; 3]]>::to_vec)
            .unwrap_or_default();
        let mut known: BTreeSet<u16> = self.known_spell_items(owner).into_iter().collect();
        let mut learned = Vec::new();
        for [ability, _specialisation, level] in slots {
            for reached in 1..=level {
                if let Some(item) = combat_art_item(ability, reached) {
                    if known.insert(item) {
                        learned.push(item);
                    }
                }
            }
        }
        if learned.is_empty() {
            return learned;
        }
        // The book lives on inventory page 9; the item is already installed (the engine puts it
        // there directly, not through a scroll), so only the slot matters.
        let mut inventory = self.loot.inventory(owner).cloned().unwrap_or_default();
        for item in &learned {
            inventory.put(*item, 1, crate::spellmemory::BOOK_PAGE, |i| {
                self.page_of_item(i)
            });
        }
        self.loot.set_inventory(owner, inventory);
        // 0x00624630's memory write: a dense ten-cell memory, the first free cell per art (the
        // engine's row carries the book slot; a hole would leave the first art uncastable).
        let mut memory = self.spell_memory(owner, 0);
        let mut changed = false;
        for item in &learned {
            if memory.contains(item) {
                continue;
            }
            if let Some(cell) = memory.iter_mut().find(|held| **held == 0) {
                *cell = *item;
                changed = true;
            }
        }
        if changed {
            let figure = self
                .figures()
                .find(|(_, f)| f.owner == owner && f.job.task == crate::figure::KIND_AVATAR)
                .map(|(slot, _)| slot);
            self.set_spell_memory(owner, 0, figure, memory);
        }
        learned
    }

    /// The character-sheet sync the engine runs when the player's game begins (message `0x1F46`
    /// from `CAppSession::Trigger` 0x005BB7E0 -> the session send -> dispatch 0x00630DA0 case
    /// `0x1F46` -> 0x00628320 -> the sheet sync 0x00630340). The pass walks the character's ten
    /// ability slots and calls the auto-learn for **every level from 1 to the slot's level**, so
    /// a hero that starts with a trained combat line holds that line's level-1 art from the first
    /// tick. Without it the art only arrived with the next level-up's sync, which is what the
    /// owner saw (a level-1 heavy fighter's spell book empty until level 2). Idempotent: a book
    /// that already holds an art gains nothing.
    pub fn start_sheet_sync(&mut self, owner: u16) -> Vec<u16> {
        self.learn_ability_spells(owner)
    }

    /// Whether a book that already holds an art its ability slots grant would gain nothing from
    /// [`World::start_sheet_sync`] - what the shell asks before it reports a repaired save.
    pub fn misses_ability_spells(&self, owner: u16) -> bool {
        let known: BTreeSet<u16> = self.known_spell_items(owner).into_iter().collect();
        self.xp
            .abilities(owner)
            .unwrap_or(&[])
            .iter()
            .filter(|[ability, _spec, level]| *ability != 0xFF && *level != 0)
            .any(|[ability, _spec, level]| {
                (1..=*level).any(|reached| {
                    combat_art_item(*ability, reached).is_some_and(|item| !known.contains(&item))
                })
            })
    }

    // ---- the cast test -------------------------------------------------------------------

    /// The cast test of an order (0x006F8C06, SPELL-01-04): the spell is known and handled, the
    /// target is alive, a valid spell target and of the right relation, the caster has the
    /// mana, and the spell has recharged. Range is not tested (the order walks into range).
    pub fn can_cast(&self, caster: u16, spell: u16, target: u16) -> Result<(), CastError> {
        let row = self
            .handlers
            .spells
            .row(spell)
            .ok_or(CastError::UnknownSpell)?;
        let c = self.caster_may_cast(caster, spell, row)?;
        let t = self
            .figure(target)
            .filter(|f| alive(f) && valid_spell_target(f))
            .ok_or(CastError::BadTarget)?;
        // A spell aimed at a map position is cast at the figure's cell; the relation is a figure
        // spell's test only (0x006F8C06, target kind 4/5).
        if is_position_spell(row) {
            return Ok(());
        }
        let ok = match row.relation {
            relation::ENEMY => target != caster && self.enemies(c, t),
            relation::FRIEND => target == caster || !self.enemies(c, t),
            _ => true,
        };
        if !ok {
            return Err(CastError::WrongRelation);
        }
        Ok(())
    }

    /// The cast test of an order at a map position (target kind 4/5): the caster's part of
    /// [`World::can_cast`]; range is not tested (the order walks into range).
    pub fn can_cast_at(&self, caster: u16, spell: u16, _at: Cell) -> Result<(), CastError> {
        let row = self
            .handlers
            .spells
            .row(spell)
            .ok_or(CastError::UnknownSpell)?;
        self.caster_may_cast(caster, spell, row).map(|_| ())
    }

    /// The figure arm of the cast gate's range test (SPELL-01-04 step 2, `0x006F8C06` with its
    /// `check_range` argument set - the leg at `0x006F8D2A`): a look is cast from the **target's**
    /// cell at the row's `[MinRange, MaxRange]` with a figure's eye (`0x00750C25`, eye 0xAF), and
    /// the **caster's** cell must carry that look's id (`0x00750B96` compares the two cells'
    /// look-field ids `0x006D20E0`). It is a sight test, not a distance test: a figure behind a
    /// wall or across water the look cannot reach fails it, one in plain view at any distance
    /// inside the range passes.
    pub fn cast_reach_ok(&self, caster: u16, target: u16, row: &SpellRow) -> bool {
        let (Some(c), Some(t)) = (self.figure(caster), self.figure(target)) else {
            return false;
        };
        self.sight_field(t.cell, row.max_range, row.min_range, crate::ai::EYE)
            .sees(c.cell)
    }

    /// The caster's part of the cast test: the handler, alive, not silenced, the mana, the
    /// recharge.
    fn caster_may_cast(
        &self,
        caster: u16,
        spell: u16,
        row: &SpellRow,
    ) -> Result<&Figure, CastError> {
        if !IMPLEMENTED_JOBS.contains(&spell_job(row.line)) {
            return Err(CastError::NotImplemented);
        }
        let c = self
            .figure(caster)
            .filter(|f| alive(f))
            .ok_or(CastError::NoCaster)?;
        if self.has_spell_line(caster, 0x48) || self.has_spell_line(caster, 0xD8) {
            return Err(CastError::Silenced);
        }
        if !self.handlers.no_mana
            && c.stats.mana.current() < i32::from(self.handlers.spells.mana_cost(c, row))
        {
            return Err(CastError::NotEnoughMana);
        }
        if self.recharging(caster, spell) {
            return Err(CastError::Recharging);
        }
        Ok(c)
    }

    /// Order a cast after the cast test (INPUT-01-08): `Err` leaves the figure as it was. A
    /// spell aimed at a map position is ordered at the target figure's cell.
    pub fn try_order_cast(
        &mut self,
        caster: u16,
        spell: u16,
        target: u16,
    ) -> Result<(), CastError> {
        self.can_cast(caster, spell, target)?;
        self.end_running_aura(caster, spell);
        let position = self
            .handlers
            .spells
            .row(spell)
            .filter(|r| is_position_spell(r))
            .and_then(|_| self.figure(target).map(|f| f.cell));
        match position {
            Some(cell) => self.order_cast_at(caster, spell, cell),
            None => self.order_cast(caster, spell, target),
        }
        Ok(())
    }

    /// Order a cast of `spell` at the map position `at` (INPUT-01-08 with a position target: the
    /// job record's target is kind 4 and the cell).
    pub fn order_cast_at(&mut self, index: u16, spell: u16, at: Cell) {
        let _ = self.issue(
            index,
            crate::orders::Order::Cast {
                spell,
                target: crate::orders::CastTarget::Ground(at),
            },
            crate::orders::OrderMode::Now,
        );
    }

    /// Order a cast at a map position after the cast test.
    pub fn try_order_cast_at(
        &mut self,
        caster: u16,
        spell: u16,
        at: Cell,
    ) -> Result<(), CastError> {
        self.can_cast_at(caster, spell, at)?;
        self.end_running_aura(caster, spell);
        self.order_cast_at(caster, spell, at);
        Ok(())
    }

    /// Queue a cast behind the caster's current order (Shift, INPUT-01-21), after the cast test.
    /// A position spell is queued at the target figure's cell, as [`World::try_order_cast`]
    /// orders it.
    pub fn try_queue_cast(
        &mut self,
        caster: u16,
        spell: u16,
        target: u16,
    ) -> Result<(), CastError> {
        self.can_cast(caster, spell, target)?;
        self.end_running_aura(caster, spell);
        let position = self
            .handlers
            .spells
            .row(spell)
            .filter(|r| is_position_spell(r))
            .and_then(|_| self.figure(target).map(|f| f.cell));
        match position {
            Some(cell) => {
                self.queue_cast_at(caster, spell, cell);
            }
            None => {
                self.queue_cast(caster, spell, target);
            }
        }
        Ok(())
    }

    /// Queue a cast at a map position behind the caster's current order (Shift).
    pub fn try_queue_cast_at(
        &mut self,
        caster: u16,
        spell: u16,
        at: Cell,
    ) -> Result<(), CastError> {
        self.can_cast_at(caster, spell, at)?;
        self.end_running_aura(caster, spell);
        self.queue_cast_at(caster, spell, at);
        Ok(())
    }

    /// Whether `a` regards `b` as an enemy (0x006FE7B9): figures of two different owners are;
    /// otherwise the battle rules' relation of their relation races ([`World::relation_race_of`])
    /// is negative; without battle rules, figures of different owners.
    pub fn enemies(&self, a: &Figure, b: &Figure) -> bool {
        match &self.battle {
            Some(rules) => {
                // The clan byte's rule (0x006FE7B9, MP-02-02): two set owners of different
                // clans are enemies; anything else (same clan, or an owner 0) falls to the race
                // relation - the owner numbers are never compared for inequality.
                if a.owner != 0 && b.owner != 0 && self.clan_of(a.owner) != self.clan_of(b.owner) {
                    return true;
                }
                rules.relation(self.relation_race_of(a), self.relation_race_of(b)) < 0
            }
            None => a.owner != b.owner,
        }
    }

    /// The race a figure's relations are read by (0x0069B230): its master's when it has one it
    /// does not merely follow (a charmed or dominated figure), else its own.
    pub fn relation_race_of(&self, f: &Figure) -> u8 {
        crate::battle::BattleRules::relation_race(f, |m| self.master_race(m))
    }

    /// The race of a live figure in slot `master`, the lookup [`crate::battle::BattleRules::hostile`]
    /// reads a master's race through.
    pub fn master_race(&self, master: u16) -> Option<u8> {
        self.figure(master).filter(|m| !m.is_free()).map(|m| m.race)
    }

    /// [`World::relation_race_of`] by index.
    pub fn relation_race(&self, figure: u16) -> u8 {
        self.figure(figure).map_or(0, |f| self.relation_race_of(f))
    }

    /// The lasting spells a figure's portrait shows, in the order of its effect list (UI-01-81,
    /// `0x00A49B10`): one entry per active spell whose **line** carries the portrait flag
    /// (`LineRow::portrait`, `0x0066E470`), with the spell's `CastType1` deciding the column —
    /// `1` (enemy) a debuff, `2` (friend) a buff (`0x0066DCF0` reads it). A spell of `CastType1`
    /// 3 (any) or 0 is not shown.
    ///
    /// `avatar`: the figure is the watching player's own avatar, whose portrait takes the flag
    /// alone. Every other figure's leaves out the lines that call a creature or take one over
    /// ([`SUMMON_LINES`], [`DOMINATION_LINES`]; `0x0096AC13`), so a summoned golem or a charmed
    /// wolf does not carry the icon of the spell that holds it.
    pub fn portrait_effects(&self, figure: u16, avatar: bool) -> Vec<PortraitEffect> {
        let table = &self.handlers.spell_table;
        let catalog = &self.handlers.spells;
        let mut out = Vec::new();
        for slot in table.on_figure(figure) {
            let Some(s) = table.get(*slot) else {
                continue;
            };
            if !catalog.line(s.line).is_some_and(|l| l.portrait) {
                continue;
            }
            if !avatar && (SUMMON_LINES.contains(&s.line) || DOMINATION_LINES.contains(&s.line)) {
                continue;
            }
            let debuff = match catalog.row(s.spell).map(|r| r.relation) {
                Some(relation::ENEMY) => true,
                Some(relation::FRIEND) => false,
                _ => continue,
            };
            out.push(PortraitEffect {
                line: s.line,
                debuff,
            });
        }
        out
    }

    /// Ticks until `caster` may cast `spell` again (0 = ready).
    pub fn recharge_left(&self, caster: u16, spell: u16) -> u64 {
        let Some(stamps) = self.handlers.recasts.get(&caster) else {
            return 0;
        };
        let own = stamps.spells.get(&spell).copied().unwrap_or(0);
        own.saturating_sub(self.tick)
            .max(stamps.global.saturating_sub(self.tick))
    }

    /// Ticks until `spell`'s **own** recast has run (0 = ready), without the two-second global
    /// cooldown every cast sets on the caster's other actions (SPELL-01-07). The spell bar's
    /// cooldown sweep shows this: only the spell that was cast counts down (UI-01-76).
    pub fn own_recharge_left(&self, caster: u16, spell: u16) -> u64 {
        self.handlers
            .recasts
            .get(&caster)
            .and_then(|stamps| stamps.spells.get(&spell).copied())
            .map_or(0, |until| until.saturating_sub(self.tick))
    }

    fn recharging(&self, caster: u16, spell: u16) -> bool {
        self.recharge_left(caster, spell) > 0
    }

    /// The lowest slot on `figure` whose line is `line`, skipping `except` (0 = none): the
    /// twins' getSpellIndexOfType (0x006FD939). 0 when the figure carries none.
    pub fn spell_slot_of_line(&self, figure: u16, line: u16, except: u16) -> u16 {
        let table = &self.handlers.spell_table;
        table
            .on_figure(figure)
            .iter()
            .copied()
            .filter(|i| *i != except)
            .find(|i| table.get(*i).is_some_and(|s| s.line == line))
            .unwrap_or(0)
    }

    /// Whether a spell of `line` is on `figure` (0x006FE4EA).
    pub fn has_spell_line(&self, figure: u16, line: u16) -> bool {
        let table = &self.handlers.spell_table;
        table
            .on_figure(figure)
            .iter()
            .any(|i| table.get(*i).is_some_and(|s| s.line == line))
    }

    /// The spell of `base`'s line that a figure of `level` uses (0x0066DE20). The figure's rank is
    /// the level table's `AbilityMax` for its level (0 without a row). Every row of the line is
    /// asked in id order with each of its four `{ability, specialisation, rank}` requirements; one
    /// that names the base row's own first ability and specialisation counts when its rank is
    /// within the figure's, or always when the base row's rank is 100 or more. The strictly
    /// highest rank wins, the first row of it. `None` when nothing is in reach (the engine
    /// answers 0).
    pub fn best_spell_of_line(&self, base: u16, level: u8) -> Option<u16> {
        let rank = self
            .xp
            .catalog
            .as_ref()
            .map_or(0, |c| c.ability_max_at_most(level));
        let catalog = &self.handlers.spells;
        let base_row = catalog.row(base)?;
        let [ability, spec, base_rank] = base_row.requirements[0];
        let mut best = (0, None);
        for r in catalog.rows().filter(|r| r.line == base_row.line) {
            for [a, s, need] in r.requirements.into_iter().chain([r.spare]) {
                let reached = base_rank > 99 || need <= rank;
                if (a, s) == (ability, spec) && reached && need > best.0 {
                    best = (need, Some(r.id));
                }
            }
        }
        best.1
    }

    /// An item's three enchant effect spells (chunk 2014), the list that `0x006693B0`
    /// (SFSF `g_getWeaponEffects`) serves and the on-hit weapon-enchant block walks (0x006E0B00;
    /// COMBAT-01-03). `None` for an item with no effect row.
    pub fn item_effects(&self, item: u16) -> Option<&[u16; 3]> {
        self.handlers.spells.item_effects.get(&item)
    }

    // ---- the table -----------------------------------------------------------------------

    /// AddSpell (0x00728D60): put `spell` in the lowest free slot with its handler, link it into
    /// the target figure's list, and return the slot. `None` when the spell is unknown, the
    /// target figure cannot carry spells, or the table is full.
    pub fn add_spell(
        &mut self,
        spell: u16,
        source: SpellTarget,
        target: SpellTarget,
    ) -> Option<u16> {
        let line = self.handlers.spells.row(spell)?.line;
        // A mod-claimed line runs the mod's job (SFSF-COMPAT B); an unclaimed one the vanilla
        // switch's (`spell_job`).
        let job = self.handlers.mod_spells.job_of(line, spell_job(line));
        if let Some(t) = target.figure_index() {
            if !self.figure(t).is_some_and(valid_spell_target) {
                return None;
            }
        }
        let table = &mut self.handlers.spell_table;
        let index = table.lowest_free()?;
        table.max_used = table.max_used.max(index);
        let mut slot = SpellSlot {
            index,
            to_do: 0,
            spell,
            line,
            job,
            source,
            target,
            ..SpellSlot::default()
        };
        // The keys a line starts with (SPELL-01-09, the switch of 0x00728D60): the engine's
        // switch is on the line, and every key it writes is written with the value 0.
        for &k in initial_xdata_keys(slot.line) {
            slot.xdata.insert(k, 0);
        }
        table.slots.insert(index, slot);
        if let Some(t) = target.figure_index().filter(|_| line != 0x5A) {
            table.link(t, index);
            if let Some(f) = self.figure_mut(t) {
                f.flags |= HAS_SPELLS;
            }
        }
        self.handlers.events.push(GameEvent::SpellAdded {
            slot: index,
            spell,
            caster: source.figure_index().unwrap_or(0),
            target: target.figure_index().unwrap_or(0),
            origin: self.handlers.spell_origin,
        });
        if line == 0x56 || line == 0x5D {
            self.handlers
                .script
                .stealth(target.figure_index().unwrap_or(0), spell, true);
        }
        // The type handler (SFSF linkTypeHandler) runs once, when the slot entered the table.
        if ModJobs::is_mod(job) {
            self.mod_job_start(index);
        }
        Some(index)
    }

    /// Done (0x0072A730): unlink the slot from every figure's list it is on (its target's; an
    /// area spell's holders; a summon's figure) and free it.
    pub fn spell_done(&mut self, index: u16) {
        // The end handler (SFSF linkEndHandler) runs before the slot leaves the table, so its
        // payload can read it; the guard stops a nested release from running it twice.
        if let Some(slot) = self.handlers.spell_table.get(index) {
            if ModJobs::is_mod(slot.job) {
                self.mod_job_ending(index);
            }
        }
        let Some(ended) = self.handlers.spell_table.slots.remove(&index) else {
            return;
        };
        if ended.line == 0x56 || ended.line == 0x5D {
            let figure = ended.target.figure_index().unwrap_or(0);
            self.handlers.script.stealth(figure, ended.spell, false);
        }
        self.handlers.spell_table.chains.remove(&index);
        let holders = self.handlers.spell_table.holders(index);
        for t in holders {
            self.handlers.spell_table.unlink(t, index);
            if self.handlers.spell_table.on_figure(t).is_empty() {
                if let Some(f) = self.figure_mut(t) {
                    f.flags &= !HAS_SPELLS;
                }
            }
        }
    }

    /// The spell pass (0x0074B700, SPELL-01-10): each slot in index order counts down and runs
    /// its handler at 0. Slots added during the pass run in it when their index is higher.
    pub fn step_spells(&mut self) {
        let mut index = 0u16;
        while let Some(next) = self
            .handlers
            .spell_table
            .slots
            .range(index.saturating_add(1)..)
            .next()
            .map(|(i, _)| *i)
        {
            index = next;
            let Some(slot) = self.handlers.spell_table.get_mut(index) else {
                continue;
            };
            slot.to_do = slot.to_do.saturating_sub(1);
            if slot.to_do == 0 {
                self.run_spell(index);
            }
        }
    }

    /// The effect stage's part the spells need (CORE-01-06 stage 7, 0x006DE330): effects whose
    /// time has run out land their sub-spell or damage.
    pub fn step_projectiles(&mut self) {
        self.land_deliveries();
    }

    fn run_spell(&mut self, index: u16) {
        let Some(job) = self.handlers.spell_table.get(index).map(|s| s.job) else {
            return;
        };
        // A mod job replaces the job body entirely (SFSF-COMPAT 5 `spelljob.tick`): the
        // registered handler *is* the effect handler of this slot.
        if ModJobs::is_mod(job) {
            self.mod_job_tick(index);
            return;
        }
        match handler_kind(job) {
            Some(kind) => self.run_kind(index, kind),
            // No handler: the engine keeps such a slot forever (job 0) or runs a handler we do
            // not have; either way nothing observable happens here.
            None if job == 0 => {}
            None => {
                if let Some(slot) = self.handlers.spell_table.get(index) {
                    self.handlers
                        .events
                        .push(GameEvent::SpellUnsupported { spell: slot.spell });
                }
                self.spell_done(index);
            }
        }
    }

    /// The slot, its row and its live target, or `None` (and the slot freed) when the target is
    /// gone: the check every figure handler opens with.
    fn slot_with_target(
        &mut self,
        index: u16,
        need_valid: bool,
    ) -> Option<(SpellSlot, SpellRow, u16)> {
        let slot = self.handlers.spell_table.get(index)?.clone();
        let target = slot.target.figure_index().filter(|t| {
            self.figure(*t)
                .is_some_and(|f| alive(f) && (!need_valid || valid_spell_target(f)))
        });
        let row = self.handlers.spells.row(slot.spell).cloned();
        match (target, row) {
            (Some(t), Some(row)) => Some((slot, row, t)),
            _ => {
                self.spell_done(index);
                None
            }
        }
    }

    /// The resist roll of a slot (SPELL-01-12): `true` when resisted.
    fn resist_roll(&mut self, slot: &SpellSlot, target: u16) -> bool {
        let caster = slot.source.figure_index().unwrap_or(0);
        let school = self.handlers.spells.school_of(slot.spell);
        let blank = Figure::default();
        let src = self.figure(caster).unwrap_or(&blank);
        let shelter = self.shelter_scale(target);
        let chance = self.figure(target).map_or(100, |t| {
            resist_chance(src, t, school, self.difficulty, shelter)
        });
        let ctx = ResistContext {
            caster,
            target,
            spell: slot.spell,
            chance,
        };
        self.handlers.rolls.resisted(&mut self.rng, &ctx)
    }

    /// A spell provokes its target (0x00729C90): unless they are friends, the target sets the
    /// caster's aggro to 12,000 and adds 10,000 hate. An owned caster provokes only a valid spell
    /// target that is not unkillable; a target in job 38 or walking in mode 1 ignores every
    /// caster (SPELL-01-47).
    fn spell_aggro(&mut self, caster: u16, target: u16) {
        let rules = self.rules;
        let (Some(c), Some(t)) = (self.figure(caster), self.figure(target)) else {
            return;
        };
        if caster == 0 || !alive(c) || self.friends(c, t) {
            return;
        }
        let owned_refusal =
            c.owner != 0 && (t.has_flag(figure_flags::UNKILLABLE) || !valid_spell_target(t));
        if owned_refusal || ignores_provocation(t) {
            return;
        }
        if let Some(t) = self.figure_mut(target) {
            set_aggro(t, target, caster, rules.provoked_aggro, &rules);
            add_hate(t, caster, 10_000);
        }
    }

    /// The chance `target` resists a spell of `spell` cast by `caster` (SPELL-01-12), as the
    /// resist roll's first half reads it — the SFSF twins' `getChanceToResistSpell`. 0 when
    /// either figure is gone.
    pub fn spell_resist_chance(&self, caster: u16, target: u16, spell: u16) -> u16 {
        let Some(t) = self.figure(target) else {
            return 0;
        };
        let school = self.handlers.spells.school_of(spell);
        let blank = Figure::default();
        let src = self.figure(caster).unwrap_or(&blank);
        resist_chance(src, t, school, self.difficulty, self.shelter_scale(target))
    }

    /// Toolbox figuresCheckHostile (0x006FE7B9): `a` regards `b` as hostile — both are on the
    /// board, they do not share an owner, and they are not friends. The read the SFSF twins'
    /// targeting gates use (SFSF-COMPAT 1.3).
    pub fn toolbox_hostile(&self, a: u16, b: u16) -> bool {
        match (self.figure(a), self.figure(b)) {
            (Some(a), Some(b)) => self.enemies(a, b),
            _ => false,
        }
    }

    /// Whether `a` takes `b` for a friend (`0x006FE953`, the damage path's hate gate and the
    /// spell system's friendly-target filters): the decompiled body first compares the **clan
    /// bytes** of two set owners - different clans are never friends (the `-100` arm) - and then
    /// reads the relation race matrix ([`World::relation_race_of`]); a positive cell is a friend.
    /// A team-mate of another owner therefore takes the relation path, and so does a pair of the
    /// same owner: the owner is not itself a friendship test (MP-02-03). One owner-less side (0)
    /// skips the clan clause and reads the matrix. Without battle rules there is no matrix, and a
    /// pair of one owner is the only friendship a fixture can express.
    pub(crate) fn friends(&self, a: &Figure, b: &Figure) -> bool {
        // The clan byte's rule (0x006FE953, MP-02-03): two set owners of different clans are
        // never friends; anything else (same clan, or an owner 0) takes the relation path - the
        // owner numbers are never compared for equality.
        if a.owner != 0 && b.owner != 0 && self.clan_of(a.owner) != self.clan_of(b.owner) {
            return false;
        }
        match &self.battle {
            Some(rules) => rules.relation(self.relation_race_of(a), self.relation_race_of(b)) > 0,
            None => a.owner != 0 && a.owner == b.owner,
        }
    }

    /// With chance 26 in 101 a caster wearing the set `effect` doubles `amount` (the damage and
    /// healing handlers, ITEM-01-7: 0x0072E8FB and 24 more for effect 8, 0x0073C1E9, 0x0073C377,
    /// 0x00746E0E and 0x00749941 for effect 9); the roll is on the sim's stream and is only drawn
    /// for a wearer.
    pub(crate) fn set_double(&mut self, caster: u16, effect: u8, amount: u16) -> u16 {
        let wears = self
            .figure(caster)
            .is_some_and(|c| alive(c) && c.set_bonus == effect);
        if wears && self.rng.draw(100) < 26 {
            amount.wrapping_mul(2)
        } else {
            amount
        }
    }

    /// A ranged blow of `attacker`: quadrupled with chance 11 in 101 for a wearer of the ranged
    /// critical set (`Eng_figure_OnHit` 0x006E0B00: the set byte at 0x006E194E guards the
    /// `Random(100) < 11` draw and the `* 4`; ITEM-01-7). The release (`fire_shot`) calls this
    /// before the 0x7FFF gate and the siege tenth.
    pub fn ranged_set_damage(&mut self, attacker: u16, damage: u16) -> u16 {
        let wears = self.figure(attacker).is_some_and(|a| {
            !a.is_free() && a.set_bonus == crate::items::set_effect::RANGED_CRITICAL
        });
        if wears && damage > 0 && self.rng.draw(100) < crate::handlers::SET_CHANCE {
            damage.wrapping_mul(4)
        } else {
            damage
        }
    }

    /// The first damage of the spell in slot `index`, doubled on the critical-magic set's roll
    /// ([`World::set_double`]). A doubled spell keeps the mark (key 0x26), which the handlers with
    /// later ticks read: Fire Burst 0x00739FC0, Fire Ball's burn 0x00739A20, Poison 0x00742BE0,
    /// Ice Burst 0x0073DD50, Pestilence 0x00742060, Hallow 0x0073BC60 and the elemental essences
    /// 0x007379C0 and 0x0072ECA0.
    pub(crate) fn cast_double(&mut self, index: u16, caster: u16, damage: u16) -> u16 {
        let wears = self
            .figure(caster)
            .is_some_and(|c| alive(c) && c.set_bonus == crate::items::set_effect::SPELL_CRITICAL);
        if !wears || self.rng.draw(100) >= 26 {
            return damage;
        }
        if let Some(s) = self.handlers.spell_table.get_mut(index) {
            s.xdata.insert(key::DOUBLE_DAMAGE, 1);
        }
        damage.wrapping_mul(2)
    }

    /// A damage spell's blow (direct damage): [`World::cast_double`], then
    /// [`World::deal_spell_damage`]. Returns the damage dealt. Only for the handlers that make the
    /// roll; Fire Shield 2, the Extincts, Ice Burst 2, Life Tap Aura, Spark, Tower Pain, Ice 1 and
    /// 2, Fire Bullet and Torture make none.
    pub(crate) fn deal_cast_damage(
        &mut self,
        index: u16,
        caster: u16,
        target: u16,
        damage: u16,
    ) -> u16 {
        let damage = self.cast_double(index, caster, damage);
        self.deal_spell_damage(caster, target, damage, false);
        damage
    }

    /// Spell damage (deal_damage with `is_spell = 1`, COMBAT-01-06): as [`World::deal_damage`]
    /// without the melee reflection.
    pub fn deal_spell_damage(&mut self, source: u16, target: u16, amount: u16, over_time: bool) {
        self.deal_damage_as(source, target, amount, over_time, Blow::Spell);
    }

    /// Damage of `blow`'s kind ([`World::hurt`], COMBAT-01-06). `over_time` marks a tick of a
    /// lasting spell: its amount is shown, and the figure speaks no line for it.
    pub fn deal_damage_as(
        &mut self,
        source: u16,
        target: u16,
        amount: u16,
        over_time: bool,
        blow: Blow,
    ) {
        let news = if over_time {
            HurtNews::Lasting
        } else {
            HurtNews::Plain
        };
        self.hurt(source, target, amount, blow, news);
    }

    /// Spell damage that shows its amount but is no tick of a lasting spell: the cloud of
    /// 0x0072E370 and the thorns of 0x00749D70 pass deal_damage a last argument of 0.
    pub(crate) fn deal_shown_spell_damage(&mut self, source: u16, target: u16, amount: u16) {
        self.hurt(source, target, amount, Blow::Spell, HurtNews::Shown);
    }

    /// The death cleanup of figures that were busy with `dead` (0x006FF4DA): a figure whose job
    /// targets it drops the job and stands idle.
    pub(crate) fn release_targeters(&mut self, dead: u16) {
        let busy: Vec<u16> = self
            .figures()
            .filter(|(i, f)| {
                *i != dead
                    && alive(f)
                    && f.job.target.kind == 1
                    && f.job.target.index == dead
                    && !matches!(f.job.id.0, 13 | 14)
                    && f.job.id != JobId::WARRIOR_NOTHING
            })
            .map(|(i, _)| i)
            .collect();
        for index in busy {
            self.set_idle(index, IdleExit::Finished);
        }
    }

    /// A dead figure's spells end (0x006AE7B0 flag 0x400) - except the **area lines'** slots,
    /// which `0x00700A1E` keeps. It walks the dead figure's list entry by entry (`0x006B2DE0`'s
    /// head, the line through `0x006FDD90`) and asks `0x0072ABC0` -> `0x0072AD90`, whose answer is
    /// a fixed set of 12 lines, [`SHARED_SLOT_LINES`] - the area shapes, the only lines whose slot
    /// several figures carry. A slot of such a line is **not** ended: the corpse leaves its list
    /// (`0x006FAD57`), the slot runs on, and two hold lines let go of the corpse
    /// ([`World::release_hold_on_corpse`], SPELL-01-48). Every other line goes to `EndSpell`, a
    /// **summon's** included although the pet's own list carries the slot (the figure-wide end
    /// 0x006FF6F9); that ends it, except for the lines whose arm keeps the slot
    /// ([`KEPT_SLOT_LINES`]: a chain goes on when its first victim falls). SPELL-01-43.
    pub(crate) fn release_spells_on(&mut self, dead: u16) {
        let on_dead: Vec<u16> = self.handlers.spell_table.on_figure(dead).to_vec();
        for slot in on_dead {
            let Some(line) = self.handlers.spell_table.get(slot).map(|s| s.line) else {
                continue;
            };
            if SHARED_SLOT_LINES.contains(&line) {
                self.handlers.spell_table.unlink(dead, slot);
                // (slot bit, figure flag): 0x0072A5A0, 0x0072A530 and 0x0072A470.
                let hold = (slot_flags::UNFREEZE, figure_flags::FREEZED);
                let spells = (slot_flags::CHECK_SPELLS_BEFORE_JOB2, HAS_SPELLS);
                let battle = (slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE, SHIELDED);
                let releases: &[(u8, u32)] = match line {
                    0xCF => &[hold, battle],
                    0xD7 => &[hold, spells, battle],
                    _ => &[],
                };
                for &(bit, flag) in releases {
                    self.release_hold_on_corpse(dead, slot, bit, flag);
                }
                continue;
            }
            if KEPT_SLOT_LINES.contains(&line) {
                // Done(slot, 1): off the corpse's list, a chain's list of reached figures
                // forgotten (its next jump starts from the caster again), the slot kept.
                self.handlers.spell_table.unlink(dead, slot);
                self.handlers.spell_table.chains.remove(&slot);
                continue;
            }
            self.end_spell_because(slot, end_reason::TARGET_DIED);
            self.spell_done(slot);
        }
    }

    /// One release of a shared slot on a corpse: the **slot** gives up `bit` (for every figure
    /// it still holds), and the corpse loses figure flag `flag` unless another slot on it carries
    /// the bit.
    fn release_hold_on_corpse(&mut self, dead: u16, slot: u16, bit: u8, flag: u32) {
        if let Some(s) = self.handlers.spell_table.get_mut(slot) {
            s.flags &= !bit;
        }
        let table = &self.handlers.spell_table;
        let held = table
            .on_figure(dead)
            .iter()
            .any(|i| table.get(*i).is_some_and(|s| s.flags & bit != 0));
        if !held {
            if let Some(f) = self.figure_mut(dead) {
                f.flags &= !flag;
            }
        }
    }

    /// EndSpell (0x0074B0A0): the undo of a lasting spell (a curse or blessing restores the
    /// attributes, a hold lets go, an Ice Burst thaws its target); instant spells have none.
    fn end_spell_because(&mut self, index: u16, reason: u8) {
        let tick = self.tick;
        self.handlers.script.note_end(index, reason, tick);
        self.end_spell(index);
    }

    /// EndSpell without a reason of its own: the spell ran out (`end_reason::EXPIRED`). It is the
    /// engine's `Eng_spell_EndSpell` 0x0074B0A0: the line's own end arm, then the common tail that
    /// stops every effect the slot spawned (0x0074B030, SPELL-01-46).
    pub fn end_spell(&mut self, index: u16) {
        let Some(job) = self.handlers.spell_table.get(index).map(|s| s.job) else {
            return;
        };
        if let Some(kind) = handler_kind(job) {
            self.end_kind(index, kind);
        }
        // EndSpell's common tail (0x0074B0A0 -> 0x0074B030, SPELL-01-46): every effect the slot
        // spawned is stopped through the tag it carries (field 0x11). The stop is the stop the
        // record already models; the effect pass fades it out and retires it.
        let tick = self.tick;
        self.visual_effects.stop_slot(index, tick);
    }

    /// Release a frozen target (0x0072A4F0 + 0x0072A5A0): the slot gives up its hold; the figure
    /// thaws when no other spell holds it.
    fn unfreeze(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get_mut(index) else {
            return;
        };
        slot.flags &= !(slot_flags::UNFREEZE | slot_flags::CHECK_SPELLS_BEFORE_JOB2);
        let Some(t) = slot.target.figure_index() else {
            return;
        };
        let table = &self.handlers.spell_table;
        let held = table.on_figure(t).iter().any(|i| {
            *i != index
                && table
                    .get(*i)
                    .is_some_and(|s| s.flags & slot_flags::UNFREEZE != 0)
        });
        if !held {
            if let Some(f) = self.figure_mut(t) {
                f.flags &= !figure_flags::FREEZED;
            }
        }
    }

    /// Refresh (0x00729F90, SPELL-01-11): runs while a new spell takes hold. Its return decides
    /// whether the new one lives:
    /// - the replace lines ([`REFRESH_REPLACE_LINES`]): an older spell of the same line on the
    ///   target ends, and for the ability pairs ([`REFRESH_PARTNERS`]) the partner's older spell
    ///   ends too (War Cry replaces Berserk and the reverse, and so on);
    /// - the refuse families ([`REFRESH_REFUSE_FAMILIES`]): Pestilence and the control lines —
    ///   the new spell dies while the target carries any other spell of the family;
    /// - Manashield ([`REFRESH_HIGHER_LEVEL_LINE`]): an older spell ends only when the new one's
    ///   first requirement level is higher; equal or lower coexist.
    ///
    /// Every other line is a no-op.
    fn refresh(&mut self, index: u16) -> bool {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return false;
        };
        let Some(t) = slot.target.figure_index() else {
            return true;
        };
        for family in REFRESH_REFUSE_FAMILIES {
            if family.contains(&slot.line)
                && other_spell_of(&self.handlers.spell_table, t, index, family)
            {
                let older = self.older_slots_of(t, index, family);
                let verdict = self.handlers.script.refresh(
                    index,
                    slot.spell,
                    slot.line,
                    t,
                    &older,
                    crate::script_events::VERDICT_REFUSE,
                    crate::script_events::RULE_REFUSE_FAMILY,
                );
                if verdict == crate::script_events::VERDICT_REPLACE {
                    for (old, _, _) in &older {
                        self.end_spell_because(*old, end_reason::REPLACED);
                        self.spell_done(*old);
                    }
                } else if verdict != crate::script_events::VERDICT_KEEP
                    && verdict != crate::script_events::VERDICT_STACK
                {
                    return false;
                }
            }
        }
        if REFRESH_REPLACE_LINES.contains(&slot.line) {
            let same = self.older_slots_of(t, index, &[slot.line]);
            let verdict = self.handlers.script.refresh(
                index,
                slot.spell,
                slot.line,
                t,
                &same,
                crate::script_events::VERDICT_REPLACE,
                crate::script_events::RULE_REPLACE_LINE,
            );
            if verdict == crate::script_events::VERDICT_REFUSE {
                return false;
            }
            if verdict == crate::script_events::VERDICT_STACK {
                return true;
            }
            for (old, _, _) in &same {
                self.replace_spell(*old);
            }
            if let Some(partner) = REFRESH_PARTNERS
                .iter()
                .flat_map(|(a, b)| match (*a, *b) {
                    (x, y) if x == slot.line => Some(y),
                    (x, y) if y == slot.line => Some(x),
                    _ => None,
                })
                .next()
            {
                for old in older_spells_of(&self.handlers.spell_table, t, index, partner) {
                    self.replace_spell(old);
                }
            }
            return true;
        }
        if slot.line == REFRESH_HIGHER_LEVEL_LINE {
            let req_level = |catalog: &SpellCatalog, spell: u16| {
                catalog
                    .row(spell)
                    .map_or(0, |r| u32::from(r.requirements[0][2]))
            };
            let mine = req_level(&self.handlers.spells, slot.spell);
            let same = self.older_slots_of(t, index, &[slot.line]);
            let verdict = self.handlers.script.refresh(
                index,
                slot.spell,
                slot.line,
                t,
                &same,
                crate::script_events::VERDICT_REPLACE,
                crate::script_events::RULE_HIGHER_LEVEL,
            );
            if verdict == crate::script_events::VERDICT_REFUSE {
                return false;
            }
            let older: Vec<u16> = if verdict == crate::script_events::VERDICT_KEEP
                || verdict == crate::script_events::VERDICT_STACK
            {
                Vec::new()
            } else {
                same.iter().map(|(s, _, _)| *s).collect()
            };
            for old in older {
                let old_spell = self.handlers.spell_table.get(old).map_or(0, |s| s.spell);
                if req_level(&self.handlers.spells, old_spell) < mine {
                    self.replace_spell(old);
                }
            }
        }
        true
    }

    /// The tail of Refresh (0x00729F90) on the older spell: its records stop (0x0074B030), its
    /// attribute change is taken back by its line (0x0072B310) and it is Done. EndSpell's hold
    /// releases are not run: the new spell of the line takes the same marks.
    fn replace_spell(&mut self, old: u16) {
        let tick = self.tick;
        self.handlers
            .script
            .note_end(old, end_reason::REPLACED, tick);
        self.visual_effects.stop_slot(old, tick);
        self.undo_change(old);
        self.spell_done(old);
    }

    // ---- handlers ----------------------------------------------------------------------------

    /// Ice Burst (0x0073DD50, 0x0073E620): a hit deals `Params[0]`, freezes the target for `Params[2]` ms
    /// and then deals one less every `Params[1]` ms until the count reaches 0.
    fn ice_strike(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = slot.source.figure_index().unwrap_or(0);
        let interval = u16::try_from(ms_to_ticks(row.param(1))).unwrap_or(u16::MAX);
        if slot.get(key::TICK_COUNT) == 0 {
            let resisted = self.resist_roll(&slot, target);
            if resisted {
                self.spell_aggro(caster, target);
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
                self.push_resolved(caster, target, slot.spell, true, 0);
                self.spell_done(index);
                return;
            }
            self.spell_effect(
                fx::SPELL_HIT_TARGET,
                &slot,
                target,
                ms_to_ticks(row.param(2)),
            );
            self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, target, 25);
            let damage = row.param16(0);
            let holds = (row.param(2) / row.param(1).max(1)).saturating_sub(1);
            if let Some(s) = self.handlers.spell_table.get_mut(index) {
                s.xdata.insert(key::AUX_TICKS, holds);
                s.xdata.insert(key::TICK_COUNT, u32::from(damage));
            }
            self.push_resolved(caster, target, slot.spell, false, damage);
            // Ice Burst 2 (0x0073E620) has no roll for the set.
            if slot.job == ICE_BURST_TWO {
                self.deal_spell_damage(caster, target, damage, false);
            } else {
                self.deal_cast_damage(index, caster, target, damage);
            }
            if self.figure(target).is_some_and(alive) {
                if let Some(f) = self.figure_mut(target) {
                    f.flags |= figure_flags::FREEZED | HAS_SPELLS;
                }
                if let Some(s) = self.handlers.spell_table.get_mut(index) {
                    s.flags |= slot_flags::UNFREEZE | slot_flags::CHECK_SPELLS_BEFORE_JOB2;
                    s.to_do = interval;
                }
                // A hero-like figure in an interruptible job drops it (job 3, 0x006F0EF0).
                self.interrupt(target);
            } else {
                self.spell_done(index);
            }
            return;
        }
        self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, target, 25);
        if slot.get(key::AUX_TICKS) == 0 {
            self.unfreeze(index);
        } else if let Some(s) = self.handlers.spell_table.get_mut(index) {
            let left = s.get(key::AUX_TICKS).saturating_sub(1);
            s.xdata.insert(key::AUX_TICKS, left);
        }
        let left = slot.get(key::TICK_COUNT).saturating_sub(1);
        if let Some(s) = self.handlers.spell_table.get_mut(index) {
            s.xdata.insert(key::TICK_COUNT, left);
            s.to_do = interval;
        }
        let mut damage = (left & 0xFFFF) as u16;
        if slot.get(key::DOUBLE_DAMAGE) == 1 {
            damage = damage.wrapping_mul(2);
        }
        self.deal_spell_damage(caster, target, damage, true);
        if left == 0 {
            self.spell_done(index);
        }
    }

    /// Mana Drain (0x0073FDF0): the target is provoked, then unless it resists it loses
    /// `(charisma of the caster + 15) * Params[0] * 2 / 100` mana, at most what it has.
    fn mana_drain(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = slot.source.figure_index().unwrap_or(0);
        self.spell_aggro(caster, target);
        let resisted = self.resist_roll(&slot, target);
        // 0x0073FDF0: the hit record of 25 ticks, or the resisted one of 10 - before the drain.
        if resisted {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
        } else {
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 25);
        }
        let mut amount = 0;
        if !resisted {
            let charisma = self
                .figure(caster)
                .map_or(0, |f| u32::from(f.stats.charisma.max()));
            let have = self.figure(target).map_or(0, |f| {
                u16::try_from(f.stats.mana.current().max(0)).unwrap_or(0)
            });
            amount = power_amount(charisma, row.param(0)).min(have);
            if let Some(t) = self.figure_mut(target) {
                let used = t.stats.mana.used.saturating_add(amount);
                t.stats.mana.set_used(used);
            }
        }
        // The drained mana is not damage: the event carries 0.
        let _ = amount;
        self.push_resolved(caster, target, slot.spell, resisted, 0);
        self.spell_done(index);
    }

    /// Thorn Shield (0x00749BB0): on its first run it replaces an older shield, lasts
    /// `Params[0]` ms and marks the figure; on the second it ends.
    fn thorn_shield(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        if slot.get(key::AUX_TICKS) == 0 {
            if self.refresh(index) {
                let lasts = u16::try_from(ms_to_ticks(row.param(0))).unwrap_or(u16::MAX);
                let to_do = if let Some(s) = self.handlers.spell_table.get_mut(index) {
                    s.to_do = s.to_do.saturating_add(lasts);
                    s.flags |= slot_flags::CHECK_SPELLS_BEFORE_JOB2
                        | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE;
                    s.xdata.insert(key::AUX_TICKS, 1);
                    s.to_do
                } else {
                    lasts
                };
                if let Some(f) = self.figure_mut(target) {
                    f.flags |= HAS_SPELLS | SHIELDED;
                }
                // 0x00749BB0: the hit record lasts the slot's whole new countdown.
                self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, u32::from(to_do));
                return;
            }
        } else {
            self.end_spell(index);
        }
        self.spell_done(index);
    }

    /// Thorns (0x00749D70): the attacker takes `(factor * Params[0] + 5000) / 10000`, the factor
    /// of [`spell_damage_factor`] for line 0x3D.
    fn thorns(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let source = slot.source.figure_index().unwrap_or(0);
        let damage = self.factor_damage(slot.line, source, target, row.param(0));
        // 0x00749D70: a damage round of 0 is a resisted record of 10 ticks, else the hit record
        // of 25; the damage follows the record.
        if damage != 0 {
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 25);
            self.deal_shown_spell_damage(source, target, damage);
        } else {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
        }
        self.spell_done(index);
    }

    /// Unit 0x50E's death ring (0x006FA035, the "combat" cleanup `deal_damage` 0x006F4A57 runs
    /// after a death, `Eng_Figure_Combat`): the eight cells around the corpse are visited (the
    /// first eight steps of the offset spiral after its centre, 0x006D3250/0x006D3270 over the
    /// 0x006C1BA0 table). A figure there that is an enemy of the dead one (0x006FE7B9), whose
    /// level is not above the 0x50E's (`0x006792B0` on both) and whose current life is below 51 %
    /// (0x006FDEB0) takes damage equal to its whole current life from **no** source and as a plain
    /// (non-spell) blow - so it dies unless a shield takes it - and the dead unit's job
    /// record takes flag 0x2000 (0x006F08B0), the mark of the `deathblow` movie, which no blow of its
    /// own can follow (FIG-JOB-T4).
    /// SPELL-01-44.
    pub(crate) fn unit_death_ring(&mut self, index: u16) {
        let Some(dead) = self.figure(index) else {
            return;
        };
        if dead.unit_id != DEATH_RING_UNIT {
            return;
        }
        let (cell, level) = (dead.cell, dead.level);
        let mut victims: Vec<u16> = Vec::new();
        for &(dx, dy) in spiral().iter().skip(1).take(8) {
            let at = Cell::new(
                cell.x.wrapping_add_signed(dx),
                cell.y.wrapping_add_signed(dy),
            );
            let Some(other) = self.figure_at(at, index) else {
                continue;
            };
            let Some(t) = self
                .figure(other)
                .filter(|t| !t.has_flag(figure_flags::DEAD))
            else {
                continue;
            };
            let (left, max) = (
                t.stats.life.current().max(0) as u32,
                u32::from(t.stats.life.max()),
            );
            let percent = (left * 100).checked_div(max).unwrap_or(0);
            if t.level <= level && percent < 51 && self.enemies(dead, t) {
                victims.push(other);
            }
        }
        for victim in victims {
            let life = self
                .figure(victim)
                .map_or(0, |t| t.stats.life.current().max(0) as u16);
            // Unguarded like the engine (0x006FA035 at 0x6FA183): a victim with 0 current life
            // still takes the call of 0 (the wake and the miss event on itself).
            self.deal_damage_as(0, victim, life, false, Blow::Melee);
        }
        if let Some(f) = self.figure_mut(index) {
            f.job.flags |= crate::job::job_flags::DEATH_RING;
        }
    }

    /// Rock Bullet (0x007453F0): one resist roll; a hit launches a stone that lands after
    /// `distance * 1400 / 5000` ticks (at least 1) with `(factor * Params[0] + 5000) / 10000`,
    /// doubled on a set-8 caster's roll below 26 and cut to a tenth for six target unit ids
    /// (SPELL-01-22).
    fn rock_bullet(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, true) else {
            return;
        };
        let caster = slot.source.figure_index().unwrap_or(0);
        let resisted = self.resist_roll(&slot, target);
        if resisted {
            self.spell_aggro(caster, target);
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 40);
            self.push_resolved(caster, target, slot.spell, true, 0);
        } else {
            let flight = self.flight_ticks(caster, target);
            let mut damage = self.factor_damage(slot.line, caster, target, row.param(0));
            // The set-8 double (0x00745438): the caster's set byte (+0x2B4) guards the roll, so
            // the draw happens only for a wearer; `rand(100) < 0x1A` doubles the damage (ITEM-01-7).
            damage = self.set_double(caster, crate::items::set_effect::SPELL_CRITICAL, damage);
            // The ten-per-cent tier (0x00745467): six target unit ids take the damage * 100 / 1000
            // with +50 rounding, i.e. a tenth of it.
            let target_unit = self.figure(target).map_or(0, |f| f.unit_id);
            if ROCK_BULLET_TENTH_UNITS.contains(&target_unit) {
                damage = u16::try_from((u32::from(damage) * 100 + 50) / 1000).unwrap_or(u16::MAX);
            }
            self.note(
                &slot,
                target,
                "damage",
                i64::from(damage),
                "(spell damage factor * Params[0] + 5000) / 10000, set-8 doubled, six unit ids /10",
            );
            self.note(
                &slot,
                target,
                "flight ticks",
                i64::from(flight),
                "distance * 1400 / 5000",
            );
            self.push_resolved(caster, target, slot.spell, false, damage);
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, flight);
            // The stone carries its damage as physical damage to the target alone (keys 0x1E,
            // 0x33 = 1), landed by the effects stage (0x006DCBA0).
            let at = self.figure(target).map_or(Cell::default(), |f| f.cell);
            self.handlers.spell_table.deliveries.push(Delivery {
                due: self.tick + u64::from(flight),
                source: caster,
                target,
                at,
                spell: slot.spell,
                payload: Payload::Physical(damage),
                direct: true,
                follow_up: None,
                spell_damage: false,
            });
        }
        self.spell_done(index);
    }

    /// Freeze (0x0073B4B0, EFFECT-01-13): the first run provokes the target and rolls the
    /// resist; a hit freezes the target for `Params[0]` ms (figure flags 0x100 and 0x40, slot
    /// flags 1 and 4), shows the hit for as long and stops what the target was doing; the
    /// second run thaws it. A resist shows for 15 ticks and ends the spell.
    fn freeze(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let runs = slot.get(key::AUX_TICKS) + 1;
        if let Some(s) = self.handlers.spell_table.get_mut(index) {
            s.xdata.insert(key::AUX_TICKS, runs);
        }
        if runs != 1 {
            self.thaw(index);
            self.spell_done(index);
            return;
        }
        let caster = slot.source.figure_index().unwrap_or(0);
        self.spell_aggro(caster, target);
        if self.resist_roll(&slot, target) {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 15);
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_done(index);
            return;
        }
        let lasts = ms_to_ticks(row.param(0));
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, lasts);
        self.push_resolved(caster, target, slot.spell, false, 0);
        if let Some(f) = self.figure_mut(target) {
            f.flags |= figure_flags::FREEZED | SHIELDED;
        }
        if let Some(s) = self.handlers.spell_table.get_mut(index) {
            s.flags |= slot_flags::UNFREEZE | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE;
            s.to_do = u16::try_from(lasts).unwrap_or(u16::MAX);
        }
        // A figure in the middle of a job lets go of it (0x006F0EF0), unit 0x785 excepted.
        self.interrupt(target);
    }

    /// A freeze lets go (0x0072A5A0 + 0x0072A470): the hold and the battle-check mark of this
    /// slot end; the figure thaws when no other spell holds it.
    fn thaw(&mut self, index: u16) {
        self.unfreeze(index);
        let Some(slot) = self.handlers.spell_table.get_mut(index) else {
            return;
        };
        slot.flags &= !slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE;
        let Some(t) = slot.target.figure_index() else {
            return;
        };
        let table = &self.handlers.spell_table;
        let marked = table.on_figure(t).iter().any(|i| {
            *i != index
                && table
                    .get(*i)
                    .is_some_and(|s| s.flags & slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE != 0)
        });
        if !marked {
            if let Some(f) = self.figure_mut(t) {
                f.flags &= !SHIELDED;
            }
        }
    }

    /// An effect record of a spell slot on `target`, `length` ticks (EFFECT-01-12, SPELL-01-45).
    ///
    /// The record rides the spawner's position (0x00729B30): the slot's own target resolved by
    /// 0x00729D80. A spell aimed at a **map position** (target kinds 4 and 5) has no figure to
    /// hang the record on, so it takes that cell; a spell aimed at a figure keeps the record on
    /// the figure the caller names (the drawing side resolves the figure's cell every frame, so
    /// the record follows it), and a caller that names no figure falls back to the spell's own
    /// target - the figure while it is there, else the target block's stored cell.
    fn spell_effect(&mut self, kind: u16, slot: &SpellSlot, target: u16, length: u32) {
        let spell = slot.spell;
        let source = slot
            .source
            .figure_index()
            .map_or(EffectAt::Nothing, EffectAt::Figure);
        let at = match (slot.target.figure_index(), target) {
            (Some(_), named) if named != 0 => EffectAt::Figure(named),
            _ => self.spawner_position(slot),
        };
        // The slot's tag rides the record (field 0x11, 0x00729B30): the spell's end stops every
        // record with it (0x0074B030, SPELL-01-46).
        self.add_slotted_effect(slot.index, kind, spell, source, at, length);
    }

    fn factor_damage(&self, line: u16, caster: u16, target: u16, power: u32) -> u16 {
        let Some(t) = self.figure(target) else {
            return 0;
        };
        let monster_boost =
            self.difficulty == 2 && self.figure(caster).is_some_and(|c| c.owner == 0);
        let factor = spell_damage_factor(
            line,
            t,
            self.handlers.spells.sensitivity(t.race),
            monster_boost,
        );
        u16::try_from((factor * u64::from(power) + 5000) / 10_000).unwrap_or(u16::MAX)
    }

    /// `Params[1]` of the first Shelter-line spell (0x96, then 0x9A) `figure` carries, when it
    /// has one and carries spells at all (0x00717BA0's resist test): the target's resist stat is
    /// scaled by it. The engine's spell-list walk (0x006FD939, head insertion at 0x006F673A)
    /// reads the newest first, so the most recently cast shelter counts.
    fn shelter_scale(&self, figure: u16) -> Option<u32> {
        let f = self.figure(figure)?;
        if f.flags & HAS_SPELLS == 0 {
            return None;
        }
        for line in SHELTER_LINES {
            if let Some(scale) = self
                .handlers
                .spell_table
                .on_figure(figure)
                .iter()
                .rev()
                .find_map(|i| {
                    let slot = self.handlers.spell_table.get(*i)?;
                    (slot.line == line).then(|| {
                        self.handlers
                            .spells
                            .row(slot.spell)
                            .map_or(0, |r| r.param(1))
                    })
                })
            {
                return Some(scale);
            }
        }
        None
    }

    fn push_resolved(&mut self, caster: u16, target: u16, spell: u16, resisted: bool, damage: u16) {
        self.handlers.events.push(GameEvent::SpellResolved {
            caster,
            target,
            spell,
            resisted,
            damage,
        });
    }

    /// The tick a cast resolves (job 7): note when `caster` may cast `spell` again
    /// (SPELL-01-07). The cast spell's own `RecastTime` is always noted (the bar's sweep,
    /// UI-01-44); the 20-tick global cooldown that blocks every other action is noted only for a
    /// **non-player** order: 0x006E7170 writes the action-list stamps only when the job record's
    /// task byte is neither 9 nor 10 (the player's order kinds), and the cast order 0x006FB310
    /// tests only can-cast, so a hero's second spell is not held back.
    pub(crate) fn stamp_recast(&mut self, caster: u16, spell: u16, player_order: bool) {
        let Some(row) = self.handlers.spells.row(spell) else {
            return;
        };
        let until = self.tick + row.recast_ticks();
        let stamps = self.handlers.recasts.entry(caster).or_default();
        stamps.spells.insert(spell, until);
        if !player_order {
            stamps.global = self.tick + GLOBAL_RECAST_TICKS;
        }
        // The engine stamps the caster's spell action slots too (0x006B6DF0), so GetAction and a
        // save see the cooldown in the slots (SPELL-01-50).
        self.refresh_unit_actions(caster);
    }
}

/// Shock's damage (0x00747310): `Params[0]` above `Params[2]` intelligence, `Params[1]` below
/// `Params[3]`, linear between.
pub fn shock_damage(row: &SpellRow, intelligence: u32) -> u16 {
    let (high, low, top, bottom) = (row.param(0), row.param(1), row.param(2), row.param(3));
    let value = if intelligence > top {
        high
    } else if intelligence < bottom {
        low
    } else {
        let span = top.saturating_sub(bottom).max(1);
        ((intelligence - bottom) * 1000 / span) * high.saturating_sub(low) / 1000 + low
    };
    (value & 0xFFFF) as u16
}

/// The amount of Healing and Mana Drain: `(charisma + 15) * power * 2 / 100`, as a 16-bit word.
pub fn power_amount(charisma: u32, power: u32) -> u16 {
    (((charisma + 15) * power * 2 / 100) & 0xFFFF) as u16
}

/// The mana a cast costs `caster` (SPELL-01-06, 0x006E7170): the row's cost; the equipment set
/// effects take 20 % off every spell but an aura ([`set_effect::SPELL_COST`]) or 33 % off an aura
/// ([`set_effect::AURA_COST`]), the cut worked out on the row's own cost; the six special units
/// with flag 0x08000000 pay 75 %, then the cut comes off; the cost is never below 1.
pub fn mana_cost(caster: &Figure, row: &SpellRow, aura: bool) -> u16 {
    let base = u32::from(row.mana);
    let cut = match (caster.set_bonus, aura) {
        (crate::items::set_effect::SPELL_COST, false) => base * 20 / 100,
        (crate::items::set_effect::AURA_COST, true) => base * 33 / 100,
        _ => 0,
    };
    let mut cost = base;
    if crate::race::FOREST_SPIRIT_UNITS.contains(&caster.unit_id)
        && caster.has_flag(figure_flags::FOREST_SPIRIT)
    {
        cost = cost * 75 / 100;
    }
    let cost = if cut < cost { cost - cut } else { 1 };
    u16::try_from(cost).unwrap_or(u16::MAX)
}

impl SpellCatalog {
    /// [`mana_cost`] for a spell of this catalogue: whether the spell's line is an aura comes from
    /// the line table.
    pub fn mana_cost(&self, caster: &Figure, row: &SpellRow) -> u16 {
        let aura = self.line(row.line).is_some_and(|l| l.aura);
        mana_cost(caster, row, aura)
    }
}

/// When a figure may cast again: per spell and the global stamp, in world ticks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecastStamps {
    pub spells: BTreeMap<u16, u64>,
    pub global: u64,
}

/// The squared cast range of a row, for the "in range" tests of the cast order.
pub fn in_cast_range(row: &SpellRow, from: crate::figure::Cell, to: crate::figure::Cell) -> bool {
    distance_squared(from, to) <= u32::from(row.max_range).pow(2)
}

/// Whether a cell lies inside a row's cast range at both ends, as the cast test reads it for a
/// position target (SPELL-01-04 step 3, 0x006F8C06: `MinRange <= distance <= MaxRange`). The
/// order's walk uses [`in_cast_range`], which tests the far end only.
pub fn cell_in_cast_range(
    row: &SpellRow,
    from: crate::figure::Cell,
    to: crate::figure::Cell,
) -> bool {
    let d = distance_squared(from, to);
    d >= u32::from(row.min_range).pow(2) && d <= u32::from(row.max_range).pow(2)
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

    /// The summon lines of SPELL-01-09's job 23, and no other. Their rows are `CastType` (2
    /// friend, 1 figure), so the general friendly-figure rule casts them at the selected figure
    /// (SPELL-01-27, SPELL-01-30); the row's cast type itself lives in GameData, not in the line.
    #[test]
    fn the_summon_lines_are_job_23() {
        for line in [
            20, 29, 31, 33, 92, 106, 109, 133, 136, 141, 188, 198, 203, 206, 209,
        ] {
            assert_eq!(spell_job(line), SUMMON_JOB, "line {line} is a summon");
        }
        for line in [1, 2, 18, 47, 110] {
            assert_ne!(spell_job(line), SUMMON_JOB, "line {line} is no summon");
        }
    }

    /// `friend_figure` reads the row's `CastType1`/`CastType2` pair (SPELL-01-01): 2 friend and 1
    /// figure. A heal, a blessing and a summon are such rows; a bolt, a rain and an area heal are
    /// not, and neither is an "any" spell.
    #[test]
    fn a_friend_figure_row_is_a_cast_type_two_one() {
        let row = |relation, target_kind| SpellRow {
            relation,
            target_kind,
            ..SpellRow::pain()
        };
        assert!(row(relation::FRIEND, 1).friend_figure(), "a heal (2/1)");
        assert!(
            !row(relation::ENEMY, 1).friend_figure(),
            "a bolt (1/1) picks its enemy"
        );
        assert!(
            !row(relation::ANY, 1).friend_figure(),
            "an any spell (3/1) is not a friendly one"
        );
        assert!(
            !row(relation::FRIEND, 5).friend_figure(),
            "an area heal (2/5) aims at the ground"
        );
    }

    #[test]
    fn spell_lines_pick_their_handlers() {
        assert_eq!(spell_job(18), job::PAIN);
        assert_eq!(spell_job(240), job::PAIN);
        assert_eq!(spell_job(1), job::FIRE_BURST);
        assert_eq!(spell_job(14), job::ICE_STRIKE);
        assert_eq!(spell_job(2), job::HEALING);
        assert_eq!(spell_job(47), job::THORN_SHIELD);
        assert_eq!(spell_job(61), job::THORNS);
        assert_eq!(spell_job(68), job::MANA_DRAIN);
        assert_eq!(spell_job(69), job::SHOCK);
        assert_eq!(spell_job(139), job::ROCK_BULLET);
        assert_eq!(spell_job(110), 73);
        assert_eq!(spell_job(26), 0);
    }

    #[test]
    fn resist_follows_the_school() {
        let hero = Figure {
            level: 1,
            ..Figure::default()
        };
        let mut wolf = Figure {
            level: 1,
            ..Figure::default()
        };
        wolf.stats.resist_black.base = 30;
        assert_eq!(resist_chance(&hero, &wolf, school::BLACK, 0, None), 15);
        // A school without a resistance reads 0, floored at 15: 15 * 15 / 30.
        assert_eq!(resist_chance(&hero, &wolf, school::NONE, 0, None), 7);
        wolf.stats.resist_fire.base = 60;
        wolf.stats.resist_ice.base = 20;
        assert_eq!(
            resist_chance(&hero, &wolf, school::ELEMENTAL, 0, None),
            7 + 3
        );
        wolf.level = 2;
        assert_eq!(resist_chance(&hero, &wolf, school::BLACK, 0, None), 20);
        // A carried Shelter spell scales the (floored) resist stat by Params[1] / 100:
        // 30 -> 90, and the curve's 71..=120 bucket gives 20 * 90 / 40.
        assert_eq!(resist_chance(&hero, &wolf, school::BLACK, 0, Some(300)), 45);
        // Difficulty 1 with a player-owned target: base 50 instead of 15 (RACE-01-18).
        let mut owned = wolf.clone();
        owned.owner = 1;
        assert!(
            resist_chance(&hero, &owned, school::BLACK, 1, None)
                > resist_chance(&hero, &owned, school::BLACK, 0, None)
        );
        assert!(
            resist_chance(&hero, &wolf, school::BLACK, 1, None)
                < resist_chance(&hero, &wolf, school::BLACK, 0, None),
            "an NPC target at difficulty 1 has base 0, below the default 15"
        );
    }

    #[test]
    fn a_shelter_spell_scales_the_resist_stat() {
        // Patronize (spell 1586, line 150 = 0x96): Params[1] = 200 doubles the resist stat;
        // Shelter (spell 1590, line 154 = 0x9A): Params[1] = 300 triples it.
        assert_eq!(SHELTER_LINES, [0x96, 0x9A]);
    }

    #[test]
    fn shock_scales_with_the_targets_intelligence() {
        let row = SpellRow {
            params: [33, 7, 120, 10, 0, 0, 0, 0, 0, 0],
            ..SpellRow::default()
        };
        assert_eq!(shock_damage(&row, 200), 33);
        assert_eq!(shock_damage(&row, 5), 7);
        assert_eq!(shock_damage(&row, 10), 7);
        // (25-10)*1000/110 = 136; 136 * 26 / 1000 = 3; + 7.
        assert_eq!(shock_damage(&row, 25), 10);
    }

    #[test]
    fn healing_power_uses_charisma() {
        // Charisma 40, spell 19 (power 15): 55 * 30 / 100 = 16.
        assert_eq!(power_amount(40, 15), 16);
    }

    #[test]
    fn the_spell_damage_factor_is_neutral_without_armour() {
        let target = Figure::default();
        assert_eq!(
            spell_damage_factor(0x3D, &target, (100, 100), false),
            10_000
        );
        assert_eq!(
            spell_damage_factor(0x8B, &target, (100, 100), false),
            10_000
        );
        assert_eq!(spell_damage_factor(0x8B, &target, (50, 100), false), 5_000);
    }

    #[test]
    fn an_ownerless_caster_hits_harder_at_difficulty_2() {
        // 0x00717070: the pre-armour quotient rises by 30 % (10,000,000 -> 13,000,000) when
        // the caster is unowned and the game's difficulty byte is 2 — for the spell arm too.
        // Armour 100: q = 13,000,000 / 200 = 65,000, F = (65,000 + 5) / 10.
        let mut target = Figure::default();
        target.stats.armor.base = 100;
        assert_eq!(spell_damage_factor(0x8B, &target, (100, 100), false), 5_000);
        assert_eq!(spell_damage_factor(0x8B, &target, (100, 100), true), 6_500);
    }

    struct NeverResists;

    impl crate::handlers::RollSource for NeverResists {
        fn swing(
            &mut self,
            _: &mut crate::GameRng,
            _: &crate::handlers::SwingContext,
        ) -> crate::handlers::SwingRoll {
            crate::handlers::SwingRoll { raw: 0, hit: false }
        }
        fn resisted(&mut self, _: &mut crate::GameRng, _: &ResistContext) -> bool {
            false
        }
    }

    fn row(id: u16, line: u16, mana: u16, rel: u8, params: &[u32]) -> SpellRow {
        let mut p = [0u32; 10];
        p[..params.len()].copy_from_slice(params);
        SpellRow {
            id,
            line,
            mana,
            cast_ms: 1000,
            recast_ms: 2000,
            min_range: 0,
            max_range: 15,
            relation: rel,
            target_kind: 1,
            params: p,
            ..SpellRow::default()
        }
    }

    /// A hero (1) and a wolf (2) side by side, the starter spells known, no resist.
    fn arena() -> World {
        let mut world = World::new(crate::MapGrid::flat(64), crate::JobTable::from_millis(&[]));
        let mut catalog = SpellCatalog::builtin();
        catalog.insert_row(row(1, 1, 15, 1, &[4, 1, 5, 2000]));
        catalog.insert_row(row(9, 14, 15, 1, &[5, 2000, 2000]));
        catalog.insert_row(row(19, 2, 20, 2, &[15]));
        catalog.insert_row(row(49, 47, 20, 2, &[30000, 64]));
        catalog.insert_row(row(64, 61, 0, 1, &[3]));
        catalog.insert_row(row(1076, 110, 3, 2, &[1000]));
        world.handlers.spells = catalog;
        world.handlers.rolls = Box::new(NeverResists);
        let mut hero = Figure {
            cell: crate::Cell::new(10, 10),
            level: 1,
            owner: 1,
            ..Figure::default()
        };
        hero.stats.life.base = 100;
        hero.stats.mana.base = 40;
        hero.stats.charisma.base = 40;
        hero.job.id = JobId::WARRIOR_NOTHING;
        let mut wolf = Figure {
            cell: crate::Cell::new(11, 10),
            level: 1,
            unit_id: 750,
            ..Figure::default()
        };
        wolf.stats.life.base = 100;
        wolf.job.id = JobId::WARRIOR_NOTHING;
        world.insert(1, hero);
        world.insert(2, wolf);
        world
    }

    fn run(world: &mut World, ticks: u32) {
        for _ in 0..ticks {
            world.tick += 1;
            world.step_spells();
            world.step_projectiles();
        }
    }

    fn life_used(world: &World, f: u16) -> u16 {
        world.figure(f).unwrap().stats.life.used
    }

    /// SPELL-01-09 / 0x00728D60: the keys AddSpell clears are chosen by the spell's line, not
    /// its job; a key the engine did not write is absent from the slot's xdata map.
    #[test]
    fn add_spell_writes_the_lines_initial_xdata_keys() {
        let mut w = arena();
        let cases: &[(u16, u16, &[u8])] = &[
            (9001, 0x01, &[key::TICK_COUNT, key::DOUBLE_DAMAGE]),
            (9002, 0x13, &[key::DOUBLE_DAMAGE]),
            (
                9003,
                0x0E,
                &[key::AUX_TICKS, key::TICK_COUNT, key::DOUBLE_DAMAGE],
            ),
            (
                9004,
                0x17,
                &[key::AUX_TICKS, key::PESTILENCE_DAMAGE, key::DOUBLE_DAMAGE],
            ),
            (9005, 0x8C, &[key::AUX_TICKS, key::CONSERVATION_SHIELD]),
            (9006, 0x8B, &[key::ENTITY_INDEX_3]),
            (
                9007,
                0x82,
                &[key::AUX_TICKS, key::STAT_MODIFIER, key::STAT_MODIFIER_2],
            ),
            (
                9008,
                0xE5,
                &[
                    key::AUX_TICKS,
                    key::STAT_MODIFIER,
                    key::STAT_MODIFIER_2,
                    key::STAT_MODIFIER_3,
                    key::STAT_MODIFIER_4,
                ],
            ),
            (9009, 0x5A, &[]),
        ];
        for &(spell, line, _) in cases {
            w.handlers.spells.insert_row(row(spell, line, 0, 1, &[0]));
        }
        for &(spell, line, want) in cases {
            let slot = w
                .add_spell(spell, SpellTarget::figure(1), SpellTarget::figure(2))
                .expect("the slot enters");
            let got: Vec<u8> = w
                .handlers
                .spell_table
                .get(slot)
                .expect("the slot")
                .xdata
                .iter()
                .map(|(&k, &v)| {
                    assert_eq!(v, 0, "line {line:#X} key {k:#X} enters as zero");
                    k
                })
                .collect();
            let mut sorted = want.to_vec();
            sorted.sort_unstable();
            assert_eq!(got, sorted, "line {line:#X}");
        }
    }

    #[test]
    fn fire_burst_hits_then_burns_until_the_count_runs_out() {
        let mut w = arena();
        w.add_spell(1, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        run(&mut w, 1);
        assert_eq!(life_used(&w, 2), 4);
        run(&mut w, 20);
        assert_eq!(life_used(&w, 2), 5, "one burn every 2000 ms");
        run(&mut w, 200);
        // 4, then the runs at counts 1..=6 burn 1 each (the count must pass Params[2] = 5).
        assert_eq!(life_used(&w, 2), 10);
        assert!(w.handlers.spell_table.is_empty());
    }

    #[test]
    fn ice_burst_freezes_and_counts_its_damage_down() {
        let mut w = arena();
        w.add_spell(9, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        run(&mut w, 1);
        assert_eq!(life_used(&w, 2), 5);
        assert!(w.figure(2).unwrap().has_flag(figure_flags::FREEZED));
        run(&mut w, 20);
        assert!(!w.figure(2).unwrap().has_flag(figure_flags::FREEZED));
        assert_eq!(life_used(&w, 2), 9);
        run(&mut w, 200);
        assert_eq!(life_used(&w, 2), 15);
        assert!(w.handlers.spell_table.is_empty());
        assert!(!w.figure(2).unwrap().has_flag(HAS_SPELLS));
    }

    #[test]
    fn freeze_holds_the_target_for_its_time_and_shows_the_hit() {
        let mut w = arena();
        w.handlers.spells.insert_row(row(280, 9, 0, 1, &[3000]));
        w.add_spell(280, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        run(&mut w, 1);
        assert!(w.figure(2).unwrap().has_flag(figure_flags::FREEZED));
        let hit: Vec<_> = w
            .visual_effects
            .iter()
            .map(|(_, e)| (e.kind, e.length, e.line))
            .collect();
        assert_eq!(hit, vec![(crate::effects::kind::SPELL_HIT_TARGET, 30, 9)]);
        run(&mut w, 29);
        assert!(w.figure(2).unwrap().has_flag(figure_flags::FREEZED));
        run(&mut w, 1);
        assert!(!w.figure(2).unwrap().has_flag(figure_flags::FREEZED));
        assert!(!w.figure(2).unwrap().has_flag(SHIELDED));
        assert!(w.handlers.spell_table.is_empty());
    }

    /// ITEM-01-7: the spell-cost sets cut the price by the line (aura or not), worked out on the
    /// row's own cost; the special units pay 75 % first.
    #[test]
    fn set_effects_cut_the_mana_cost_by_the_line() {
        use crate::items::set_effect::{AURA_COST, SPELL_COST};
        let mut w = arena();
        w.handlers.spells.insert_line(LineRow {
            id: 77,
            aura: true,
            ..LineRow::default()
        });
        let plain = row(500, 1, 100, 1, &[]);
        let aura = row(501, 77, 100, 1, &[]);
        let mut f = Figure::default();
        let cost = |w: &World, f: &Figure, r: &SpellRow| w.handlers.spells.mana_cost(f, r);
        assert_eq!(cost(&w, &f, &plain), 100);
        f.set_bonus = SPELL_COST;
        assert_eq!((cost(&w, &f, &plain), cost(&w, &f, &aura)), (80, 100));
        f.set_bonus = AURA_COST;
        assert_eq!((cost(&w, &f, &plain), cost(&w, &f, &aura)), (100, 67));
        // The special unit: 75 first, the cut (20 of 100) comes off that.
        f.set_bonus = SPELL_COST;
        f.unit_id = 0x222;
        f.flags |= 0x0800_0000;
        assert_eq!(cost(&w, &f, &plain), 55);
        // A cut as big as the cost leaves 1.
        let tiny = row(502, 1, 1, 1, &[]);
        assert_eq!(cost(&w, &f, &tiny), 1);
    }

    /// ITEM-01-7: the critical-magic and healing sets double an amount when `roll(100) < 26`, and
    /// draw only for a wearer.
    #[test]
    fn the_doubling_sets_roll_26_in_101_and_only_for_a_wearer() {
        use crate::items::set_effect::{HEALING, SPELL_CRITICAL};
        let mut w = arena();
        let before = w.rng.words();
        assert_eq!(w.set_double(1, SPELL_CRITICAL, 10), 10, "no set, no draw");
        assert_eq!(w.rng.words(), before);
        w.figure_mut(1).unwrap().set_bonus = SPELL_CRITICAL;
        let mut mirror = w.rng;
        let mut doubled = 0;
        for _ in 0..404 {
            let expect = if mirror.draw(100) < 26 { 20 } else { 10 };
            let got = w.set_double(1, SPELL_CRITICAL, 10);
            assert_eq!(got, expect);
            doubled += u32::from(got == 20);
        }
        assert!(doubled > 60 && doubled < 150, "about 26 in 101: {doubled}");
        // Another set's effect does not double.
        assert_eq!(w.set_double(1, HEALING, 10), 10);
    }

    #[test]
    fn healing_restores_life_by_charisma() {
        let mut w = arena();
        w.figure_mut(1).unwrap().stats.life.used = 30;
        w.add_spell(19, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        assert_eq!(life_used(&w, 1), 30 - 16);
    }

    #[test]
    fn a_thorn_shield_answers_blows_and_ends() {
        let mut w = arena();
        w.add_spell(49, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        assert!(w.has_spell_line(1, 47));
        w.deal_damage(2, 1, 5);
        run(&mut w, 1);
        assert_eq!(life_used(&w, 2), 3, "the thorns of spell 64");
        run(&mut w, 300);
        assert!(!w.has_spell_line(1, 47));
        assert!(!w.figure(1).unwrap().has_flag(SHIELDED));
    }

    fn slots_of_line(w: &World, figure: u16, line: u16) -> Vec<u16> {
        let table = &w.handlers.spell_table;
        table
            .on_figure(figure)
            .iter()
            .copied()
            .filter(|i| table.get(*i).is_some_and(|s| s.line == line))
            .collect()
    }

    /// SPELL-01-11: the replace lines end the older spell of their line.
    #[test]
    fn refresh_replaces_the_older_spell_of_a_replace_line() {
        let mut w = arena();
        w.handlers
            .spells
            .insert_row(row(54, 0x34, 0, 2, &[14, 30000]));
        w.add_spell(54, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        assert_eq!(slots_of_line(&w, 1, 0x34).len(), 1);
        w.add_spell(54, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        assert_eq!(
            slots_of_line(&w, 1, 0x34).len(),
            1,
            "the older Strength ended"
        );
    }

    /// SPELL-01-11: the ability lines are in the Refresh switch (case 0, with the partner rule),
    /// but their handlers never call Refresh — a second ability coexists with the first, and the
    /// switch's partner arm (0x0072A09A) is unreachable. Both marks coexist; the figure flag is
    /// released only when the last slot holding it ends.
    #[test]
    fn the_ability_pairs_coexist() {
        let mut w = arena();
        w.handlers
            .spells
            .insert_row(row(1584, 0x94, 0, 2, &[10000, 200, 10, 10]));
        w.handlers
            .spells
            .insert_row(row(1588, 0x98, 0, 2, &[15000, 300]));
        w.add_spell(1584, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        assert!(w.has_spell_line(1, 0x94));
        w.add_spell(1588, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        assert!(w.has_spell_line(1, 0x98));
        assert!(
            w.has_spell_line(1, 0x94),
            "no ability handler calls Refresh: the War Cry runs on"
        );
    }

    /// SPELL-01-11: Pestilence refuses a second cast while one runs (0x0072A225 returns 0).
    #[test]
    fn pestilence_refuses_a_second_while_one_runs() {
        let mut w = arena();
        w.handlers
            .spells
            .insert_row(row(27, 0x17, 0, 1, &[1, 2000, 1, 100, 4]));
        w.add_spell(27, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        run(&mut w, 1);
        assert_eq!(slots_of_line(&w, 2, 0x17).len(), 1);
        w.add_spell(27, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        run(&mut w, 1);
        assert_eq!(
            slots_of_line(&w, 2, 0x17).len(),
            1,
            "the second Pestilence died in its refresh"
        );
    }

    /// SPELL-01-11: a control spell is refused while the target carries any other control
    /// spell (0x0072A11A: the lines 0x2E, 0x6C, 0x78, 0x7A, 0xC5, 0xED are one family).
    #[test]
    fn a_control_spell_refuses_while_another_is_carried() {
        let mut w = arena();
        w.handlers
            .spells
            .insert_row(row(1436, 0x7A, 0, 1, &[4000, 1, 1, 2, 3, 1, 4]));
        w.handlers
            .spells
            .insert_row(row(1412, 0x6C, 0, 1, &[5000, 2, 1]));
        w.add_spell(1436, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        run(&mut w, 1);
        assert!(w.has_spell_line(2, 0x7A), "the Charm took hold");
        w.add_spell(1412, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        run(&mut w, 1);
        assert!(
            !w.has_spell_line(2, 0x6C),
            "the Dominate Animal died: the wolf is already controlled"
        );
        assert!(w.has_spell_line(2, 0x7A));
    }

    /// SPELL-01-11: Manashield (0x0072A244) ends an older spell only when the new one's first
    /// requirement level is higher; equal or lower coexist.
    #[test]
    fn manashield_only_replaces_a_lower_requirement_level() {
        let mut w = arena();
        let mut low = row(3074, 0xDA, 0, 2, &[15000]);
        low.requirements[0] = [6, 1, 1];
        let mut high = row(3075, 0xDA, 0, 2, &[15000]);
        high.requirements[0] = [6, 1, 2];
        w.handlers.spells.insert_row(low);
        w.handlers.spells.insert_row(high);
        w.add_spell(3074, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        w.add_spell(3075, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        let carried = slots_of_line(&w, 1, 0xDA);
        assert_eq!(carried.len(), 1, "the level-1 spell ended");
        assert_eq!(
            w.handlers.spell_table.get(carried[0]).map(|s| s.spell),
            Some(3075)
        );
        w.add_spell(3074, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        assert_eq!(
            slots_of_line(&w, 1, 0xDA).len(),
            2,
            "a lower level coexists"
        );
    }

    /// SPELL-01-11: a line outside the refresh switch does nothing — two Poisons stack.
    #[test]
    fn a_line_outside_the_refresh_groups_stacks() {
        let mut w = arena();
        w.handlers
            .spells
            .insert_row(row(18, 5, 0, 1, &[1, 2000, 30]));
        w.add_spell(18, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        w.add_spell(18, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        run(&mut w, 1);
        assert_eq!(slots_of_line(&w, 2, 5).len(), 2);
    }

    /// The aura pick's line conditions (0x0072FD40): Aura Light only undead without Hallow,
    /// the Hypnotize aura no carrier of a Hypnotize. The pick runs on the aura's first run.
    #[test]
    fn the_aura_conditions_filter_the_pick() {
        let friend_wolf = |w: &mut World, index: u16, cell: crate::Cell, undead: bool| {
            let mut f = Figure {
                cell,
                level: 1,
                unit_id: 750,
                ..Figure::default()
            };
            f.stats.life.base = 100;
            f.job.id = JobId::WARRIOR_NOTHING;
            if undead {
                f.flags |= figure_flags::UNDEAD;
            }
            w.insert(index, f);
        };
        // Aura Light (spell 1112, line 114) channels Hallow (spell 60) at kind-2 targets; only
        // an undead one without Hallow is a candidate.
        let mut w = arena();
        w.handlers
            .spells
            .insert_row(row(60, 58, 0, 1, &[5, 2000, 6]));
        w.handlers
            .spells
            .insert_row(row(1112, 114, 0, 1, &[2000, 2, 9, 30, 10, 2, 60, 1, 10]));
        friend_wolf(&mut w, 2, crate::Cell::new(11, 10), true);
        friend_wolf(&mut w, 3, crate::Cell::new(12, 10), false);
        w.add_spell(1112, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        let delivered: Vec<u16> = w
            .handlers
            .spell_table
            .deliveries
            .iter()
            .filter_map(|d| match d.payload {
                Payload::SubSpell(60) => Some(d.target),
                _ => None,
            })
            .collect();
        assert_eq!(delivered, vec![2], "only the undead wolf is a candidate");
        run(&mut w, 3);
        assert!(
            w.has_spell_line(2, 58),
            "the Hallow landed on the undead wolf"
        );
        // A carrier of a Hypnotize line is not picked by the Hypnotize aura (0x7F); the clean
        // wolf beside it is.
        let mut w = arena();
        w.handlers
            .spells
            .insert_row(row(21, 0x15, 0, 1, &[2000, 9, 4]));
        w.handlers
            .spells
            .insert_row(row(1220, 0x7F, 0, 1, &[2000, 2, 9, 30, 10, 2, 21, 1, 10]));
        friend_wolf(&mut w, 3, crate::Cell::new(12, 10), false);
        w.figure_mut(2).unwrap().stats.mana.base = 40;
        w.add_spell(21, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        run(&mut w, 1);
        assert!(w.has_spell_line(2, 0x15), "the wolf is held");
        w.add_spell(1220, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        let delivered: Vec<u16> = w
            .handlers
            .spell_table
            .deliveries
            .iter()
            .filter_map(|d| match d.payload {
                Payload::SubSpell(21) => Some(d.target),
                _ => None,
            })
            .collect();
        assert_eq!(
            delivered,
            vec![3],
            "the held wolf is skipped, the clean one picked"
        );
    }

    /// The Healing Aura's hurt rule (0x0072FD40 case 0x67): only a figure with missing life is a
    /// candidate — the engine keeps one while its carried healing power (the Params[0] of its
    /// Healing-line spells) is less than its missing life, which for an instant-heal carrier
    /// reduces to "hurt".
    #[test]
    fn the_healing_aura_skips_the_healthy() {
        let mut w = arena();
        let mut friend = Figure {
            cell: crate::Cell::new(12, 10),
            level: 1,
            owner: 1,
            ..Figure::default()
        };
        friend.stats.life.base = 100;
        friend.stats.charisma.base = 40;
        friend.job.id = JobId::WARRIOR_NOTHING;
        w.insert(3, friend);
        w.handlers
            .spells
            .insert_row(row(1040, 103, 0, 2, &[1000, 0, 9, 0, 0, 1, 1720, 0, 3]));
        w.figure_mut(3).unwrap().stats.life.used = 10;
        w.add_spell(1040, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        let delivered: Vec<u16> = w
            .handlers
            .spell_table
            .deliveries
            .iter()
            .filter_map(|d| match d.payload {
                Payload::SubSpell(1720) => Some(d.target),
                _ => None,
            })
            .collect();
        assert_eq!(
            delivered,
            vec![3],
            "the healthy hero is no candidate, the hurt friend is"
        );
    }

    /// 0x0072FD40, its final pick: the pulse goes to the friend with the least life left in percent,
    /// the first met on a tie, without a draw from the RNG.
    #[test]
    fn the_healing_aura_takes_the_most_wounded() {
        for (hurt, want) in [([10, 60, 30], 4), ([60, 20, 60], 3), ([5, 5, 6], 5)] {
            let mut w = arena();
            for (i, used) in hurt.into_iter().enumerate() {
                let slot = 3 + i as u16;
                let mut friend = Figure {
                    cell: crate::Cell::new(12 + i as u16, 10),
                    level: 1,
                    owner: 1,
                    ..Figure::default()
                };
                friend.stats.life.base = 100;
                friend.stats.life.used = used;
                friend.stats.charisma.base = 40;
                friend.job.id = JobId::WARRIOR_NOTHING;
                w.insert(slot, friend);
            }
            w.handlers
                .spells
                .insert_row(row(1040, 103, 0, 2, &[1000, 0, 9, 0, 0, 1, 1720, 0, 3]));
            w.add_spell(1040, SpellTarget::figure(1), SpellTarget::figure(1))
                .unwrap();
            run(&mut w, 1);
            let delivered: Vec<u16> = w
                .handlers
                .spell_table
                .deliveries
                .iter()
                .filter_map(|d| match d.payload {
                    Payload::SubSpell(1720) => Some(d.target),
                    _ => None,
                })
                .collect();
            assert_eq!(delivered, vec![want], "life used {hurt:?}");
        }
    }

    #[test]
    fn the_cast_test_checks_relation_mana_handler_and_recharge() {
        let mut w = arena();
        assert_eq!(w.can_cast(1, 14, 2), Ok(()));
        assert_eq!(w.can_cast(1, 14, 1), Err(CastError::WrongRelation));
        assert_eq!(w.can_cast(1, 19, 1), Ok(()));
        assert_eq!(w.can_cast(1, 999, 2), Err(CastError::UnknownSpell));
        assert_eq!(w.can_cast(1, 1076, 1), Ok(()), "an aura (job 73)");
        // Line 57 has no spell job (AddSpell gives it job 0): the cast is accepted and nothing
        // runs (SPELL-01-34; before it our test took the engine's stored slot for a refusal).
        w.handlers
            .spells
            .insert_row(row(59, 57, 5, 2, &[15, 3, 60, 0, 2000, 30000]));
        assert_eq!(w.can_cast(1, 59, 1), Ok(()));
        w.stamp_recast(1, 14, false);
        assert_eq!(w.can_cast(1, 14, 2), Err(CastError::Recharging));
        w.tick += 20;
        assert_eq!(w.can_cast(1, 14, 2), Ok(()));
        w.figure_mut(1).unwrap().stats.mana.used = 30;
        assert_eq!(w.can_cast(1, 14, 2), Err(CastError::NotEnoughMana));
    }

    #[test]
    fn a_kill_sends_the_caster_back_to_idle() {
        let mut w = arena();
        w.figure_mut(2).unwrap().stats.life.base = 10;
        w.order_cast(1, 14, 2);
        let mut planner = crate::GridPlanner;
        let mut resolved = false;
        for _ in 0..40 {
            w.step(&mut planner);
            if w.figure(2).unwrap().has_flag(figure_flags::DEAD) {
                resolved = true;
                break;
            }
        }
        assert!(resolved, "the cast killed the wolf");
        assert_eq!(w.figure(1).unwrap().job.id, JobId::WARRIOR_NOTHING);
        assert_eq!(w.figure(1).unwrap().stats.mana.used, 15);
    }

    #[test]
    fn rows_decode_from_their_76_bytes() {
        let mut b = vec![0u8; 76];
        b[0] = 14;
        b[2] = 18;
        b[16] = 15;
        b[18..22].copy_from_slice(&1000u32.to_le_bytes());
        b[22..26].copy_from_slice(&2000u32.to_le_bytes());
        b[26] = 1;
        b[28] = 15;
        b[30] = 1;
        b[31] = 1;
        b[32] = 10;
        let row = SpellRow::from_bytes(&b).unwrap();
        assert_eq!(row.id, 14);
        assert_eq!(row.recast_ticks(), 20);
        assert_eq!(row.param(0), 10);
        assert!(SpellRow::from_bytes(&b[..70]).is_none());
    }

    fn position_row(id: u16, line: u16, rel: u8, params: &[u32]) -> SpellRow {
        SpellRow {
            target_kind: 4,
            ..row(id, line, 10, rel, params)
        }
    }

    #[test]
    fn the_spiral_is_the_engines_offset_table() {
        let s = spiral();
        assert_eq!(
            &s[..9],
            &[
                (0, 0),
                (1, 0),
                (0, 1),
                (-1, 0),
                (0, -1),
                (1, 1),
                (-1, 1),
                (-1, -1),
                (1, -1)
            ]
        );
        // Then the distance-2 cells, then (1, 2) (found before (2, 1): the lower index) and its
        // turns.
        assert_eq!(&s[9..13], &[(2, 0), (0, 2), (-2, 0), (0, -2)]);
        assert_eq!(&s[13..17], &[(1, 2), (-2, 1), (-1, -2), (2, -1)]);
        assert_eq!(s.len(), 10_001);
    }

    #[test]
    fn a_blessing_raises_by_the_casters_power_and_restores() {
        let mut w = arena();
        // Strength (spell 54, line 52): Params {14, 30000}; charisma 40 -> (40+15)*14*2/100 = 15.
        w.handlers
            .spells
            .insert_row(row(54, 52, 25, 2, &[14, 30000]));
        w.add_spell(54, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        assert_eq!(w.figure(1).unwrap().stats.strength.buff, 15);
        run(&mut w, 299);
        assert_eq!(
            w.figure(1).unwrap().stats.strength.buff,
            15,
            "30000 ms = 300 ticks"
        );
        run(&mut w, 1);
        assert_eq!(w.figure(1).unwrap().stats.strength.buff, 0);
        assert!(w.handlers.spell_table.is_empty());
    }

    #[test]
    fn a_curse_lowers_by_its_row_and_a_second_one_replaces_it() {
        let mut w = arena();
        // Slowness (spell 23, line 4): walking speed -14 % for 30000 ms.
        w.handlers
            .spells
            .insert_row(row(23, 4, 20, 1, &[14, 30000]));
        w.add_spell(23, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        run(&mut w, 1);
        assert_eq!(w.figure(2).unwrap().stats.walk_speed.buff, -14);
        w.add_spell(23, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        run(&mut w, 1);
        assert_eq!(
            w.figure(2).unwrap().stats.walk_speed.buff,
            -14,
            "Refresh ends the old one"
        );
        assert_eq!(w.handlers.spell_table.len(), 1);
        run(&mut w, 400);
        assert_eq!(w.figure(2).unwrap().stats.walk_speed.buff, 0);
    }

    #[test]
    fn pain_area_strikes_the_enemies_within_its_radius() {
        let mut w = arena();
        // Pain Area (spell 30, line 28): 5 damage within 10 of the position.
        w.handlers
            .spells
            .insert_row(position_row(30, 28, 1, &[5, 10]));
        let mut far = w.figure(2).unwrap().clone();
        far.cell = crate::Cell::new(40, 40);
        w.insert(3, far);
        w.add_spell(
            30,
            SpellTarget::figure(1),
            SpellTarget::cell(crate::Cell::new(12, 10)),
        )
        .unwrap();
        run(&mut w, 1);
        assert_eq!(life_used(&w, 2), 5);
        assert_eq!(life_used(&w, 3), 0, "outside the radius");
        assert_eq!(life_used(&w, 1), 0, "not an enemy");
    }

    #[test]
    fn a_rain_drops_its_falls_and_they_cast_the_sub_spell_where_they_land() {
        let mut w = arena();
        // Rain of Fire (spell 76, line 73): 10 waves every 1000 ms of 3 falls within 5, each
        // casting Fire Burst (spell 1).
        w.handlers
            .spells
            .insert_row(position_row(76, 73, 1, &[1000, 10, 5, 3, 1]));
        for (k, x) in (20..25u16).enumerate() {
            for y in 20..25u16 {
                let mut wolf = w.figure(2).unwrap().clone();
                wolf.cell = crate::Cell::new(x, y);
                w.insert(10 + k as u16 * 5 + (y - 20), wolf);
            }
        }
        w.add_spell(
            76,
            SpellTarget::figure(1),
            SpellTarget::cell(crate::Cell::new(22, 22)),
        )
        .unwrap();
        run(&mut w, 1);
        assert_eq!(w.handlers.spell_table.deliveries.len(), 3);
        let falls = w
            .visual_effects
            .iter()
            .filter(|(_, e)| e.kind == crate::effects::kind::METEOR_FALL)
            .count();
        assert_eq!(falls, 3);
        let mut landed_on = 0;
        for _ in 0..140 {
            run(&mut w, 1);
            landed_on += w
                .take_events()
                .iter()
                .filter(|e| matches!(e, GameEvent::SpellAdded { spell: 1, .. }))
                .count();
        }
        assert!(landed_on > 0, "some falls hit the pack");
        assert!(w.handlers.spell_table.deliveries.is_empty());
    }

    #[test]
    fn a_fire_ball_flies_and_its_burn_lands() {
        let mut w = arena();
        w.handlers
            .spells
            .insert_row(row(6, 13, 30, 1, &[10, 2, 15, 2000, 1572]));
        w.handlers
            .spells
            .insert_row(row(1572, 147, 0, 1, &[10, 2, 5, 2000]));
        let mut wolf = w.figure(2).unwrap().clone();
        wolf.cell = crate::Cell::new(20, 10);
        w.insert(2, wolf);
        w.add_spell(6, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        run(&mut w, 1);
        // Distance 10 -> 10 * 1400 / 5000 = 2 ticks of flight; it lands in the effects stage after
        // them and the burn runs in the next spell pass.
        assert_eq!(life_used(&w, 2), 0);
        run(&mut w, 4);
        assert_eq!(
            life_used(&w, 2),
            10,
            "the burn's first hit, Params[0] of spell 1572"
        );
    }

    #[test]
    fn an_aura_pulses_its_sub_spell_onto_an_enemy_and_pays_mana() {
        let mut w = arena();
        // Aura of Weakness (spell 896, line 88): every 1000 ms, within 9, enemies (kind 2), the
        // sub-spell Weaken 37 (line 35, strength -20 for 30000 ms), 3 mana a pulse.
        w.handlers
            .spells
            .insert_row(row(896, 88, 10, 2, &[1000, 2, 9, 30, 10, 2, 37, 1, 3]));
        w.handlers
            .spells
            .insert_row(row(37, 35, 0, 1, &[20, 30000]));
        w.add_spell(896, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        assert!(w.figure(1).unwrap().has_flag(AURA_RUNNING));
        assert_eq!(w.figure(1).unwrap().stats.mana.used, 3);
        run(&mut w, 3);
        assert_eq!(w.figure(2).unwrap().stats.strength.buff, -20);
        // The wolf carries Weaken now: the next pulse finds nobody and costs nothing.
        run(&mut w, 10);
        assert_eq!(w.figure(1).unwrap().stats.mana.used, 3);
    }

    #[test]
    fn freeze_area_holds_the_enemies_around_its_position_and_lets_them_go() {
        let mut w = arena();
        // Freeze Area (spell 3050, line 207): 8000 ms, within 11, at most 9 figures.
        w.handlers
            .spells
            .insert_row(position_row(3050, 207, 1, &[8000, 11, 9]));
        w.add_spell(
            3050,
            SpellTarget::figure(1),
            SpellTarget::cell(crate::Cell::new(11, 11)),
        )
        .unwrap();
        run(&mut w, 1);
        assert!(w.figure(2).unwrap().has_flag(figure_flags::FREEZED));
        assert!(
            !w.figure(1).unwrap().has_flag(figure_flags::FREEZED),
            "the caster"
        );
        run(&mut w, 80);
        assert!(!w.figure(2).unwrap().has_flag(figure_flags::FREEZED));
        assert!(w.handlers.spell_table.is_empty());
    }

    #[test]
    fn a_summon_appears_by_its_master_and_costs_upkeep() {
        let mut w = arena();
        // Ring 1 around the caster is +x (the wolf), +y (work-marked), -x (another figure), -y.
        // The summon search must take the last one, not the work-marked cell.
        let work = crate::Cell::new(10, 11);
        let state = w.grid.cell(work).unwrap();
        w.grid.set_dynamic(
            work,
            state.flags | crate::map::cell_flags::WORK,
            state.sector,
            state.path_bits,
        );
        w.insert(
            3,
            Figure {
                cell: crate::Cell::new(9, 10),
                unit_id: 750,
                ..Figure::default()
            },
        );
        // Summon Skeleton (spell 31, line 29): unit 609, 1 mana every 6000 ms.
        w.handlers
            .spells
            .insert_row(row(31, 29, 10, 2, &[6000, 1, 609]));
        w.add_spell(31, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        run(&mut w, 1);
        let summoned = w
            .figures()
            .find(|(_, f)| f.unit_id == 609)
            .map(|(i, _)| i)
            .unwrap();
        assert_eq!(w.figure(summoned).unwrap().master, 1);
        assert_eq!(w.figure(summoned).unwrap().owner, 1);
        assert_eq!(w.figure(summoned).unwrap().cell, crate::Cell::new(10, 9));
        run(&mut w, 60);
        assert_eq!(w.figure(1).unwrap().stats.mana.used, 1);
    }
    /// SPELL-01-36 (STUBS-011): the jobs 53/54/125 have no line at all, so `handler_kind`
    /// returning `None` for them is the engine's shape, not a gap. The lines *numbered* 53/54 are
    /// jobs 46/47 ("Spell Area Strengthen", "Spell Guard") and are implemented; job 10's only line
    /// (87 Spell Stone) has no shipped row, and job 0 is the five lines the switch leaves out
    /// (57, 71, 77, 78, 242).
    #[test]
    fn the_spell_jobs_without_a_line_are_no_gap() {
        assert_eq!(spell_job(53), 46, "line 53 is the STRENGTH area");
        assert_eq!(spell_job(54), 47, "line 54 is Guard");
        assert!(handler_kind(46).is_some() && handler_kind(47).is_some());
        for line in [57u16, 71, 77, 78, 242] {
            assert_eq!(spell_job(line), 0, "line {line} has no job");
        }
        for job in [53u16, 54, 125] {
            assert!(
                SPELL_JOBS.iter().all(|(j, _)| *j != job),
                "no line maps to job {job}"
            );
            assert!(handler_kind(job).is_none(), "job {job} has no handler");
        }
        assert_eq!(spell_job(87), 10, "job 10's only line (Spell Stone)");
    }

    struct CastOutcome {
        cast_target: Option<(u8, u16, u16)>,
        hero_end: Option<crate::Cell>,
        final_job: JobId,
        moved: bool,
        victim_hit: u16,
        seq: Vec<(u16, u16, u16)>,
    }

    fn cast_scene(
        target: crate::Cell,
        hero_at: crate::Cell,
        blocked: &[(crate::Cell, u16)],
    ) -> (World, CastOutcome) {
        let mut w = arena();
        w.jobs = crate::JobTable::from_millis(&[
            (JobId::WARRIOR_NOTHING, 500),
            (JobId::MANUAL_WALK_TO_TARGET, 790),
            (JobId::PRE_CAST, 500),
            (JobId::CAST, 500),
            (JobId::CAST_RESOLVE, 500),
            (JobId::CAST_POST_RESOLVE, 500),
        ]);
        {
            let b = w.figure_mut(2).unwrap();
            b.cell = crate::Cell::new(60, 60);
            b.destination = b.cell;
        }
        // An enemy at the clicked cell: the radius-1 area spell damages it only when the
        // spell lands on the clicked cell itself, not on a nudged walk cell.
        let mut victim = w.figure(2).unwrap().clone();
        victim.cell = target;
        victim.destination = target;
        victim.stats.life.used = 0;
        w.insert(3, victim);
        for &(cell, extra) in blocked {
            let st = *w.grid.cell(cell).unwrap();
            w.grid.set_dynamic(
                cell,
                st.flags | extra | crate::map::cell_flags::BLOCKED,
                0,
                0,
            );
        }
        {
            let f = w.figure_mut(1).unwrap();
            f.cell = hero_at;
            f.destination = hero_at;
            f.stats.get_mut(crate::stats::AttributeId::WalkSpeed).base = 100;
            for a in [
                crate::stats::AttributeId::Stamina,
                crate::stats::AttributeId::Strength,
                crate::stats::AttributeId::Dexterity,
                crate::stats::AttributeId::Agility,
            ] {
                f.stats.get_mut(a).base = 50;
            }
            f.job.id = JobId::WARRIOR_NOTHING;
        }
        w.handlers
            .spells
            .insert_row(position_row(30, 28, 1, &[5, 1]));
        w.try_order_cast_at(1, 30, target)
            .expect("the click is accepted");
        let mut seq = vec![(0u16, 0u16, 0u16)];
        let mut cast_target = None;
        for _ in 0..3000 {
            w.step(&mut crate::GridPlanner);
            let (job_id, cell) = {
                let f = w.figure(1).unwrap();
                (f.job.id, f.cell)
            };
            let now = (job_id.0, cell.x, cell.y);
            if seq.last() != Some(&now) {
                seq.push(now);
            }
            for e in w.take_events() {
                if matches!(e, GameEvent::SpellAdded { spell: 30, .. }) {
                    let t = w.figure(1).unwrap().job.target;
                    cast_target = Some((t.kind, t.x, t.y));
                }
            }
            if cast_target.is_some() && job_id == JobId::WARRIOR_NOTHING {
                break;
            }
        }
        let (hero_end, final_job, used) = {
            let f = w.figure(1).unwrap();
            (f.cell, f.job.id, w.figure(3).unwrap().stats.life.used)
        };
        let outcome = CastOutcome {
            cast_target,
            hero_end: Some(hero_end),
            final_job,
            moved: hero_end != hero_at,
            victim_hit: used,
            seq,
        };
        (w, outcome)
    }

    /// PATH-01-T4 (0x006D2484, 0x0074EAE0) and SPELL-01-31: a player's ground click on any
    /// in-map cell is a valid cast order (0x006F8C06 accepts target kind 4/5 when the cell is in
    /// the map, 0x006FE5B0). The caster walks to a target cell that 0x006D2484 replaces, when
    /// its sector is 0, by the first standing place of the offset-table spiral (0x0074EAE0,
    /// rings 1..=15 for kinds 4/5, in the caster's sector). The spell still lands on the
    /// clicked cell (the job's target words are not changed).
    ///
    /// **In range is no raw-distance shortcut** (original read, ai225 follow-up): 0x006F8C06's
    /// range test (0x00699EB0 on the raw clicked cell) runs only when its check argument is set
    /// (the player's third-person avatar; 0 in the RTS camera) and only accepts or refuses the
    /// order; 0x006FB310 writes next job 125 (0x006C5580 with 0x7d; job 42 is WarriorNothing);
    /// 0x006E2A50 sets pathing mode 2, walk_to to the cell and the spell row's min/max range
    /// (0x006B6790). The walk handler 0x007693A0 for pathing mode 2 calls 0x00722180 directly
    /// with no distance test; 0x00722180 asks 0x006D2484 for the target cell (nudged for sector
    /// 0), its near branch (distance to that resolved cell <= 0x00679490 max * 150%) still calls
    /// planner 0x006D1C01, and mode 2 there calls 0x00750C25 / 0x0075083D with the resolved cell,
    /// the spell's min/max range and flag 1: the same sight sweep and +500 building-field
    /// horizon shading for position spells as for figures. A cast starts only when 0x006D0362
    /// finds the start cell's goal stamp (returns 0x20): 0x007693A0 turns pathing mode to 1 and
    /// walk_to to the figure's own cell, and its job-125 switch arm (action class 0x00679F40)
    /// faces the target and enters job 103 (0x006EC750). So free ground in range casts at once
    /// (the start is a goal cell), while a building field between caster and target, a building
    /// footprint on the clicked cell or a nudged target centre shades the start and the caster
    /// walks round to a goal cell - in the original too. Old range handling stopped at distance
    /// 15 from the raw cell, and a building field inside the clicked cell shaded every goal so
    /// the order failed at once; both are fixed by the walk target nudge.
    #[test]
    fn a_ground_cast_on_a_blocked_cell_walks_to_the_nudged_target_and_lands_on_the_click() {
        let patch5: Vec<_> = (-2i32..=2)
            .flat_map(|dy| {
                (-2i32..=2)
                    .map(move |dx| (crate::Cell::new((35 + dx) as u16, (10 + dy) as u16), 0u16))
            })
            .collect();
        let footprint: Vec<_> = (-2i32..=2)
            .flat_map(|dy| {
                (-2i32..=2).map(move |dx| {
                    (
                        crate::Cell::new((35 + dx) as u16, (10 + dy) as u16),
                        crate::map::cell_flags::BUILDING_FIELD,
                    )
                })
            })
            .collect();
        let disk12: Vec<_> = (-12i32..=12)
            .flat_map(|dy| {
                (-12i32..=12).filter_map(move |dx| {
                    if dx * dx + dy * dy <= 144 {
                        Some((crate::Cell::new((35 + dx) as u16, (35 + dy) as u16), 0u16))
                    } else {
                        None
                    }
                })
            })
            .collect();
        // A blocked square far larger than the 15 rings: no standing place exists in the
        // spiral (0x0074EAE0 returns 0), so the raw cell stays the target and no goal cell can
        // be reached in the spell's range: the order ends at once (idle), no cast, no hang.
        let huge: Vec<_> = (-20i32..=20)
            .flat_map(|dy| {
                (-20i32..=20)
                    .map(move |dx| (crate::Cell::new((35 + dx) as u16, (35 + dy) as u16), 0u16))
            })
            .collect();
        // A free target with a 3x3 building footprint between it and the caster: the target
        // itself is not nudged (sector != 0), but the blocked building-field cells raise the
        // horizon +500 (0x0075083D) and shade the caster's cell, so the start is no goal cell.
        let wall: Vec<_> = (9i32..=11)
            .flat_map(|dy| {
                (30i32..=32).map(move |x| {
                    (
                        crate::Cell::new(x as u16, dy as u16),
                        crate::map::cell_flags::BUILDING_FIELD,
                    )
                })
            })
            .collect();
        // Addresses of the outcomes (all original code):
        // - a blocked click cell (sector 0) is replaced for the walk by 0x006D2484 ->
        //   0x0074EAE0 (rings 1..=15, lenient, caster's sector), never the spell's landing cell;
        // - mode 2's goal set is 0x00750C25 / 0x0075083D around that cell: max range, the figure
        //   test (flag 1), sector, and the horizon sweep whose blocked building-field cells add
        //   +500 (0x00750644 raise) and shade cells behind them;
        // - 0x006D0362 compares the start cell's goal stamp and returns 0x20 only when the start
        //   IS a goal cell; 0x007693A0 then turns pathing mode to 1 and the job-125 switch arm
        //   enters job 103 (0x006EC750). There is no raw-range shortcut to 103: 0x006F8C06's
        //   range test (0x00699EB0, raw cell) only accepts/refuses the order (third-person
        //   avatar; check=0 in RTS), and the near branch of 0x00722180 still calls 0x006D1C01;
        // - a free target (sector != 0) is not nudged; its start cell is a goal when in range and
        //   seen, so the cast is immediate; behind a building it is shaded and the caster walks.
        let empty: Vec<(crate::Cell, u16)> = Vec::new();
        let cases = [
            (
                "5x5 blocked patch, out of range [0x006D2484->0x0074EAE0 nudge; 0x00750C25/0x0075083D goal band from the nudged cell]",
                crate::Cell::new(35, 10),
                crate::Cell::new(10, 10),
                &patch5,
                Some(crate::Cell::new(23, 10)),
                true,
            ),
            (
                "5x5 blocked patch, in range [0x00750C25 goal stamp -> 0x006D0362 0x20 -> 0x007693A0 case 125 -> 0x006EC750]",
                crate::Cell::new(35, 10),
                crate::Cell::new(28, 10),
                &patch5,
                Some(crate::Cell::new(28, 10)),
                false,
            ),
            (
                "building footprint, out of range [0x006F8C06/0x006FE5B0 accepts; 0x0074EAE0 nudge; 0x0075083D field shade -> walk]",
                crate::Cell::new(35, 10),
                crate::Cell::new(10, 10),
                &footprint,
                Some(crate::Cell::new(37, 6)),
                true,
            ),
            (
                "building footprint, in range [no raw-range shortcut: 0x00750C25 around the 0x006D2484 nudged cell, 0x0075083D building-field shade -> walks]",
                crate::Cell::new(35, 10),
                crate::Cell::new(28, 10),
                &footprint,
                Some(crate::Cell::new(37, 6)),
                true,
            ),
            (
                "radius-12 blocked patch, out of range [0x0074EAE0 first standing (1,12) -> 0x00750C25 goals]",
                crate::Cell::new(35, 35),
                crate::Cell::new(10, 35),
                &disk12,
                Some(crate::Cell::new(22, 42)),
                true,
            ),
            (
                "radius-12 blocked patch, in range [0x00750C25/0x0075083D around the nudged cell; walks into its range]",
                crate::Cell::new(35, 35),
                crate::Cell::new(21, 35),
                &disk12,
                Some(crate::Cell::new(23, 40)),
                true,
            ),
            (
                "free ground, in range [sector != 0, no 0x0074EAE0; start is a 0x00750C25 goal -> 0x006D0362 0x20 -> 0x006EC750 at once]",
                crate::Cell::new(35, 10),
                crate::Cell::new(28, 10),
                &empty,
                Some(crate::Cell::new(28, 10)),
                false,
            ),
            (
                "building between, free target, in range [0x00750C25/0x0075083D +500 horizon shades the caster -> walks around]",
                crate::Cell::new(35, 10),
                crate::Cell::new(28, 10),
                &wall,
                None,
                true,
            ),
        ];
        for (name, target, hero_at, blocked, want_end, want_moved) in cases {
            let (_w, o) = cast_scene(target, hero_at, blocked);
            assert_eq!(
                o.cast_target,
                Some((4, target.x, target.y)),
                "{name}: lands on the clicked cell (target words unchanged)"
            );
            assert!(
                o.victim_hit > 0,
                "{name}: the radius-1 spell hit the enemy on the clicked cell ({} damage)",
                o.victim_hit
            );
            assert_eq!(o.final_job, JobId::WARRIOR_NOTHING, "{name}: order ends");
            assert_eq!(o.moved, want_moved, "{name}: hero moved/did not move");
            if let Some(want_end) = want_end {
                assert_eq!(
                    o.hero_end,
                    Some(want_end),
                    "{name}: walk ends on the goal cell, seq {:?}",
                    o.seq
                );
            }
            assert!(
                o.seq.iter().any(|&(id, _, _)| id == 103),
                "{name}: the cast chain ran (job 103): {:?}",
                o.seq
            );
        }
        let (_w, o) = cast_scene(crate::Cell::new(35, 35), crate::Cell::new(10, 35), &huge);
        assert_eq!(o.cast_target, None, "no place in 15 rings: no cast");
        assert!(!o.moved, "the hero stays where it is");
        assert_eq!(
            o.final_job,
            JobId::WARRIOR_NOTHING,
            "the order ends, no hang"
        );
        assert_eq!(o.seq, vec![(0, 0, 0), (42, 10, 35)]);
    }
}

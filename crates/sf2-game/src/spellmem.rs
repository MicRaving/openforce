// SPDX-License-Identifier: GPL-3.0-or-later
//! Spell records, mana cost and cooldown (`SF2-RULES-A-PARAMS`, `SF2-RULES-B-POWER`,
//! `SF2-RULES-B-PAY`), and the two spell stores (`SF2-SPELLS-MEM-*`): each figure's **memory**
//! (spell id to power factor, last use and ready tick - what a cast tests) and, on the avatar and
//! hero sheets, the **book** (what the learned skills grant) and the **bar** (what was dragged
//! out of it).

use std::collections::BTreeMap;

use sf2_data::tables::{Listing, UnitShare};
use sf2_data::{Record, Value};

use crate::heroes::Who;
use crate::stats::FigureStats;
use crate::world::{EntityId, World};

/// Parameter id of the mana cost (kind 4: value x level), `SF2-RULES-A-PARAMS`.
pub const PARAM_MANA_COST: u32 = 3;
/// Parameter id of the cast time in ms (kind 3).
pub const PARAM_CAST_TIME: u32 = 6;
/// Parameter id of the recast time in ms (kind 3).
pub const PARAM_RECAST: u32 = 7;
/// Parameter id of the first bound of the effect amount.
pub const PARAM_BOUND_A: u32 = 9;
/// Parameter id of the second bound of the effect amount.
pub const PARAM_BOUND_B: u32 = 0x17;
/// Parameter id of the percentage constant of the melee special.
pub const PARAM_PERCENT: u32 = 0x1f;
/// Spells the memory check does not apply to (`SF2-RULES-B-PAY` step 1).
pub const MEMORY_EXEMPT: [u32; 2] = [0x26, 0x4c];
/// The global cooldown every paid cast puts on the whole memory: 2 s (`SF2-SPELLS-MEM-C-COOLDOWN`).
pub const GLOBAL_COOLDOWN_TICKS: u64 = 20;
/// The avatar's bar slots: the spell book dialog's (`SF2-SPELLS-MEM-E-SLOTS`).
pub const AVATAR_BAR_SLOTS: u16 = 8;
/// A hero's bar slots.
pub const HERO_BAR_SLOTS: u16 = 3;

/// One `(id, value, kind)` triple of a spell record (chunk 9002).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Param {
    /// The parameter id.
    pub id: u32,
    /// The stored value, unsigned.
    pub value: u32,
    /// How the evaluator reads it (1..=6).
    pub kind: u32,
}

/// A spell record's id and parameter list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpellRecord {
    /// The spell id.
    pub id: u32,
    /// The `(id, value, kind)` triples.
    pub params: Vec<Param>,
}

/// Index of the triple list in a decoded 9002 record (`Op::Vec12`, `sf2_data::plan`).
const PARAM_LIST: usize = 10;

impl SpellRecord {
    /// A record from explicit triples (tests, scripted spells).
    #[must_use]
    pub fn new(id: u32, params: &[(u32, u32, u32)]) -> Self {
        Self {
            id,
            params: params
                .iter()
                .map(|&(id, value, kind)| Param { id, value, kind })
                .collect(),
        }
    }

    /// Read a decoded chunk-9002 record; `None` when it has another shape.
    #[must_use]
    pub fn of(record: &Record) -> Option<Self> {
        let Value::U32(id) = record.fields.first()? else {
            return None;
        };
        let Value::List(entries) = record.fields.get(PARAM_LIST)? else {
            return None;
        };
        let mut params = Vec::with_capacity(entries.len());
        for entry in entries {
            match entry.as_slice() {
                [Value::U32(id), Value::U32(value), Value::U32(kind)] => params.push(Param {
                    id: *id,
                    value: *value,
                    kind: *kind,
                }),
                _ => return None,
            }
        }
        Some(Self { id: *id, params })
    }

    /// Does the record carry parameter `id`? (`0x0071ecf0`)
    #[must_use]
    pub fn has(&self, id: u32) -> bool {
        self.params.iter().any(|p| p.id == id)
    }

    /// The evaluator `(id, x, level)` of `SF2-RULES-A-PARAMS` (`src: 0x0071ed20`): a missing id
    /// gives 0. With `v` the stored value: kind 1 `v x x`; 2 `v x sqrt(x)`; 3 `v`; 4
    /// `v x (level & 0xffff)`; 5 `v < 1000 -> round(v x x x 0.01 + 0.5)`, else `v - 1000`; 6 only
    /// for ids 0x2c / 0x2d: `v x eval(9 resp. 0x17)`. Any other kind or kind-6 id gives 0
    /// (not read).
    #[must_use]
    pub fn eval(&self, id: u32, x: f32, level: u16) -> f32 {
        let Some(p) = self.params.iter().find(|p| p.id == id) else {
            return 0.0;
        };
        let v = p.value as f32;
        match p.kind {
            1 => v * x,
            2 => v * x.sqrt(),
            3 => v,
            4 => v * f32::from(level),
            5 => {
                if p.value < 1000 {
                    (v * x * x * 0.01 + 0.5).round()
                } else {
                    (p.value - 1000) as f32
                }
            }
            6 => match id {
                0x2c => v * self.eval(PARAM_BOUND_A, x, level),
                0x2d => v * self.eval(PARAM_BOUND_B, x, level),
                _ => 0.0,
            },
            _ => 0.0,
        }
    }

    /// The mana cost of a cast at `level`: `eval(3, 0, level)` = value x level.
    #[must_use]
    pub fn mana_cost(&self, level: u16) -> f32 {
        self.eval(PARAM_MANA_COST, 0.0, level)
    }

    /// The recast time in ticks: `round(eval(7, power) x 0.01)` (ms to 100 ms ticks).
    #[must_use]
    pub fn recast_ticks(&self, power: f32, level: u16) -> u64 {
        let ticks = (self.eval(PARAM_RECAST, power, level) * 0.01).round();
        if ticks > 0.0 {
            ticks as u64
        } else {
            0
        }
    }

    /// The cast time in ms (parameter 6; 0 = instant).
    #[must_use]
    pub fn cast_time_ms(&self, level: u16) -> f32 {
        self.eval(PARAM_CAST_TIME, 0.0, level)
    }
}

/// One spell-memory entry (aspect id `0x14`; `SF2-SPELLS-MEM-A-MAP`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MemoryEntry {
    /// The power factor (float at entry +0x10).
    pub factor: f32,
    /// The tick the entry's cooldown was last started at.
    pub last_used: u64,
    /// The tick at which the spell is ready again.
    pub ready_tick: u64,
}

/// A figure's spell memory: spell id to factor, last use and ready tick. No size limit.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpellMemory {
    entries: BTreeMap<u32, MemoryEntry>,
}

impl SpellMemory {
    /// Put a spell in the memory with a power factor, ready now.
    pub fn learn(&mut self, spell: u32, factor: f32) {
        self.insert(spell, factor, 0, 0);
    }

    /// Insert or replace an entry (`SF2-SPELLS-MEM-A-MAP`).
    pub fn insert(&mut self, spell: u32, factor: f32, last_used: u64, ready_tick: u64) {
        self.entries.insert(
            spell,
            MemoryEntry {
                factor,
                last_used,
                ready_tick,
            },
        );
    }

    /// Erase a spell; absent is no error.
    pub fn forget(&mut self, spell: u32) -> bool {
        self.entries.remove(&spell).is_some()
    }

    /// Apply a unit record's spell-manager list at figure creation: a row whose third word is not
    /// zero inserts `(spell, factor)`, a zero one erases the spell (`SF2-SPELLS-MEM-A-SEED`).
    pub fn seed(&mut self, rows: &[Listing]) {
        for row in rows {
            if row.unknown_0x08 == 0 {
                self.forget(row.id);
            } else {
                self.learn(row.id, record_factor(row.unknown_0x04));
            }
        }
    }

    /// Is the spell in the memory?
    #[must_use]
    pub fn knows(&self, spell: u32) -> bool {
        self.entries.contains_key(&spell)
    }

    /// The entry of a spell.
    #[must_use]
    pub fn entry(&self, spell: u32) -> Option<&MemoryEntry> {
        self.entries.get(&spell)
    }

    /// The memorized spells, ascending by id.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &MemoryEntry)> {
        self.entries.iter().map(|(id, e)| (*id, e))
    }

    /// `power(spell) = level x factor`, the factor 1.0 when the spell is not in the memory
    /// (`SF2-RULES-B-POWER`, virtual slot 0x2c).
    #[must_use]
    pub fn power(&self, spell: u32, level: u16) -> f32 {
        f32::from(level) * self.entries.get(&spell).map_or(1.0, |e| e.factor)
    }

    /// Is the spell off cooldown at `now` (a spell with no entry is)?
    #[must_use]
    pub fn is_ready(&self, spell: u32, now: u64) -> bool {
        self.entries.get(&spell).is_none_or(|e| now >= e.ready_tick)
    }

    /// Start the cooldown of a cast (`SF2-SPELLS-MEM-C-COOLDOWN`): the spell's own ready tick is
    /// `now + floor(recast x (1 - modifiers) + 0.5)`, never less than `now + 1` (a spell with no
    /// entry stores nothing), and then every entry of the memory is raised to at least `now + 20`.
    /// Returns the ready tick of the cast spell.
    pub fn start_cooldown(&mut self, spell: u32, recast: u64, modifiers: f32, now: u64) -> u64 {
        let scaled = (recast as f64 * (1.0 - f64::from(modifiers)) + 0.5).max(0.0) as u64;
        let mut ready = now.saturating_add(scaled.max(1));
        if let Some(entry) = self.entries.get_mut(&spell) {
            entry.last_used = now;
            entry.ready_tick = ready;
        }
        let floor = now.saturating_add(GLOBAL_COOLDOWN_TICKS);
        for entry in self.entries.values_mut() {
            if entry.ready_tick < floor {
                entry.last_used = now;
                entry.ready_tick = floor;
            }
        }
        if let Some(entry) = self.entries.get(&spell) {
            ready = entry.ready_tick;
        }
        ready
    }

    /// A digest of the entries, for the state hash.
    #[must_use]
    pub fn digest(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        for (id, e) in &self.entries {
            for v in [
                u64::from(*id),
                u64::from(e.factor.to_bits()),
                e.last_used,
                e.ready_tick,
            ] {
                for b in v.to_le_bytes() {
                    h ^= u64::from(b);
                    h = h.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
        h
    }
}

/// A record's factor word: the bits of a float (1.0 everywhere but one unit row). A word that is
/// no finite number counts as 1.0.
fn record_factor(bits: u32) -> f32 {
    let factor = f32::from_bits(bits);
    if factor.is_finite() {
        factor
    } else {
        1.0
    }
}

impl FigureStats {
    /// Seed the memory from the spell-manager list of the figure's unit record, as the figure's
    /// creation does (`SF2-SPELLS-MEM-A-SEED`).
    pub fn seed_spells(&mut self, record: &Record) {
        if let Some(share) = UnitShare::of(record) {
            self.spells.seed(&share.listed());
        }
    }
}

/// A list of spells in numbered slots: the shape of the spell book and of the bar
/// (`SF2-SPELLS-MEM-B-BOOK`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpellSlots {
    slots: BTreeMap<u16, u32>,
}

impl SpellSlots {
    /// The spell in a slot.
    #[must_use]
    pub fn get(&self, slot: u16) -> Option<u32> {
        self.slots.get(&slot).copied()
    }

    /// The slot of a spell.
    #[must_use]
    pub fn slot_of(&self, spell: u32) -> Option<u16> {
        self.slots
            .iter()
            .find(|(_, s)| **s == spell)
            .map(|(slot, _)| *slot)
    }

    /// Is the spell in a slot?
    #[must_use]
    pub fn contains(&self, spell: u32) -> bool {
        self.slot_of(spell).is_some()
    }

    /// `(slot, spell)`, ascending by slot.
    pub fn iter(&self) -> impl Iterator<Item = (u16, u32)> + '_ {
        self.slots.iter().map(|(slot, spell)| (*slot, *spell))
    }

    /// The first free slot below `cap`.
    #[must_use]
    pub fn first_free(&self, cap: u16) -> Option<u16> {
        (0..cap).find(|slot| !self.slots.contains_key(slot))
    }

    /// Put a spell at the first free slot unless it is listed already.
    pub fn append(&mut self, spell: u32) -> bool {
        if self.contains(spell) {
            return false;
        }
        let Some(slot) = self.first_free(u16::MAX) else {
            return false;
        };
        self.slots.insert(slot, spell);
        true
    }

    /// Put a spell in a slot; gives back what was there.
    pub fn put(&mut self, slot: u16, spell: u32) -> Option<u32> {
        self.slots.insert(slot, spell)
    }

    /// Empty a slot.
    pub fn take(&mut self, slot: u16) -> Option<u32> {
        self.slots.remove(&slot)
    }

    /// Take a spell out wherever it is.
    pub fn erase(&mut self, spell: u32) -> bool {
        match self.slot_of(spell) {
            Some(slot) => self.take(slot).is_some(),
            None => false,
        }
    }
}

/// The book and the bar of an avatar or hero.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpellStores {
    /// What the learned skills grant.
    pub book: SpellSlots,
    /// What was memorized, by slot.
    pub bar: SpellSlots,
}

impl SpellStores {
    /// Apply the spell rows of a learned skill (`SF2-SPELLS-MEM-B-LEARN`): a grant appends the
    /// spell to the book, a revoke takes it out of the book and the bar. Returns the spells that
    /// left the bar.
    pub fn apply_skill(&mut self, rows: &[crate::skills::SkillSpell]) -> Vec<u32> {
        let mut left = Vec::new();
        for row in rows {
            if row.grant {
                self.book.append(row.spell);
            } else {
                self.book.erase(row.spell);
                if self.bar.erase(row.spell) {
                    left.push(row.spell);
                }
            }
        }
        left
    }
}

/// How many bar slots a sheet has.
#[must_use]
pub fn bar_slots(who: Who) -> u16 {
    match who {
        Who::Avatar => AVATAR_BAR_SLOTS,
        Who::Hero(_) => HERO_BAR_SLOTS,
    }
}

/// Why a memorize or forget did nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemorizeRefusal {
    /// The sheet has no living figure.
    NoFigure,
    /// The bar has no such slot.
    BadSlot,
    /// The spell is not in the book.
    NotInBook,
}

impl World {
    /// The book and bar of an avatar or hero.
    #[must_use]
    pub fn spell_stores(&self, player: &str, who: Who) -> Option<&SpellStores> {
        self.sheet(player, who).map(|s| &s.spells)
    }

    /// The sheet's living figure.
    fn sheet_figure(&self, player: &str, who: Who) -> Option<EntityId> {
        self.figure_of(player, self.sheet(player, who)?.unit)
    }

    /// Drag `spell` from the book into bar slot `slot` (`SF2-SPELLS-MEM-B-MEMORIZE`): what the
    /// slot held is forgotten, `spell` goes into the figure's memory with factor 1.0, ready after
    /// its recast time, and into the slot (it leaves any other slot). The book and slot tests are
    /// OpenForce's own: the original leaves both to the dialog.
    ///
    /// # Errors
    ///
    /// [`MemorizeRefusal`]; nothing changes.
    pub fn memorize(
        &mut self,
        player: &str,
        who: Who,
        slot: u16,
        spell: u32,
    ) -> Result<(), MemorizeRefusal> {
        let id = self
            .sheet_figure(player, who)
            .ok_or(MemorizeRefusal::NoFigure)?;
        if slot >= bar_slots(who) {
            return Err(MemorizeRefusal::BadSlot);
        }
        let sheet = self
            .sheet_mut(player, who)
            .ok_or(MemorizeRefusal::NoFigure)?;
        if !sheet.spells.book.contains(spell) {
            return Err(MemorizeRefusal::NotInBook);
        }
        sheet.spells.bar.erase(spell);
        let old = sheet.spells.bar.put(slot, spell);
        let now = self.tick;
        let recast = self
            .spell_table()
            .get(spell)
            .map_or(0, |d| d.record.recast_ticks(1.0, 0));
        if let Some(stats) = self.entity_mut(id).and_then(|e| e.stats.as_mut()) {
            if let Some(old) = old {
                stats.spells.forget(old);
            }
            stats
                .spells
                .insert(spell, 1.0, now, now.saturating_add(recast));
        }
        Ok(())
    }

    /// Empty bar slot `slot`: the figure forgets the spell, the book keeps it. Returns the spell.
    ///
    /// # Errors
    ///
    /// [`MemorizeRefusal`]; nothing changes.
    pub fn forget_spell(
        &mut self,
        player: &str,
        who: Who,
        slot: u16,
    ) -> Result<Option<u32>, MemorizeRefusal> {
        let id = self
            .sheet_figure(player, who)
            .ok_or(MemorizeRefusal::NoFigure)?;
        if slot >= bar_slots(who) {
            return Err(MemorizeRefusal::BadSlot);
        }
        let old = self
            .sheet_mut(player, who)
            .and_then(|s| s.spells.bar.take(slot));
        if let (Some(spell), Some(stats)) =
            (old, self.entity_mut(id).and_then(|e| e.stats.as_mut()))
        {
            stats.spells.forget(spell);
        }
        Ok(old)
    }

    /// Is the world memorizing every book spell that finds a free bar slot?
    #[must_use]
    pub fn fills_bar_from_book(&self) -> bool {
        self.fill_bar_from_book
    }

    /// The switch that memorizes the book into the bar without a drag (off by default; a campaign
    /// start turns it on, owner decision 2026-12-03, `SF2-SPELLS-MEM-E-FILL`). Turning it on fills
    /// every present figure's bar.
    pub fn set_fill_bar_from_book(&mut self, on: bool) {
        self.fill_bar_from_book = on;
        let sheets: Vec<(String, Who)> = self
            .rpg
            .iter()
            .flat_map(|(player, rpg)| {
                rpg.avatar
                    .iter()
                    .map(|_| Who::Avatar)
                    .chain(rpg.heroes.keys().map(|at| Who::Hero(*at)))
                    .map(|who| (player.clone(), who))
            })
            .collect();
        for (player, who) in sheets {
            self.fill_bar(&player, who);
        }
    }

    /// With the switch on, memorize the book's spells into the free bar slots, in book order.
    fn fill_bar(&mut self, player: &str, who: Who) {
        if !self.fill_bar_from_book || self.sheet_figure(player, who).is_none() {
            return;
        }
        let Some(stores) = self.spell_stores(player, who) else {
            return;
        };
        let waiting: Vec<u32> = stores
            .book
            .iter()
            .map(|(_, spell)| spell)
            .filter(|spell| !stores.bar.contains(*spell))
            .collect();
        for spell in waiting {
            let Some(slot) = self
                .spell_stores(player, who)
                .and_then(|s| s.bar.first_free(bar_slots(who)))
            else {
                return;
            };
            // The figure and the book were just tested.
            let _ = self.memorize(player, who, slot, spell);
        }
    }

    /// Bring a sheet's figure in line with its stores after a change: a fresh figure memorizes
    /// what the bar holds (the record seed gave it only its own list), `left` spells are
    /// forgotten, and the fill switch runs.
    pub(crate) fn sync_spells(&mut self, player: &str, who: Who, fresh: bool, left: &[u32]) {
        let Some(id) = self.sheet_figure(player, who) else {
            return;
        };
        let bar: Vec<u32> = self
            .spell_stores(player, who)
            .map_or_else(Vec::new, |s| s.bar.iter().map(|(_, spell)| spell).collect());
        if let Some(stats) = self.entity_mut(id).and_then(|e| e.stats.as_mut()) {
            for spell in left {
                stats.spells.forget(*spell);
            }
            if fresh {
                for spell in bar {
                    if !stats.spells.knows(spell) {
                        stats.spells.learn(spell, 1.0);
                    }
                }
            }
        }
        self.fill_bar(player, who);
    }
}

/// When a spell's mana and cooldown are paid (`SF2-RULES-B-PAY`, "When it runs").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayMoment {
    /// A melee special: at the start of the action.
    Start,
    /// A cast with no cast time: at once, in the instant job.
    Instant,
    /// A timed cast: at the step that ends the cast job.
    CastEnd,
}

/// Which moment pays for `record` (`src: 0x0083e980`, `0x0083dd80`, `0x00891560`).
#[must_use]
pub fn pay_moment(record: &SpellRecord, melee_special: bool, level: u16) -> PayMoment {
    if melee_special {
        PayMoment::Start
    } else if record.cast_time_ms(level) == 0.0 {
        PayMoment::Instant
    } else {
        PayMoment::CastEnd
    }
}

/// Why a cast does not go ahead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Refusal {
    /// The spell is still cooling down; it is ready at `ready_tick`.
    OnCooldown {
        /// The tick it becomes ready.
        ready_tick: u64,
    },
    /// The spell is not in the figure's memory (`SF2-RULES-B-PAY` step 1).
    NotInMemory,
    /// The figure has less mana than the cost (step 3).
    NotEnoughMana {
        /// The cost.
        cost: f32,
        /// What the figure has.
        have: f32,
    },
}

/// What a successful payment did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Payment {
    /// Mana taken (0 for a figure that does not pay, or a free cast).
    pub mana: f32,
    /// The tick the spell is ready again.
    pub ready_tick: u64,
}

/// Pay for a cast: the routine `0x0081c2f0(figure, spell, power, consume)` of
/// `SF2-RULES-B-PAY`, in the listed order:
/// 1. with `consume`, the spell must be in the memory unless it is 0x26 or 0x4c;
/// 2. the cooldown is started from `round(eval(7, power) x 0.01)` ticks
///    ([`SpellMemory::start_cooldown`]); a free-cast figure gets none;
/// 3. a player-class figure pays `cost = eval(3, 0, level)` unless it has a free-cast
///    condition; with less mana than the cost the cast stops (as listed, the cooldown of step 2
///    is already stored).
///
/// # Errors
///
/// [`Refusal::NotInMemory`] or [`Refusal::NotEnoughMana`].
pub fn pay(
    stats: &mut FigureStats,
    record: &SpellRecord,
    power: f32,
    consume: bool,
    now: u64,
) -> Result<Payment, Refusal> {
    if consume && !stats.spells.knows(record.id) && !MEMORY_EXEMPT.contains(&record.id) {
        return Err(Refusal::NotInMemory);
    }
    let ready_tick = if stats.free_cast {
        now
    } else {
        let recast = record.recast_ticks(power, stats.level);
        stats
            .spells
            .start_cooldown(record.id, recast, stats.cooldown_modifier, now)
    };
    let mut mana = 0.0;
    if stats.player_class && !stats.free_cast {
        let cost = record.mana_cost(stats.level);
        if stats.mana < cost {
            return Err(Refusal::NotEnoughMana {
                cost,
                have: stats.mana,
            });
        }
        stats.change_mana(-cost);
        mana = cost;
    }
    Ok(Payment { mana, ready_tick })
}

/// Refuse a cast that is still cooling down, else [`pay`] with the figure's own power for the
/// spell. The original's pay path has no readiness test (`SF2-SPELLS-MEM-C-NOREADY`): the refusal
/// is OpenForce's own, for the player's greyed button.
///
/// # Errors
///
/// [`Refusal::OnCooldown`] before the ready tick, else the errors of [`pay`].
pub fn try_cast(
    stats: &mut FigureStats,
    record: &SpellRecord,
    consume: bool,
    now: u64,
) -> Result<Payment, Refusal> {
    if let Some(entry) = stats.spells.entry(record.id) {
        if now < entry.ready_tick {
            return Err(Refusal::OnCooldown {
                ready_tick: entry.ready_tick,
            });
        }
    }
    let power = stats.spells.power(record.id, stats.level);
    pay(stats, record, power, consume, now)
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Param { id, value, kind });
crate::codec::codec_struct!(SpellRecord { id, params });
crate::codec::codec_struct!(MemoryEntry {
    factor,
    last_used,
    ready_tick
});
crate::codec::codec_struct!(SpellMemory { entries });
crate::codec::codec_struct!(SpellSlots { slots });
crate::codec::codec_struct!(SpellStores { book, bar });

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::stats::FigureClass;

    /// Mighty Blow (spell 68) as the gamedata chunk 9002 lists it.
    fn mighty_blow() -> SpellRecord {
        SpellRecord::new(
            68,
            &[
                (3, 160, 4),
                (4, 0, 3),
                (5, 0, 3),
                (6, 0, 3),
                (7, 10000, 3),
                (9, 50, 1),
                (23, 100, 1),
                (31, 200, 3),
            ],
        )
    }

    #[test]
    fn the_evaluator_reads_the_six_kinds() {
        let r = SpellRecord::new(
            1,
            &[
                (1, 7, 1),
                (2, 4, 2),
                (3, 9, 3),
                (4, 5, 4),
                (5, 50, 5),
                (6, 1500, 5),
                (0x2c, 3, 6),
                (9, 10, 1),
            ],
        );
        assert_eq!(r.eval(1, 3.0, 9), 21.0);
        assert_eq!(r.eval(2, 9.0, 9), 12.0);
        assert_eq!(r.eval(3, 99.0, 9), 9.0);
        assert_eq!(r.eval(4, 99.0, 6), 30.0);
        assert_eq!(r.eval(5, 3.0, 1), 5.0); // 50 x 3 x 3 x 0.01 + 0.5 = 5.0
        assert_eq!(r.eval(6, 0.0, 1), 500.0);
        assert_eq!(r.eval(0x2c, 2.0, 1), 60.0);
        assert_eq!(r.eval(77, 2.0, 1), 0.0, "a missing id is 0");
    }

    #[test]
    fn mighty_blow_cost_cooldown_and_percentage() {
        let r = mighty_blow();
        assert_eq!(r.mana_cost(5), 800.0);
        assert_eq!(r.recast_ticks(5.0, 5), 100);
        assert_eq!(r.eval(PARAM_PERCENT, 0.0, 5) * 0.01, 2.0);
        assert_eq!(pay_moment(&r, true, 5), PayMoment::Start);
        assert_eq!(pay_moment(&r, false, 5), PayMoment::Instant);
        let timed = SpellRecord::new(2, &[(6, 1500, 3)]);
        assert_eq!(pay_moment(&timed, false, 1), PayMoment::CastEnd);
    }

    #[test]
    fn power_is_level_times_the_memory_factor_or_one() {
        let mut m = SpellMemory::default();
        assert_eq!(m.power(68, 6), 6.0);
        m.learn(68, 1.5);
        assert_eq!(m.power(68, 6), 9.0);
    }

    #[test]
    fn the_record_list_seeds_and_revokes() {
        let row = |id, factor: f32, grant| Listing {
            id,
            unknown_0x04: factor.to_bits(),
            unknown_0x08: grant,
        };
        let mut m = SpellMemory::default();
        m.seed(&[
            row(13, 1.1, 1),
            row(2, 1.0, 8),
            row(13, 1.1, 1),
            row(2, 1.0, 0),
        ]);
        assert!(!m.knows(2), "a zero third word erases");
        let entry = m.entry(13).unwrap();
        assert_eq!(
            (entry.factor, entry.last_used, entry.ready_tick),
            (1.1, 0, 0)
        );
        assert_eq!(m.power(13, 10), 10.0 * 1.1);
        assert!(m.forget(13) && !m.forget(13));
    }

    #[test]
    fn a_cast_puts_the_whole_memory_on_the_global_cooldown() {
        let mut m = SpellMemory::default();
        m.learn(13, 1.0);
        m.learn(2, 1.0);
        m.insert(60, 1.0, 0, 500);
        assert_eq!(m.start_cooldown(13, 50, 0.0, 100), 150);
        assert_eq!(m.entry(2).unwrap().ready_tick, 120, "2 s");
        assert_eq!(m.entry(60).unwrap().ready_tick, 500, "never lowered");
        assert_eq!(m.entry(13).unwrap().last_used, 100);
        // A recast shorter than the floor is raised to it.
        assert_eq!(m.start_cooldown(2, 1, 0.0, 200), 220);
        // A spell with no entry stores nothing and still sets the floor.
        assert_eq!(m.start_cooldown(99, 70, 0.0, 600), 670);
        assert!(!m.knows(99));
        assert_eq!(m.entry(13).unwrap().ready_tick, 620);
    }

    #[test]
    fn a_modifier_scales_the_recast_and_never_reaches_now() {
        let mut m = SpellMemory::default();
        m.learn(13, 1.0);
        assert_eq!(m.start_cooldown(13, 100, 0.5, 0), 50);
        assert_eq!(m.start_cooldown(13, 101, 0.5, 0), 51, "half rounds up");
        // Without the floor's entry: a modifier past 1.0 leaves one tick.
        let mut empty = SpellMemory::default();
        assert_eq!(empty.start_cooldown(13, 100, 2.0, 7), 8);
        assert_eq!(empty.start_cooldown(13, 0, 0.0, 7), 8);
    }

    #[test]
    fn a_skill_grants_to_the_book_and_revokes_from_book_and_bar() {
        use crate::skills::SkillSpell;
        let rows = |list: &[(u32, bool)]| {
            list.iter()
                .map(|&(spell, grant)| SkillSpell { spell, grant })
                .collect::<Vec<_>>()
        };
        let mut s = SpellStores::default();
        assert!(s.apply_skill(&rows(&[(46, true), (89, true)])).is_empty());
        assert!(!s.bar.contains(46), "a grant fills the book only");
        s.bar.put(1, 46);
        let left = s.apply_skill(&rows(&[(46, false), (89, false), (255, true), (255, true)]));
        assert_eq!(left, [46]);
        assert_eq!(s.book.iter().collect::<Vec<_>>(), [(0, 255)]);
        assert!(s.bar.iter().next().is_none());
    }

    #[test]
    fn a_cast_pays_mana_and_refuses_before_the_ready_tick() {
        let rec = mighty_blow();
        let mut s = FigureStats::from_values(100, 5000, 0, 5, FigureClass::Hero);
        s.spells.learn(68, 1.0);
        let paid = try_cast(&mut s, &rec, true, 10).unwrap();
        assert_eq!(paid.mana, 800.0);
        assert_eq!(paid.ready_tick, 110);
        assert_eq!(s.mana, 4200.0);
        assert_eq!(
            try_cast(&mut s, &rec, true, 109),
            Err(Refusal::OnCooldown { ready_tick: 110 })
        );
        assert_eq!(s.mana, 4200.0, "a refusal costs nothing");
        assert!(try_cast(&mut s, &rec, true, 110).is_ok());
        assert_eq!(s.mana, 3400.0);
    }

    #[test]
    fn memory_exemption_free_cast_and_low_mana() {
        let rec = mighty_blow();
        let mut s = FigureStats::from_values(100, 100, 0, 5, FigureClass::Hero);
        assert_eq!(pay(&mut s, &rec, 5.0, true, 0), Err(Refusal::NotInMemory));
        assert!(!s.spells.knows(68), "nothing happens");
        assert!(matches!(
            pay(&mut s, &rec, 5.0, false, 0),
            Err(Refusal::NotEnoughMana { cost, .. }) if cost == 800.0
        ));
        let exempt = SpellRecord::new(0x26, &[(3, 1, 4), (7, 100, 3)]);
        assert!(pay(&mut s, &exempt, 1.0, true, 0).is_ok());
        s.free_cast = true;
        let before = s.mana;
        assert_eq!(pay(&mut s, &rec, 5.0, false, 0).unwrap().mana, 0.0);
        assert_eq!(s.mana, before);
        let mut npc = FigureStats::from_values(100, 100, 0, 5, FigureClass::ClassTwo);
        assert_eq!(pay(&mut npc, &rec, 5.0, false, 0).unwrap().mana, 0.0);
    }
}

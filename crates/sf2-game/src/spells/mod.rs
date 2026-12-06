// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell interpreter: which class a spell is, what each solved family does when the cast
//! chain starts its effect, and the world's side of timed effects (flights, damage over time,
//! buffs). The cast chain itself (walk, cast job, payment) is `cast.rs`.
//!
//! A spell is a command id; the routine that starts its effect switches on the id and builds one
//! `CGdSpell*` object (`SF2-SPELLS-DISPATCH`, `classes.rs`). A spell whose case builds no object is
//! refused with a counted reason, never guessed (a melee special has no object either but goes its
//! own way, see [`simple`]). The solved families, one module each:
//! [`heal`], [`damage`] and [`simple`] (single target), [`fireball`] (projectile with splash),
//! [`dot`] (damage over time), [`buff`] (a strength for a duration), [`melee_fx`] (the six effect
//! classes a melee command starts) and the melee special of [`simple`].

use std::collections::BTreeMap;

use sf2_data::layers::LayerStack;
use sf2_data::{Record, Value};

use crate::combat::{compute_prepared, AttackEntry, DamageRange, StrikeOptions};
use crate::spellmem::SpellRecord;
use crate::world::{EntityId, World};

pub mod buff;
pub mod classes;
pub mod damage;
pub mod dot;
pub mod fireball;
pub mod heal;
pub mod melee_fx;
pub mod simple;

/// The id of the spell table chunk (`CResSpell`, `SF2-DB`).
pub const SPELL_CHUNK: u16 = 9002;

/// What a cast aims at: the command block's target kinds 8 (none), 1 (a figure) and a ground
/// point (`SF2-RULES-E-TARGET`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CastTarget {
    /// No target: a spell of the caster's own (the effect takes the caster).
    None,
    /// A figure.
    Figure(EntityId),
    /// A ground point `[x, z]` in world units.
    Ground([f32; 2]),
}

impl CastTarget {
    pub(crate) fn words(self) -> [u64; 3] {
        match self {
            Self::None => [0, 0, 0],
            Self::Figure(id) => [1, u64::from(id.0), 0],
            Self::Ground(p) => [2, u64::from(p[0].to_bits()), u64::from(p[1].to_bits())],
        }
    }
}

/// The solved spell families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    /// A heal of one figure (`CGdSpellHeal`, `CGdSpellSelfHeal`).
    Heal,
    /// One blow of damage on one figure (`CGdSpellDeath`, `CGdSpellSimpleDamage`).
    SingleDamage,
    /// A projectile that splashes on impact (`CGdSpellFireBall`).
    FireBall,
    /// Damage once per interval (`CGdSpellFireBallDOT`).
    OverTime,
    /// A strength for a duration (the buff classes of [`buff::CLASSES`]).
    Buff,
    /// The boosted melee blow of a command that builds no spell object (`SF2-RULES-E-SPECIAL`).
    MeleeSpecial,
    /// A ranged command of the same switch (Salvo, 136 / 298, `SF2-RULES-E-MELEE`): the ranged
    /// draw job at once instead of the ordinary cast.
    RangedSpecial,
    /// The party's Resurrect on a fallen comrade (`SF2-HEROES-C-RESURRECT`).
    Resurrect,
    /// The avatar's Recall of a hero (`SF2-HEROES-C-RECALL`).
    Recall,
    /// One of the six effect classes a melee command starts (`SF2-RULES-E-MELEE`,
    /// [`melee_fx`]): a chain freeze, Frailty's damage raise, Bleed's over-time or
    /// Thunderstrike's follow-up spell.
    MeleeEffect,
}

/// The case byte of a spell id (`SF2-SPELLS-DISPATCH`): the byte table entry that picks the class,
/// `None` for an id the table does not cover.
#[must_use]
pub fn case_of(spell: u32) -> Option<u8> {
    classes::case_of(spell)
}

/// The class name the executable's dispatch builds for a spell id (`None`: the case builds no
/// object, the spell cannot be cast; [`classes::MELEE_SPECIAL_CASE`] and an id outside the table).
#[must_use]
pub fn class_of(spell: u32) -> Option<&'static str> {
    let case = classes::case_of(spell)?;
    classes::CASE_CLASSES
        .get(usize::from(case))
        .copied()
        .flatten()
}

/// Why a spell id whose dispatch builds no object is refused: case [`classes::MELEE_SPECIAL_CASE`]
/// is the melee-special bonus of the next blow (`SF2-RULES-B-POWER`), not a castable class, and an
/// id outside the table has no class at all.
#[must_use]
pub fn missing_class_refusal(spell: u32) -> SpellRefusal {
    if classes::case_of(spell) == Some(classes::MELEE_SPECIAL_CASE) {
        SpellRefusal::MeleeSpecialOrPassive
    } else {
        SpellRefusal::UnknownClass
    }
}

/// The family a class belongs to, when it is one of the solved ones.
#[must_use]
pub fn family_of(class: &str) -> Option<Family> {
    match class {
        "CGdSpellHeal" | "CGdSpellSelfHeal" => Some(Family::Heal),
        "CGdSpellDeath" | simple::CLASS => Some(Family::SingleDamage),
        "CGdSpellFireBall" => Some(Family::FireBall),
        crate::resurrect::RESURRECT_CLASS => Some(Family::Resurrect),
        crate::recall::RECALL_CLASS => Some(Family::Recall),
        "CGdSpellFireBallDOT" => Some(Family::OverTime),
        c if buff::CLASSES.contains(&c) => Some(Family::Buff),
        c if melee_fx::of_class(c).is_some() => Some(Family::MeleeEffect),
        _ => None,
    }
}

/// One spell record with the head bytes the rules read.
#[derive(Debug, Clone, PartialEq)]
pub struct SpellDef {
    /// The id and the `(id, value, kind)` triples.
    pub record: SpellRecord,
    /// The record's category byte: 1 hostile, 2 positive (`SF2-RULES-C-HATE`, `[data]`: every heal
    /// record carries 2, every damage record 1).
    pub category: u8,
    /// The record's damage-type mask byte (`SF2-RULES-E-SIMPLE`).
    pub damage_mask: u8,
    /// The record's head word that sends the command through the command start (`+0x50`,
    /// `SF2-RULES-E-SPECIAL`); 0 for a plain cast.
    pub command_start: u32,
}

impl SpellDef {
    /// Read a decoded chunk-9002 record.
    #[must_use]
    pub fn of(record: &Record) -> Option<Self> {
        let spell = SpellRecord::of(record)?;
        let Value::U8(category) = record.fields.get(1)? else {
            return None;
        };
        let Value::U8(damage_mask) = record.fields.get(4)? else {
            return None;
        };
        let Value::U32(command_start) = record.fields.get(7)? else {
            return None;
        };
        Some(Self {
            record: spell,
            category: *category,
            damage_mask: *damage_mask,
            command_start: *command_start,
        })
    }
}

/// The spells of the loaded layer stack, by id.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpellTable {
    defs: BTreeMap<u32, SpellDef>,
}

impl SpellTable {
    /// Every record of chunk 9002 in the stack (the layers' replacements and additions applied).
    #[must_use]
    pub fn from_stack(stack: &LayerStack) -> Self {
        let mut table = Self::default();
        for resolved in stack.iter_chunk(SPELL_CHUNK) {
            if let Some(def) = SpellDef::of(resolved.record) {
                table.insert(def);
            }
        }
        table
    }

    /// Add or replace one spell (tests, scripted spells).
    pub fn insert(&mut self, def: SpellDef) {
        self.defs.insert(def.record.id, def);
    }

    /// One spell.
    #[must_use]
    pub fn get(&self, spell: u32) -> Option<&SpellDef> {
        self.defs.get(&spell)
    }

    /// How many spells.
    #[must_use]
    pub fn len(&self) -> usize {
        self.defs.len()
    }

    /// Is the table empty?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    /// The spells, ascending by id.
    pub fn iter(&self) -> impl Iterator<Item = &SpellDef> {
        self.defs.values()
    }
}

/// Why a cast does not go ahead. Every refusal is counted ([`World::spell_refusal_count`]) and
/// reported as an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SpellRefusal {
    /// The caster is not a living figure with stats.
    CasterGone,
    /// The loaded table has no record with this id.
    UnknownSpell,
    /// The executable's dispatch has no class for this id: refused, never guessed.
    UnknownClass,
    /// The class is known but no interpreter is built for it yet.
    ClassNotBuilt,
    /// The spell is not in the caster's spell memory (`SF2-RULES-B-PAY` step 1).
    NotInMemory,
    /// The spell is still cooling down.
    OnCooldown,
    /// The caster has less mana than the cost.
    NotEnoughMana,
    /// The spell needs a target and none was given.
    NoTarget,
    /// The target is on the wrong side for the spell, or of the wrong kind.
    WrongTarget,
    /// The target has gone (dead, vanished) before the effect started.
    TargetGone,
    /// The dispatch's case `0x6C` builds no object for this id: it is a melee special applied to
    /// the next blow (`SF2-RULES-B-POWER`), not a castable spell class.
    MeleeSpecialOrPassive,
    /// A melee special ordered by a figure with no melee attack.
    NoMeleeAttack,
    /// The Recall of a hero held in a fight, or by an avatar that is fighting.
    InCombat,
    /// The Recall of a hero that is already near the avatar.
    TooNear,
}

/// What the spell system reports.
#[derive(Debug, Clone, PartialEq)]
pub enum SpellEvent {
    /// A cast was refused.
    Refused {
        /// The tick.
        tick: u64,
        /// The caster.
        caster: EntityId,
        /// The spell.
        spell: u32,
        /// Why.
        reason: SpellRefusal,
    },
    /// The cast chain started: the command was accepted.
    CastStarted {
        /// The tick.
        tick: u64,
        /// The caster.
        caster: EntityId,
        /// The spell.
        spell: u32,
    },
    /// Mana and cooldown were paid and the effect started (`SF2-RULES-B-PAY`).
    Paid {
        /// The tick.
        tick: u64,
        /// The caster.
        caster: EntityId,
        /// The spell.
        spell: u32,
        /// The mana taken.
        mana: f32,
        /// The tick the spell is ready again.
        ready_tick: u64,
    },
    /// A heal landed.
    Healed {
        /// The tick.
        tick: u64,
        /// The caster.
        caster: EntityId,
        /// The spell.
        spell: u32,
        /// The healed figure.
        target: EntityId,
        /// The health actually added.
        amount: f32,
    },
    /// Damage landed (single blow, splash share or over-time tick).
    Damaged {
        /// The tick.
        tick: u64,
        /// The caster.
        caster: EntityId,
        /// The spell.
        spell: u32,
        /// The victim.
        target: EntityId,
        /// The health taken (positive).
        amount: f32,
        /// Did the victim die?
        killed: bool,
    },
    /// A damage spell did nothing to its target: it was immune, or it resisted the spell.
    Resisted {
        /// The tick.
        tick: u64,
        /// The caster.
        caster: EntityId,
        /// The spell.
        spell: u32,
        /// The target.
        target: EntityId,
        /// An immunity (or an untouchable target), not the resist roll.
        immune: bool,
    },
    /// A projectile spell left the caster.
    Launched {
        /// The tick.
        tick: u64,
        /// The flight's number.
        flight: u32,
        /// The caster.
        caster: EntityId,
        /// The spell.
        spell: u32,
    },
    /// A projectile spell landed and split its budget.
    Impact {
        /// The tick.
        tick: u64,
        /// The flight's number.
        flight: u32,
        /// The caster.
        caster: EntityId,
        /// The spell.
        spell: u32,
        /// How many figures stood in the area and could be hit.
        found: usize,
        /// The share each of the chosen ones took.
        share: f32,
    },
    /// A buff was put on a figure.
    BuffApplied {
        /// The tick.
        tick: u64,
        /// The spell.
        spell: u32,
        /// The figure.
        target: EntityId,
        /// The tick it ends.
        ends: u64,
    },
    /// A buff ran out.
    BuffEnded {
        /// The tick.
        tick: u64,
        /// The spell.
        spell: u32,
        /// The figure.
        target: EntityId,
    },
    /// A melee command's follow-up reached a figure its blow hit (`src: 0x0088E510`): the command's
    /// effect class is applied to that figure here (`SF2-RULES-E-MELEE`, `spells::melee_fx`).
    FollowUp {
        /// The tick.
        tick: u64,
        /// The caster.
        caster: EntityId,
        /// The follow-up record (the command id, or Salvo's 139 / 299).
        spell: u32,
        /// The figure the blow hit.
        target: EntityId,
    },
}

/// The world's spell state: the table, the projectiles in flight, the running over-time effects
/// and buffs, the events and the refusal counters.
#[derive(Debug, Clone, Default)]
pub struct SpellState {
    pub(crate) table: SpellTable,
    pub(crate) flights: Vec<fireball::Flight>,
    pub(crate) next_flight: u32,
    pub(crate) dots: Vec<dot::Dot>,
    pub(crate) buffs: Vec<buff::Buff>,
    /// The lasting effects of the six melee command classes (`SF2-RULES-E-MELEE`).
    pub(crate) effects: Vec<melee_fx::Effect>,
    /// The melee specials waiting for their blow, by caster.
    pub(crate) specials: BTreeMap<u32, simple::Special>,
    pub(crate) events: Vec<SpellEvent>,
    pub(crate) refused: BTreeMap<SpellRefusal, u64>,
}

impl SpellState {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The state as words for the world's hash.
    pub(crate) fn words(&self) -> Vec<u64> {
        let mut out = vec![self.flights.len() as u64, self.dots.len() as u64];
        for f in &self.flights {
            out.extend([u64::from(f.id), f.launched, u64::from(f.spell)]);
            out.extend(
                f.position
                    .iter()
                    .chain(f.aim.iter())
                    .map(|v| u64::from(v.to_bits())),
            );
        }
        for d in &self.dots {
            out.extend([
                u64::from(d.spell),
                u64::from(d.target.0),
                u64::from(d.applied),
                d.next_tick,
            ]);
        }
        for b in &self.buffs {
            out.extend([
                u64::from(b.spell),
                u64::from(b.target.0),
                b.end,
                u64::from(b.strength.to_bits()),
            ]);
        }
        for e in &self.effects {
            out.extend([
                u64::from(e.spell),
                u64::from(e.caster.0),
                u64::from(e.target.0),
                e.end,
            ]);
            match e.kind {
                melee_fx::Kind::Freeze { status } => out.extend([0, u64::from(status)]),
                melee_fx::Kind::Frail { percent, budget } => {
                    out.extend([1, u64::from(percent.to_bits()), u64::from(budget.to_bits())])
                }
                melee_fx::Kind::Bleed {
                    amount,
                    interval,
                    total,
                    applied,
                    next_tick,
                } => out.extend([
                    2,
                    u64::from(amount.to_bits()),
                    interval,
                    u64::from(total),
                    u64::from(applied),
                    next_tick,
                ]),
            }
        }
        for (caster, special) in &self.specials {
            out.extend([u64::from(*caster), u64::from(special.spell)]);
            for range in &special.entry.damage {
                out.extend([
                    u64::from(range.min.to_bits()),
                    u64::from(range.max.to_bits()),
                ]);
            }
        }
        for (reason, count) in &self.refused {
            out.extend([*reason as u64, *count]);
        }
        out
    }
}

impl World {
    /// Replace the spell table (the records of chunk 9002).
    pub fn set_spell_table(&mut self, table: SpellTable) {
        self.spells.table = table;
    }

    /// Read the spell table from a layer stack.
    pub fn load_spells(&mut self, stack: &LayerStack) {
        self.spells.table = SpellTable::from_stack(stack);
    }

    /// The loaded spells.
    #[must_use]
    pub fn spell_table(&self) -> &SpellTable {
        &self.spells.table
    }

    /// Put a spell in a figure's spell memory with a power factor (`SF2-RULES-B-POWER`).
    /// `false` when the figure has no stats.
    pub fn learn_spell(&mut self, caster: EntityId, spell: u32, factor: f32) -> bool {
        match self.entity_mut(caster).and_then(|e| e.stats.as_mut()) {
            Some(stats) => {
                stats.spells.learn(spell, factor);
                true
            }
            None => false,
        }
    }

    /// Everything the spell system reported since the last call, oldest first.
    pub fn take_spell_events(&mut self) -> Vec<SpellEvent> {
        std::mem::take(&mut self.spells.events)
    }

    /// How often a cast was refused for `reason`.
    #[must_use]
    pub fn spell_refusal_count(&self, reason: SpellRefusal) -> u64 {
        self.spells.refused.get(&reason).copied().unwrap_or(0)
    }

    /// Every refusal counter.
    #[must_use]
    pub fn spell_refusals(&self) -> &BTreeMap<SpellRefusal, u64> {
        &self.spells.refused
    }

    /// The buffs on a figure, oldest first.
    #[must_use]
    pub fn buffs_of(&self, id: EntityId) -> Vec<&buff::Buff> {
        self.spells
            .buffs
            .iter()
            .filter(|b| b.target == id)
            .collect()
    }

    /// The damage-over-time effects running on a figure.
    #[must_use]
    pub fn dots_on(&self, id: EntityId) -> Vec<&dot::Dot> {
        self.spells.dots.iter().filter(|d| d.target == id).collect()
    }

    /// The projectile spells in flight.
    #[must_use]
    pub fn spell_flights(&self) -> &[fireball::Flight] {
        &self.spells.flights
    }

    pub(crate) fn refuse_cast(&mut self, caster: EntityId, spell: u32, reason: SpellRefusal) {
        *self.spells.refused.entry(reason).or_insert(0) += 1;
        let tick = self.tick;
        self.spells.events.push(SpellEvent::Refused {
            tick,
            caster,
            spell,
            reason,
        });
    }

    /// Start the effect of `spell` for `caster` (`SF2-RULES-E-DISPATCH`): what the routine behind
    /// the payment does once mana and cooldown are paid. Returns `false` when the class has no
    /// interpreter (the cast then did nothing; the refusal is counted).
    pub(crate) fn start_effect(
        &mut self,
        caster: EntityId,
        spell: u32,
        power: f32,
        target: CastTarget,
    ) -> bool {
        let Some(def) = self.spells.table.get(spell).cloned() else {
            self.refuse_cast(caster, spell, SpellRefusal::UnknownSpell);
            return false;
        };
        let Some(class) = class_of(spell) else {
            self.refuse_cast(caster, spell, missing_class_refusal(spell));
            return false;
        };
        match family_of(class) {
            Some(Family::Heal) => heal::start(self, caster, class, &def.record, power, target),
            Some(Family::SingleDamage) if class == simple::CLASS => {
                simple::start(self, caster, &def, power, target)
            }
            Some(Family::SingleDamage) => damage::start(self, caster, &def.record, power, target),
            Some(Family::FireBall) => fireball::start(self, caster, &def.record, power, target),
            Some(Family::OverTime) => dot::start(self, caster, &def.record, power, target),
            Some(Family::Buff) => buff::start(self, caster, &def.record, power, target),
            Some(Family::Resurrect) => crate::resurrect::start(self, target),
            Some(Family::Recall) => crate::recall::start(self, caster, target),
            Some(Family::MeleeEffect) => {
                melee_fx::start(self, caster, &def.record, power, target);
            }
            // The melee special is not an effect of the dispatch: `cast.rs` starts it.
            Some(Family::MeleeSpecial | Family::RangedSpecial) | None => {
                self.refuse_cast(caster, spell, SpellRefusal::ClassNotBuilt);
                return false;
            }
        }
        true
    }

    /// One blow of `amount` of damage type `kind` from `caster` onto `victim`, through the damage
    /// pipeline (`SF2-RULES-A-ROLL`..`A-APPLY`): armour reduces only type 1, then the hooks and the
    /// difficulty factors. A spell has no hit roll, and its amount is built by the spell itself, so
    /// there is no damage draw either (`SF2-RULES-E-SIMPLE`, `SF2-RULES-A-RNG`). Returns the health
    /// taken (positive) and whether the victim died; `None` for a victim that is gone.
    pub(crate) fn spell_damage(
        &mut self,
        caster: EntityId,
        victim: EntityId,
        kind: u8,
        amount: f32,
    ) -> Option<(f32, bool)> {
        self.spell_damage_prepared(caster, victim, kind, amount, false)
    }

    /// [`Self::spell_damage`] for an entry whose armour step may already have been done
    /// (`armoured`: the plain damage spell takes the armour off when it builds the entry,
    /// `SF2-RULES-E-SIMPLE`).
    pub(crate) fn spell_damage_prepared(
        &mut self,
        caster: EntityId,
        victim: EntityId,
        kind: u8,
        amount: f32,
        armoured: bool,
    ) -> Option<(f32, bool)> {
        let mut victim_stats = self.entity(victim).filter(|e| e.alive)?.stats.clone()?;
        let caster_stats = self
            .entity(caster)
            .and_then(|e| e.stats.clone())
            .unwrap_or_else(|| victim_stats.clone());
        if armoured {
            victim_stats.armour = 0.0;
        }
        let entry = AttackEntry {
            duration_ms: 0,
            kind: 9,
            damage: vec![DamageRange {
                kind,
                min: amount,
                max: amount,
            }],
        };
        let options = StrikeOptions {
            ignore_hit_chance: true,
            difficulty: self.jobs.difficulty,
        };
        let names = self.jobs.names.clone();
        let strike = compute_prepared(
            self.rng_mut(),
            &caster_stats,
            &victim_stats,
            &entry,
            &names,
            options,
        );
        let mut total = strike.total;
        total += self.frailty_raise(victim, total);
        let change = self.change_health(victim, -total)?;
        let killed = self.entity(victim).is_some_and(|e| !e.alive);
        Some((-change, killed))
    }

    /// One tick of the timed spell effects: flights, over-time ticks, buff expiry.
    pub(crate) fn step_spells(&mut self) {
        fireball::step(self);
        dot::step(self);
        buff::step(self);
        melee_fx::step(self);
        simple::step(self);
    }

    /// Why a damage spell did or did not hurt its target (`SF2-RULES-E-RESIST`).
    pub(crate) fn spell_resist(&mut self, caster: EntityId, victim: EntityId, kind: u8) -> Resist {
        let Some(victim_stats) = self
            .entity(victim)
            .filter(|e| e.alive)
            .and_then(|e| e.stats.clone())
        else {
            return Resist::Landed;
        };
        if simple::has_any(&victim_stats, simple::immunity_statuses(kind)) {
            return Resist::Immune;
        }
        let level = self
            .entity(caster)
            .and_then(|e| e.stats.as_ref())
            .map_or(victim_stats.level, |s| s.level);
        let chance = simple::resist_chance(level, victim_stats.level);
        if self.rng_mut().draw(100) < u16::from(chance) {
            Resist::Resisted
        } else {
            Resist::Landed
        }
    }

    /// One application of a damage spell that goes through the shared receive wrapper
    /// (`src: 0x0089B1A0`, `0x008CED70`): the immunity and resist check, then the entry. Every
    /// damage class passes the resist kind **3** (a spell), so the check applies to all of them
    /// (`SF2-RULES-E-RESIST`). `None` when nothing landed.
    pub(crate) fn spell_damage_checked(
        &mut self,
        caster: EntityId,
        spell: u32,
        victim: EntityId,
        kind: u8,
        amount: f32,
    ) -> Option<(f32, bool)> {
        match self.spell_resist(caster, victim, kind) {
            Resist::Immune => {
                simple::resisted(self, caster, spell, victim, true);
                None
            }
            Resist::Resisted => {
                simple::resisted(self, caster, spell, victim, false);
                None
            }
            Resist::Landed => self.spell_damage(caster, victim, kind, amount),
        }
    }
}

/// What the shared damage check said (`SF2-RULES-E-RESIST`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resist {
    /// Nothing stops the entry.
    Landed,
    /// An immunity status of the damage type.
    Immune,
    /// The level-ratio resist roll.
    Resisted,
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_enum!(CastTarget { 0 => None {}, 1 => Figure { 0: id }, 2 => Ground { 0: at } });
crate::codec::codec_struct!(SpellDef {
    record,
    category,
    damage_mask,
    command_start
});
crate::codec::codec_struct!(SpellTable { defs });
crate::codec::codec_enum!(SpellRefusal {
    0 => CasterGone {}, 1 => UnknownSpell {}, 2 => UnknownClass {}, 3 => ClassNotBuilt {},
    4 => NotInMemory {}, 5 => OnCooldown {}, 6 => NotEnoughMana {}, 7 => NoTarget {},
    8 => WrongTarget {}, 9 => TargetGone {}, 10 => MeleeSpecialOrPassive {},
    11 => NoMeleeAttack {}, 12 => InCombat {}, 13 => TooNear {},
});
crate::codec::codec_enum!(SpellEvent {
    0 => Refused { tick: tick, caster: caster, spell: spell, reason: reason },
    1 => CastStarted { tick: tick, caster: caster, spell: spell },
    2 => Paid { tick: tick, caster: caster, spell: spell, mana: mana, ready_tick: ready_tick },
    3 => Healed { tick: tick, caster: caster, spell: spell, target: target, amount: amount },
    4 => Damaged {
        tick: tick, caster: caster, spell: spell, target: target, amount: amount, killed: killed
    },
    5 => Launched { tick: tick, flight: flight, caster: caster, spell: spell },
    6 => Impact {
        tick: tick, flight: flight, caster: caster, spell: spell, found: found, share: share
    },
    7 => BuffApplied { tick: tick, spell: spell, target: target, ends: ends },
    8 => BuffEnded { tick: tick, spell: spell, target: target },
    9 => Resisted { tick: tick, caster: caster, spell: spell, target: target, immune: immune },
    10 => FollowUp { tick: tick, caster: caster, spell: spell, target: target },
});
crate::codec::codec_struct!(SpellState {
    table,
    flights,
    next_flight,
    dots,
    buffs,
    effects,
    specials,
    events,
    refused,
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_matches_the_samples_of_the_spec() {
        // `SF2-SPELLS-DISPATCH`, `[exe-data]`: heal 2, fire ball 25, its over-time record 36,
        // death 60, rage 99, Flash 13 (case 0x01); Mighty Blow 68 has the case that builds nothing.
        assert_eq!(class_of(2), Some("CGdSpellHeal"));
        assert_eq!(class_of(25), Some("CGdSpellFireBall"));
        assert_eq!(class_of(36), Some("CGdSpellFireBallDOT"));
        assert_eq!(class_of(60), Some("CGdSpellDeath"));
        assert_eq!(class_of(99), Some("CGdSpellRage"));
        assert_eq!(class_of(13), Some("CGdSpellSimpleDamage"));
        assert_eq!(class_of(68), None);
        assert_eq!(case_of(68), Some(classes::MELEE_SPECIAL_CASE));
        assert_eq!(class_of(9999), None);
        assert_eq!(case_of(9999), None);
        assert_eq!(classes::CASE_BYTES.len(), classes::ID_COUNT);
        assert_eq!(classes::CASE_CLASSES.len(), classes::CASE_COUNT);
        assert!(classes::CASE_BYTES
            .iter()
            .all(|case| usize::from(*case) < classes::CASE_COUNT));
        assert_eq!(
            (case_of(13), case_of(38), case_of(65), case_of(234)),
            (Some(0x01), Some(0x0B), Some(0x20), Some(0x4D)),
            "the helper cases of SF2-SPELLS-DISPATCH"
        );
    }

    #[test]
    fn families_follow_the_class() {
        assert_eq!(family_of("CGdSpellHeal"), Some(Family::Heal));
        assert_eq!(family_of("CGdSpellFireBallDOT"), Some(Family::OverTime));
        assert_eq!(family_of("CGdSpellRage"), Some(Family::Buff));
        assert_eq!(family_of("CGdSpellLifeTap"), None);
    }
}

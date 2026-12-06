// SPDX-License-Identifier: GPL-3.0-or-later
//! The damage pipeline and the health aspect (`SF2-RULES-A-HIT`, `-A-ATTACK`, `-A-ROLL`,
//! `-A-ARMOUR`, `-A-HOOKS`, `-A-APPLY`, `-A-STAGGER`, `-A-DIFF`, `SF2-RULES-B-POWER`).
//!
//! The pipeline is pure ([`compute`] reads two [`FigureStats`] and draws from the world's
//! stream); [`World::strike`] runs it on two entities and applies the total. The job machine that
//! decides when a blow lands, and the choice of target, are not here.

use std::collections::BTreeMap;

use sf2_data::{Record, Value};

use crate::rng::Rng;
use crate::spellmem::{SpellRecord, PARAM_BOUND_A, PARAM_BOUND_B, PARAM_PERCENT};
use crate::stats::{FigureStats, STATUSES_HALVED_HIT};
use crate::world::{EntityId, World};

/// Damage type 1: physical, the only type armour reduces (`SF2-RULES-A-ROLL`).
pub const PHYSICAL: u8 = 1;
/// The hit chance with neither of the two statuses (`SF2-RULES-A-HIT`).
pub const HIT_CHANCE: u16 = 100;
/// The hit chance while the attacker carries status 0xd7 or 0x124.
pub const HIT_CHANCE_HALVED: u16 = 50;

/// One `(type, min, max)` entry of an attack's damage list (9 bytes in the database).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DamageRange {
    /// The damage type byte (1 = physical).
    pub kind: u8,
    /// The lower bound.
    pub min: f32,
    /// The upper bound.
    pub max: f32,
}

/// One `CGtAttack` entry (`SF2-RULES-A-ATTACK`).
#[derive(Debug, Clone, PartialEq)]
pub struct AttackEntry {
    /// Duration in ms as stored.
    pub duration_ms: u32,
    /// The attack kind byte: 1, 2, 5, 6, 7 melee-like; 3, 4, 10 ranged-like; 9 special.
    pub kind: u8,
    /// The damage list.
    pub damage: Vec<DamageRange>,
}

impl AttackEntry {
    /// Is the kind one of the melee-like ones (1, 2, 5, 6, 7)?
    #[must_use]
    pub fn is_melee(&self) -> bool {
        matches!(self.kind, 1 | 2 | 5 | 6 | 7)
    }

    /// The duration in ticks: rounded to 100 ms on load, `(x + 50) / 100 * 100`
    /// (`SF2-RULES-A-TICK`), then one tick per 100 ms.
    #[must_use]
    pub fn ticks(&self) -> u32 {
        (self.duration_ms + 50) / 100
    }

    /// Every attack entry of a decoded unit record (chunk 9005 / 9006 / ...): the group that
    /// the `Attack` op of `sf2_data::plan` decodes. Empty when the record has none.
    #[must_use]
    pub fn list_of(record: &Record) -> Vec<Self> {
        for field in &record.fields {
            let Value::Group(group) = field else { continue };
            let [Value::U8(_), Value::List(entries)] = group.as_slice() else {
                continue;
            };
            return entries.iter().filter_map(|e| Self::from_entry(e)).collect();
        }
        Vec::new()
    }

    fn from_entry(entry: &[Value]) -> Option<Self> {
        let Value::U32(duration_ms) = entry.get(1)? else {
            return None;
        };
        let Value::U8(kind) = entry.get(2)? else {
            return None;
        };
        let Value::List(list) = entry.last()? else {
            return None;
        };
        let mut damage = Vec::with_capacity(list.len());
        for triple in list {
            let [Value::U8(kind), Value::U32(min), Value::U32(max)] = triple.as_slice() else {
                return None;
            };
            damage.push(DamageRange {
                kind: *kind,
                min: f32::from_bits(*min),
                max: f32::from_bits(*max),
            });
        }
        Some(Self {
            duration_ms: *duration_ms,
            kind: *kind,
            damage,
        })
    }

    /// The first melee entry (`SF2-RULES-A-ATTACK`, `0x00830c50`); with `need_damage`, the first
    /// one whose damage list is not empty.
    #[must_use]
    pub fn first_melee(list: &[Self], need_damage: bool) -> Option<&Self> {
        list.iter()
            .find(|a| a.is_melee() && (!need_damage || !a.damage.is_empty()))
    }
}

/// Names the hook rows use for a damage type byte (`FIRE`, `ICE`, `MENTAL`, `BLACK`,
/// `PROJECTILE`, ...). `abilityparameters.xml` names the types by word and the shipped data does
/// not map the type bytes to them; no body that does was found (`SF2-WORLD-COMBAT`), so the
/// map starts empty and the caller states what it knows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TypeNames(BTreeMap<u8, String>);

impl TypeNames {
    /// Name a damage type byte.
    pub fn name(&mut self, kind: u8, name: &str) {
        self.0.insert(kind, name.to_owned());
    }

    fn get(&self, kind: u8) -> Option<&str> {
        self.0.get(&kind).map(String::as_str)
    }
}

/// One edit a modifier makes to a damage entry (`SF2-RULES-A-HOOKS`).
#[derive(Debug, Clone, PartialEq)]
pub enum Hook {
    /// ResistantX / ProtectionX / VulnerableX / ImmuneX (one shared class): `amount x (1 -
    /// fraction)` for the matching type name.
    Reduce {
        /// The `ResistanceType` of the row.
        kind: String,
        /// The fraction taken off (a negative one adds).
        fraction: f32,
    },
    /// EffectBonus: `amount x (1 + pct/100)` for the matching bonus kind.
    EffectBonus {
        /// The `BonusType` of the row.
        bonus: String,
        /// The percentage.
        pct: f32,
    },
    /// DamageGain: a factor `1 + pct/100` when the victim is of the category.
    DamageGain {
        /// The `DamagegainType` of the row.
        category: String,
        /// The percentage.
        pct: f32,
    },
}

impl Hook {
    pub(crate) fn apply(
        &self,
        amount: &mut f32,
        kind: u8,
        names: &TypeNames,
        victim: &FigureStats,
    ) {
        match self {
            Self::Reduce {
                kind: want,
                fraction,
            } => {
                if names.get(kind) == Some(want.as_str()) {
                    *amount *= 1.0 - fraction;
                }
            }
            Self::EffectBonus { bonus, pct } => {
                if names.get(kind) == Some(bonus.as_str()) {
                    *amount *= 1.0 + pct / 100.0;
                }
            }
            Self::DamageGain { category, pct } => {
                if victim.categories.contains(category) {
                    *amount *= 1.0 + pct / 100.0;
                }
            }
        }
    }
}

/// The global difficulty option (`SF2-RULES-A-DIFF`, names `SF2-RULES-B-DIFFNAME`: 1 Easy,
/// 2 Normal, 3 Hard, 4 VeryHard).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Difficulty(pub u8);

impl Difficulty {
    /// The factor on damage dealt **to** the player party.
    #[must_use]
    pub fn to_party(self) -> f32 {
        match self.0 {
            1 => 0.75,
            3 => 1.2,
            4 => 1.3,
            _ => 1.0,
        }
    }

    /// The factor on damage dealt **by** the party to enemies.
    #[must_use]
    pub fn by_party(self) -> f32 {
        match self.0 {
            1 => 1.25,
            3 => 0.9,
            4 => 0.8,
            _ => 1.0,
        }
    }
}

impl Default for Difficulty {
    fn default() -> Self {
        Self(2)
    }
}

/// What a blow is asked to do.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StrikeOptions {
    /// The job flag `IgnoreHitChance`: no hit roll.
    pub ignore_hit_chance: bool,
    /// The global difficulty.
    pub difficulty: Difficulty,
}

/// What one blow did.
#[derive(Debug, Clone, PartialEq)]
pub struct Strike {
    /// Did the hit roll succeed?
    pub hit: bool,
    /// The final amount of each damage entry, after armour and the hooks.
    pub entries: Vec<(u8, f32)>,
    /// The sum of the entries, after the difficulty factors.
    pub total: f32,
    /// The health change made (negative), 0 for a miss.
    pub health_change: f32,
    /// Does the victim play the hit reaction (`SF2-RULES-A-STAGGER`)?
    pub stagger: bool,
    /// Did the blow take the victim to 0 health?
    pub killed: bool,
}

/// One damage roll: `rand(0 ..= trunc(max - min)) + min` (`SF2-RULES-A-ROLL`, inclusive draw).
pub fn roll_damage(rng: &mut Rng, min: f32, max: f32) -> f32 {
    let spread = (max - min).trunc().clamp(0.0, f32::from(u16::MAX));
    f32::from(rng.draw(spread as u16)) + min
}

/// The hit chance of an attacker (`SF2-RULES-A-HIT`).
#[must_use]
pub fn hit_chance(attacker: &FigureStats) -> u16 {
    if STATUSES_HALVED_HIT
        .iter()
        .any(|s| attacker.statuses.contains(s))
    {
        HIT_CHANCE_HALVED
    } else {
        HIT_CHANCE
    }
}

/// The hit roll: a draw of 1..=100, a miss when `chance < roll` (`SF2-RULES-A-HIT`).
pub fn rolls_hit(rng: &mut Rng, chance: u16) -> bool {
    let roll = rng.draw(99) + 1;
    chance >= roll
}

/// The stagger chance in percent from `share = damage x 100 / max health`
/// (`SF2-RULES-A-STAGGER`): `>= 25` certain, `17..25` 34 %, `10..17` 21 %, below 10 none.
#[must_use]
pub fn stagger_percent(damage: f32, max_health: f32) -> u8 {
    if max_health <= 0.0 {
        return 0;
    }
    let share = damage * 100.0 / max_health;
    if share >= 25.0 {
        100
    } else if share >= 17.0 {
        34
    } else if share >= 10.0 {
        21
    } else {
        0
    }
}

/// Run one blow's arithmetic without applying it. Draw order (`SF2-RULES-A-RNG`): the hit roll
/// (unless ignored), each damage entry in list order, then the hit reaction's roll, which the
/// victim's receive routine makes **once for every blow** (`src: 0x00813CD0` calls
/// `0x00876C90`, which draws before it branches on the damage share). Per entry: roll; physical
/// minus `armour x (1 - pierce)`, floor 0; then the attacker's hooks, then the victim's. The total
/// takes the difficulty factors.
pub fn compute(
    rng: &mut Rng,
    attacker: &FigureStats,
    victim: &FigureStats,
    attack: &AttackEntry,
    names: &TypeNames,
    options: StrikeOptions,
) -> Strike {
    resolve(rng, attacker, victim, attack, names, options, true)
}

/// Run a blow whose entries are already rolled (`SF2-RULES-E-SIMPLE`, `-E-DAMAGE`, `-E-DOT`,
/// `-E-FIREBALL`): a damage spell builds its packet itself and the receive routine applies it, so
/// there is **no** per-entry draw (not even the zero-width one a fixed amount would make). The
/// hit roll is likewise the attack chain's business, not a spell's, and is skipped.
#[must_use]
pub fn compute_prepared(
    rng: &mut Rng,
    attacker: &FigureStats,
    victim: &FigureStats,
    attack: &AttackEntry,
    names: &TypeNames,
    options: StrikeOptions,
) -> Strike {
    resolve(rng, attacker, victim, attack, names, options, false)
}

fn resolve(
    rng: &mut Rng,
    attacker: &FigureStats,
    victim: &FigureStats,
    attack: &AttackEntry,
    names: &TypeNames,
    options: StrikeOptions,
    rolls: bool,
) -> Strike {
    let miss = Strike {
        hit: false,
        entries: Vec::new(),
        total: 0.0,
        health_change: 0.0,
        stagger: false,
        killed: false,
    };
    if rolls && !options.ignore_hit_chance && !rolls_hit(rng, hit_chance(attacker)) {
        return miss;
    }
    let armour = victim.armour * (1.0 - attacker.armour_pierce);
    let mut entries = Vec::with_capacity(attack.damage.len());
    let mut total = 0.0;
    for range in &attack.damage {
        let mut amount = if rolls {
            roll_damage(rng, range.min, range.max)
        } else {
            range.min
        };
        if range.kind == PHYSICAL {
            amount = (amount - armour).max(0.0);
        }
        for hook in &attacker.attacker_hooks {
            hook.apply(&mut amount, range.kind, names, victim);
        }
        for hook in &victim.victim_hooks {
            hook.apply(&mut amount, range.kind, names, victim);
        }
        entries.push((range.kind, amount));
        total += amount;
    }
    if attacker.party {
        total *= options.difficulty.by_party();
    }
    if victim.party {
        total *= options.difficulty.to_party();
    }
    // The receive routine draws the reaction roll before it looks at the share: a certain or
    // impossible reaction still costs the engine one draw, so the stream stays in step.
    let percent = stagger_percent(total, victim.max_health());
    let roll = rng.draw(99);
    let stagger = match percent {
        0 => false,
        100.. => true,
        p => roll < u16::from(p),
    };
    Strike {
        hit: true,
        entries,
        total,
        health_change: 0.0,
        stagger,
        killed: false,
    }
}

/// The melee special's bonus on a damage list (`SF2-RULES-B-POWER`, start `0x0083dd80`): for
/// every physical entry `min += min(pct x min, A)` and `max += min(pct x max, B)`, with
/// `A = eval(9, P)`, `B = eval(0x17, P)`, `pct = eval(0x1f) x 0.01`.
pub fn melee_special_bonus(
    damage: &mut [DamageRange],
    spell: &SpellRecord,
    power: f32,
    level: u16,
) {
    let a = spell.eval(PARAM_BOUND_A, power, level);
    let b = spell.eval(PARAM_BOUND_B, power, level);
    let pct = spell.eval(PARAM_PERCENT, 0.0, level) * 0.01;
    for range in damage.iter_mut().filter(|r| r.kind == PHYSICAL) {
        range.min += (pct * range.min).min(a);
        range.max += (pct * range.max).min(b);
    }
}

impl World {
    /// Give an entity RPG stats. `false` when the id is not an entity.
    pub fn attach_stats(&mut self, id: EntityId, stats: FigureStats) -> bool {
        match self.entity_mut(id) {
            Some(entity) => {
                entity.stats = Some(stats);
                true
            }
            None => false,
        }
    }

    /// The health aspect's change function on an entity (`SF2-RULES-A-APPLY`): the signed change
    /// clamped to `0..=max`; reaching 0 takes the entity out of the world (`alive = false`,
    /// which the script world reads). Returns the change made, `None` for an entity with no
    /// stats or one already dead.
    pub fn change_health(&mut self, id: EntityId, delta: f32) -> Option<f32> {
        let entity = self.entity_mut(id)?;
        if !entity.alive {
            return None;
        }
        let stats = entity.stats.as_mut()?;
        let change = stats.change_health(delta);
        let died = !stats.is_alive();
        if died {
            entity.alive = false;
            // The job machine starts the die chain on the next tick (`SF2-WORLD-JOBS`). A figure
            // taken out by `FigureVanish` is not queued: only health at 0 dies.
            self.jobs.note_death(id);
            self.figure_died(id);
        }
        Some(change)
    }

    /// A script's assignment of a pool (`SF2-SCRIPT-CMD-HEALTHMODIFY`): the value is written as
    /// it is, without the change function's clamp (`src: 0x00834BB0 [decomp]`); a health of 0 or
    /// less then kills as [`Self::change_health`] does. `false` for an entity with no stats or
    /// already dead.
    pub fn assign_pool(&mut self, id: EntityId, mana: bool, value: f32) -> bool {
        let Some(entity) = self.entity_mut(id).filter(|e| e.alive) else {
            return false;
        };
        let Some(stats) = entity.stats.as_mut() else {
            return false;
        };
        if mana {
            stats.mana = value;
            return true;
        }
        stats.health = value;
        if !stats.is_alive() {
            entity.alive = false;
            self.jobs.note_death(id);
            self.figure_died(id);
        }
        true
    }

    /// One blow of `attack` from `attacker` onto `victim`, drawn from the world's stream and
    /// applied. `None` when either is missing, dead or has no stats.
    pub fn strike(
        &mut self,
        attacker: EntityId,
        victim: EntityId,
        attack: &AttackEntry,
        names: &TypeNames,
        options: StrikeOptions,
    ) -> Option<Strike> {
        let attacker_stats = self.live_stats(attacker)?.clone();
        let victim_stats = self.live_stats(victim)?.clone();
        let mut result = compute(
            self.rng_mut(),
            &attacker_stats,
            &victim_stats,
            attack,
            names,
            options,
        );
        if result.hit {
            // Frailty raises every damage entry against the figure it was put on
            // (`src: 0x008A1BF0`, `SF2-RULES-E-MELEE`); it costs no random draw.
            let raise = self.frailty_raise(victim, result.total);
            result.total += raise;
            let change = self.change_health(victim, -result.total)?;
            result.health_change = change;
            result.killed = !self.entity(victim)?.alive;
        }
        Some(result)
    }

    fn live_stats(&self, id: EntityId) -> Option<&FigureStats> {
        let entity = self.entity(id)?;
        if entity.alive {
            entity.stats.as_ref()
        } else {
            None
        }
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(DamageRange { kind, min, max });
crate::codec::codec_struct!(AttackEntry {
    duration_ms,
    kind,
    damage
});
crate::codec::codec_enum!(Hook {
    0 => Reduce { kind: kind, fraction: fraction },
    1 => EffectBonus { bonus: bonus, pct: pct },
    2 => DamageGain { category: category, pct: pct },
});
impl crate::codec::Codec for TypeNames {
    fn put(&self, w: &mut crate::codec::Writer) {
        w.put(&self.0);
    }
    fn get(r: &mut crate::codec::Reader<'_>) -> Result<Self, crate::codec::CodecError> {
        Ok(Self(r.get()?))
    }
}
impl crate::codec::Codec for Difficulty {
    fn put(&self, w: &mut crate::codec::Writer) {
        w.put(&self.0);
    }
    fn get(r: &mut crate::codec::Reader<'_>) -> Result<Self, crate::codec::CodecError> {
        Ok(Self(r.get()?))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::stats::{FigureClass, STATUSES_HALVED_HIT};

    fn blow(min: f32, max: f32) -> AttackEntry {
        AttackEntry {
            duration_ms: 1500,
            kind: 1,
            damage: vec![DamageRange {
                kind: PHYSICAL,
                min,
                max,
            }],
        }
    }

    fn fig(armour: u16, level: u16) -> FigureStats {
        FigureStats::from_values(100, 0, armour, level, FigureClass::Other)
    }

    #[test]
    fn a_roll_stays_inside_min_and_max_and_reaches_both() {
        let mut rng = Rng::from_words(1, 2, 3);
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for _ in 0..5000 {
            let v = roll_damage(&mut rng, 6.0, 12.0);
            lo = lo.min(v);
            hi = hi.max(v);
        }
        assert_eq!((lo, hi), (6.0, 12.0), "inclusive draw 0..=trunc(max-min)");
    }

    #[test]
    fn physical_minus_armour_floors_at_zero_and_elemental_ignores_it() {
        let mut rng = Rng::stand_in();
        let attacker = fig(0, 1);
        let victim = fig(10, 5); // armour 50
        let opts = StrikeOptions {
            ignore_hit_chance: true,
            ..StrikeOptions::default()
        };
        let s = compute(
            &mut rng,
            &attacker,
            &victim,
            &blow(10.0, 20.0),
            &TypeNames::default(),
            opts,
        );
        assert_eq!(s.total, 0.0);
        let elemental = AttackEntry {
            damage: vec![DamageRange {
                kind: 2,
                min: 10.0,
                max: 10.0,
            }],
            ..blow(0.0, 0.0)
        };
        let s = compute(
            &mut rng,
            &attacker,
            &victim,
            &elemental,
            &TypeNames::default(),
            opts,
        );
        assert_eq!(s.total, 10.0);
    }

    #[test]
    fn pierce_scales_the_armour() {
        let mut rng = Rng::stand_in();
        let mut attacker = fig(0, 1);
        attacker.armour_pierce = 0.5;
        let victim = fig(10, 5); // armour 50, effective 25
        let opts = StrikeOptions {
            ignore_hit_chance: true,
            ..StrikeOptions::default()
        };
        let s = compute(
            &mut rng,
            &attacker,
            &victim,
            &blow(100.0, 100.0),
            &TypeNames::default(),
            opts,
        );
        assert_eq!(s.total, 75.0);
    }

    #[test]
    fn the_hit_chance_halves_under_either_status() {
        let mut a = fig(0, 1);
        assert_eq!(hit_chance(&a), 100);
        for status in STATUSES_HALVED_HIT {
            a.statuses.clear();
            a.statuses.insert(status);
            assert_eq!(hit_chance(&a), 50);
        }
        let mut rng = Rng::from_words(9, 8, 7);
        let hits = (0..4000).filter(|_| rolls_hit(&mut rng, 50)).count();
        assert!((1700..2300).contains(&hits), "about half hit: {hits}");
        assert!((0..500).all(|_| rolls_hit(&mut rng, 100)));
    }

    #[test]
    fn hooks_run_attacker_then_victim_and_match_names() {
        let mut names = TypeNames::default();
        names.name(2, "FIRE");
        let mut attacker = fig(0, 1);
        attacker.attacker_hooks.push(Hook::EffectBonus {
            bonus: "FIRE".into(),
            pct: 50.0,
        });
        attacker.attacker_hooks.push(Hook::DamageGain {
            category: "UNDEAD".into(),
            pct: 100.0,
        });
        let mut victim = fig(0, 1);
        victim.categories.insert("UNDEAD".into());
        victim.victim_hooks.push(Hook::Reduce {
            kind: "FIRE".into(),
            fraction: 0.5,
        });
        let fire = AttackEntry {
            damage: vec![DamageRange {
                kind: 2,
                min: 100.0,
                max: 100.0,
            }],
            ..blow(0.0, 0.0)
        };
        let opts = StrikeOptions {
            ignore_hit_chance: true,
            ..StrikeOptions::default()
        };
        let mut rng = Rng::stand_in();
        // 100 x 1.5 x 2.0 x 0.5
        let s = compute(&mut rng, &attacker, &victim, &fire, &names, opts);
        assert_eq!(s.total, 150.0);
        // an unnamed type matches nothing
        let s = compute(
            &mut rng,
            &attacker,
            &victim,
            &fire,
            &TypeNames::default(),
            opts,
        );
        assert_eq!(s.total, 200.0);
    }

    #[test]
    fn difficulty_scales_the_total_by_side() {
        let mut party = fig(0, 1);
        party.party = true;
        let enemy = fig(0, 1);
        let attack = blow(100.0, 100.0);
        for (level, to_party, by_party) in [
            (1u8, 75.0, 125.0),
            (2, 100.0, 100.0),
            (3, 120.0, 90.0),
            (4, 130.0, 80.0),
        ] {
            let opts = StrikeOptions {
                ignore_hit_chance: true,
                difficulty: Difficulty(level),
            };
            let mut rng = Rng::stand_in();
            let a = compute(
                &mut rng,
                &enemy,
                &party,
                &attack,
                &TypeNames::default(),
                opts,
            );
            let b = compute(
                &mut rng,
                &party,
                &enemy,
                &attack,
                &TypeNames::default(),
                opts,
            );
            assert!((a.total - to_party).abs() < 1e-3, "{level}: {}", a.total);
            assert!((b.total - by_party).abs() < 1e-3, "{level}: {}", b.total);
        }
    }

    #[test]
    fn stagger_thresholds() {
        assert_eq!(stagger_percent(25.0, 100.0), 100);
        assert_eq!(stagger_percent(24.9, 100.0), 34);
        assert_eq!(stagger_percent(17.0, 100.0), 34);
        assert_eq!(stagger_percent(16.9, 100.0), 21);
        assert_eq!(stagger_percent(10.0, 100.0), 21);
        assert_eq!(stagger_percent(9.9, 100.0), 0);
        assert_eq!(stagger_percent(50.0, 0.0), 0);
    }

    #[test]
    fn the_melee_special_bonus_is_capped_by_the_two_bounds() {
        // Mighty Blow: (9, 50, k1) (23, 100, k1) (31, 200, k3), power 1 -> A = 50, B = 100, pct = 2.
        let spell = SpellRecord::new(68, &[(9, 50, 1), (23, 100, 1), (31, 200, 3)]);
        let mut list = vec![
            DamageRange {
                kind: PHYSICAL,
                min: 10.0,
                max: 20.0,
            },
            DamageRange {
                kind: 2,
                min: 10.0,
                max: 20.0,
            },
            DamageRange {
                kind: PHYSICAL,
                min: 100.0,
                max: 200.0,
            },
        ];
        melee_special_bonus(&mut list, &spell, 1.0, 5);
        assert_eq!((list[0].min, list[0].max), (30.0, 60.0));
        assert_eq!((list[1].min, list[1].max), (10.0, 20.0), "only physical");
        assert_eq!(
            (list[2].min, list[2].max),
            (150.0, 300.0),
            "capped at A and B"
        );
    }

    #[test]
    fn the_receive_draws_the_reaction_once_for_every_blow() {
        // Order (`SF2-RULES-A-RNG`): the hit roll, each entry, then the reaction, which the
        // receive routine draws before it looks at the share (`src: 0x00876C90`).
        let opts = StrikeOptions::default();
        let attacker = fig(0, 1);
        let victim = fig(0, 5);
        let attack = blow(10.0, 20.0);
        let mut rng = Rng::stand_in();
        let mut expected = rng;
        expected.draw(99); // hit roll: roll 1..=100 is a draw of 0..=99
        expected.draw(10); // the entry's 0..=trunc(20 - 10)
        expected.draw(99); // the reaction, always
        let _ = compute(
            &mut rng,
            &attacker,
            &victim,
            &attack,
            &TypeNames::default(),
            opts,
        );
        assert_eq!(rng.words(), expected.words(), "exactly three draws");
    }

    #[test]
    fn a_certain_reaction_still_draws_and_a_prepared_entry_draws_only_the_reaction() {
        let opts = StrikeOptions {
            ignore_hit_chance: true,
            ..StrikeOptions::default()
        };
        let attacker = fig(0, 1);
        // A blow of 100 on 100 health is a certain reaction (share 100).
        let victim = fig(0, 1);
        let attack = blow(100.0, 100.0);
        let mut rng = Rng::stand_in();
        let mut expected = rng;
        expected.draw(99); // the entry is rolled, even at a zero width
        expected.draw(99); // the reaction is drawn although it is certain
        let s = compute(
            &mut rng,
            &attacker,
            &victim,
            &attack,
            &TypeNames::default(),
            opts,
        );
        assert!(s.stagger);
        assert_eq!(rng.words(), expected.words());

        // A prepared entry (a spell amount the class built itself) is not rolled at all; only
        // the reaction's draw remains (`SF2-RULES-E-SIMPLE`, `SF2-RULES-E-RESIST`).
        let mut rng = Rng::stand_in();
        let mut expected = rng;
        expected.draw(99);
        let _ = compute_prepared(
            &mut rng,
            &attacker,
            &victim,
            &attack,
            &TypeNames::default(),
            opts,
        );
        assert_eq!(rng.words(), expected.words(), "one draw, the reaction");
    }

    #[test]
    fn attacks_are_read_from_a_decoded_record() {
        let record = Record {
            index: 0,
            offset: 0,
            len: 0,
            version: None,
            fields: vec![
                Value::U8(0),
                Value::Group(vec![
                    Value::U8(1),
                    Value::List(vec![vec![
                        Value::U8(2),
                        Value::U32(1040),
                        Value::U8(6),
                        Value::U8(8),
                        Value::List(vec![vec![
                            Value::U8(1),
                            Value::U32(6.0f32.to_bits()),
                            Value::U32(33.0f32.to_bits()),
                        ]]),
                    ]]),
                ]),
            ],
        };
        let list = AttackEntry::list_of(&record);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].kind, 6);
        assert_eq!(list[0].ticks(), 10);
        assert_eq!(list[0].damage[0].max, 33.0);
        assert!(AttackEntry::first_melee(&list, true).is_some());
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Melee combat arithmetic: the hit roll, damage reduction and the life update of a hit
//! (COMBAT-01-02, COMBAT-01-04, COMBAT-01-06).
//!
//! Implemented: campaign difficulty (0), the difficulty-1 base-90 arm and the flag-0x20 /
//! spell-line-0x0A halving ([`hit_chance_ctx`], 0x00717860), the difficulty-2 owner-0 strength
//! bonus (the `monster_bonus` argument of [`physical_damage`], 0x00717070), the race-1 daylight
//! scale (RACE-01-03), melee and physical damage, no spells. Rules left out, each named by its
//! spec entry:
//!
//! - COMBAT-01-04: spell action types (below 10000), which use base 10,000,000 and the spell
//!   resistance path.
//! - COMBAT-01-06: the spell-line modifiers of the target, last-stand chance, the 0x8000000
//!   damage factor and the death path.

use crate::figure::{figure_flags, Figure, HateEntry};

/// Pre-spell difficulty value that the original treats as campaign play (COMBAT-01-02).
pub const CAMPAIGN_DIFFICULTY: u8 = 0;

/// The campaign's difficulty byte for the options page's Difficulty row (OURS - the original
/// has no campaign choice, 0x00591010; owner decision 2026-11-15, docs/PARITY.md). The row lists
/// Normal (0), Low (1), High (2) - UI strings 0x1AAB, 0x1AB1, 0x1AAC - and takes the engine's
/// bytes of RACE-01-18, the same ones the free game's lobby uses (`FreeStart::engine_difficulty`:
/// less 1, normal 0, more 2): Low is the easy byte (the player's base hit chance 90), High the
/// monsters' +30 %. Anything else is Normal.
pub fn campaign_difficulty(option: i32) -> u8 {
    match option {
        1 => 1,
        2 => 2,
        _ => CAMPAIGN_DIFFICULTY,
    }
}

/// Base hit chance in percent (COMBAT-01-02).
const BASE_CHANCE: i64 = 60;
/// The base a player-owned attacker gets at difficulty 1 (0x00717860: 0x5A).
const EASY_BASE_CHANCE: i64 = 90;

/// The six spell lines whose presence on a charmed (mastered) attacker raises its base to 90 at
/// difficulty 1 (0x00717860).
pub const DIFFICULTY_ABILITY_LINES: [u16; 6] = [0x7A, 0xED, 0x2E, 0x78, 0xC5, 0x6C];
/// The spell line the flag-0x20 halving tests (0x00717860).
pub const HALVE_SPELL_LINE: u16 = 0x0A;
/// The spell line that forces the hit-chance daylight to full day (0x006FE38A: Illuminate,
/// SFSF `kGdSpellLineIlluminate`): a figure that carries it fights as if it were noon.
pub const ILLUMINATE_LINE: u16 = 0x0B;

/// The weapon-enchant chance (0x00717F00; SFSF `get_effect_chance`), on a 0..10000 scale: the
/// Poison line ([`POISON_LINE`]) weighs dexterity more, every other line is even. On
/// `rand(10000) <= chance` the enchant procs.
pub const POISON_LINE: u16 = 5;

/// The chance an enchant of `line` procs on a hit (0x00717F00): `(dex + int + 100) * 5`, or
/// `dex * 8 + int * 5 + 1400` for the Poison line (5). `dex` and `int` are the attacker's totals.
pub fn enchant_chance(dex: u16, int: u16, line: u16) -> u32 {
    if line == POISON_LINE {
        u32::from(dex) * 8 + u32::from(int) * 5 + 1400
    } else {
        (u32::from(dex) + u32::from(int) + 100) * 5
    }
}

/// Everything outside the two figure records that the hit chance reads (0x00717860): the
/// difficulty, the daylight the race term scales by (RACE-01-03) and the two spell-line tests the
/// engine makes with `0x006FE4EA`. The world builds it; the trace replay and the unit vectors use
/// [`HitContext::default`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HitContext {
    /// The game's difficulty byte (0x00717860/0x00717070): 0 = campaign, 1 = the player's base
    /// chance rises to 90, 2 = an owner-0 attacker's strength term rises 30 %.
    pub difficulty: u8,
    /// 0 = night, 256 = full day (RACE-01-03).
    pub daylight: u16,
    /// The attacker carries `HAS_SPELLS` and a spell of line [`HALVE_SPELL_LINE`] (0x00717860's
    /// flag-0x20 arm): the chance is halved.
    pub halve_for_spell_line: bool,
    /// The attacker has a master and one of [`DIFFICULTY_ABILITY_LINES`] (0x00717860's
    /// difficulty-1 second disjunct).
    pub charmed_ability: bool,
}

impl Default for HitContext {
    fn default() -> Self {
        HitContext {
            difficulty: CAMPAIGN_DIFFICULTY,
            daylight: 256,
            halve_for_spell_line: false,
            charmed_ability: false,
        }
    }
}

/// Hit chance in percent for `attacker` against `target` (COMBAT-01-02) with the full context
/// (0x00717860): the difficulty-1 base 90 for a player-owned (or charmed, ability-carrying)
/// attacker, the flag-0x20 / spell-line-0x0A halving, and the race-1 daylight scale (RACE-01-03).
///
/// Agility 0 is a division by zero in the original; here it is read as 1. A target of level 0 is
/// read as level 1 for the level-gap term.
pub fn hit_chance_ctx(attacker: &Figure, target: &Figure, ctx: HitContext) -> u16 {
    let mut base = BASE_CHANCE;
    if ctx.difficulty == 1 && (attacker.owner != 0 || (attacker.master != 0 && ctx.charmed_ability))
    {
        base = EASY_BASE_CHANCE;
    }

    let dexterity = i64::from(attacker.stats.dexterity.max());
    let agility = i64::from(target.stats.agility.max()).max(1);
    let ratio = dexterity * 1000 / agility;

    let src_level = i64::from(attacker.level);
    let tgt_level = i64::from(target.level).max(1);
    if src_level > tgt_level {
        base += (src_level * 100 / tgt_level - 100) / 10;
    }
    if src_level < tgt_level {
        base -= (100 - src_level * 100 / tgt_level) / 5;
    }
    let base = base.clamp(0, 100);

    let chance = if ratio <= 1000 {
        ((ratio * 6 + 4000) * base) / 10_000
    } else {
        100 - ((100 - base) * 1000) / ratio
    };
    let mut chance = u16::try_from(chance.clamp(0, 100)).unwrap_or(0);
    // The flag-0x20 (HAS_SPELLS) arm: a figure carrying spells of line 0x0A swings less surely.
    if attacker.has_flag(crate::spells::HAS_SPELLS) && ctx.halve_for_spell_line {
        chance >>= 1;
    }
    let scale = crate::race::daylight_hit_scale(attacker.race, ctx.daylight);
    u16::try_from(u64::from(chance) * u64::from(scale) / 100).unwrap_or(0)
}

/// Hit chance in percent for `attacker` against `target` (COMBAT-01-02) with the daylight the race
/// term reads (RACE-01-03) and no difficulty or spell-line terms. [`hit_chance`] is this function
/// at full day.
pub fn hit_chance_light(attacker: &Figure, target: &Figure, difficulty: u8, daylight: u16) -> u16 {
    hit_chance_ctx(
        attacker,
        target,
        HitContext {
            difficulty,
            daylight,
            ..HitContext::default()
        },
    )
}

/// Hit chance in percent for `attacker` against `target` (COMBAT-01-02) in full daylight and at
/// difficulty 0. The world's melee and shot paths use [`hit_chance_ctx`]; the trace replay and the
/// unit vectors use this.
pub fn hit_chance(attacker: &Figure, target: &Figure, difficulty: u8) -> u16 {
    hit_chance_light(attacker, target, difficulty, 256)
}

/// The weapon and race terms of the physical damage formula (COMBAT-01-04).
///
/// These come from the game data, not from the figure record: `sharpness` is the attacker's
/// weapon type (chunk 2063, 0..=100) and `blunt` / `slash` are the target race's sensitivities
/// (chunk 2022, percent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamageModifiers {
    pub sharpness: u8,
    pub blunt: u8,
    pub slash: u8,
}

/// Physical damage after armour (COMBAT-01-04): `(K * raw + 5000) / 10000`, with `K` from the
/// attacker's strength and level, the target's armour and the weapon/race terms.
///
/// `monster_bonus` is the difficulty-2 arm of `0x00717070` for an owner-0 attacker: a true value
/// raises the base 30 % (`base += base * 30 / 100`). The arm sits **after** the base has been
/// chosen for the action type and **before** the target's armour divide, so it covers the spell
/// base too ([`crate::spells::spell_damage_factor`]); the condition is the source's owner == 0
/// and the game's difficulty byte == 2 (RACE-01-18).
///
/// This is the one place the physical damage formula lives; the figure tooltip calls it with
/// `armor = 0` (the damage it shows, COMBAT-01-13), so the number a player reads is the number
/// combat uses. The result is clamped to `u16::MAX`.
pub fn physical_damage(
    strength: u16,
    level: u8,
    raw: u16,
    armor: u16,
    modifiers: DamageModifiers,
    monster_bonus: bool,
) -> u16 {
    let power = u64::from(strength) * (u64::from(level) + 9) * 3;
    let mut base = power * 10_000;
    if monster_bonus {
        base += base * 30 / 100;
    }
    let armour = u64::from(armor) + 100;
    let q = base / armour;

    let sharp = u64::from(modifiers.sharpness.min(100));
    let q2 = q * sharp / 100;
    let blunt = u64::from(modifiers.blunt);
    let slash = u64::from(modifiers.slash);
    let k = ((q.saturating_sub(q2)) * blunt / 100 + q2 * slash / 100 + 5) / 10;

    let reduced = (k * u64::from(raw) + 5000) / 10_000;
    u16::try_from(reduced).unwrap_or(u16::MAX)
}

/// Physical damage after armour (COMBAT-01-04): the attacker's block reduced by the target's
/// armour. Returns `raw` unchanged when the attacker is an unused slot or is reserved or dead.
/// `monster_bonus` is the difficulty-2 arm for an owner-0 attacker (see [`physical_damage`]).
/// Spell action types are not handled here (see the module note).
pub fn reduced_damage(
    src: &Figure,
    tgt: &Figure,
    raw: u16,
    modifiers: DamageModifiers,
    monster_bonus: bool,
) -> u16 {
    if src.is_free() || src.flags & (figure_flags::RESERVED_ONLY | figure_flags::DEAD) != 0 {
        return raw;
    }
    physical_damage(
        src.stats.strength.max(),
        src.level,
        raw,
        tgt.stats.armor.max(),
        modifiers,
        monster_bonus,
    )
}

/// The percentage with which a weapon hit stops its target's cast (0x007176B0, FIG-JOB-31): 15 at
/// equal levels, 5 more per level the target is below the attacker (at most 100), 2 less per level
/// it is above (at least 0). The level is the record's byte 25, the one the hit chance reads. The
/// caller compares it with one `rand(100)` draw (0..=100): `roll <= chance` stops the cast.
pub fn cast_break_chance(attacker_level: u8, target_level: u8) -> u16 {
    let (a, t) = (u16::from(attacker_level), u16::from(target_level));
    if t < a {
        ((a - t) * 5 + 15).min(100)
    } else {
        15u16.saturating_sub((t - a) * 2)
    }
}

/// Adds `amount` to the target's Life `used` word, capped at its maximum, and sets the DEAD flag
/// when `used` reaches the maximum (COMBAT-01-06 step 7 and the death flag).
///
/// Only the damage word and the flag change; hate, aggro and the death job belong to the world.
pub fn apply_damage(target: &mut Figure, amount: u16) {
    let max = target.stats.life.max();
    let room = max.saturating_sub(target.stats.life.used);
    target.stats.life.used = target.stats.life.used.saturating_add(amount.min(room));
    if target.stats.life.used >= max {
        target.flags |= figure_flags::DEAD;
        // A dead figure's queued orders are moot (INPUT-01-21).
        target.order_queue.clear();
    }
}

/// An UNKILLABLE figure below this percentage of its life is restored (0x006F4A57: `< 10`).
pub const UNKILLABLE_FLOOR_PERCENT: i32 = 10;

/// The share of its maximum an UNKILLABLE figure is restored to when it drops below
/// [`UNKILLABLE_FLOOR_PERCENT`] (0x006F4A57: `max * 0x5A / 100`).
pub const UNKILLABLE_RESTORE_PERCENT: u16 = 90;

// Aggro above this value means the figure is engaged with that enemy (COMBAT-01-07). The value is
// the `combat.engaged_aggro` rule (`docs/CONFIG-REFERENCE.md`), read from the world's
// [`crate::rules::Rules`]: a mod may move it, the player's file may not.
// The aggro a hit, a miss or a glance sets when the victim was not yet engaged (COMBAT-01-03) is
// the `combat.provoked_aggro` rule.

/// The slot of the hate table that holds `enemy`, if any.
fn hate_slot(figure: &Figure, enemy: u16) -> Option<usize> {
    if enemy == 0 {
        return None;
    }
    figure.hate.iter().position(|e| e.figure == enemy)
}

/// The aggro word of `enemy` in `figure`'s hate table, 0 when it has no entry (COMBAT-01-07).
pub fn aggro_of(figure: &Figure, enemy: u16) -> u16 {
    hate_slot(figure, enemy).map_or(0, |i| figure.hate.get(i).map_or(0, |e| e.aggro))
}

/// Put `entry` in the table (0x006AE160): into the slot of the same enemy (replacing it, or adding
/// its words when `accumulate`), else into the first empty slot, else over the lowest-priority
/// entry when the new one outranks it (priority: hate, then aggro).
fn insert_hate(figure: &mut Figure, entry: HateEntry, accumulate: bool) {
    if let Some(i) = hate_slot(figure, entry.figure) {
        if let Some(slot) = figure.hate.get_mut(i) {
            if accumulate {
                slot.aggro = slot.aggro.saturating_add(entry.aggro);
                slot.hate = slot.hate.saturating_add(entry.hate);
            } else {
                *slot = entry;
            }
        }
        return;
    }
    if let Some(slot) = figure.hate.iter_mut().find(|e| e.figure == 0) {
        *slot = entry;
        return;
    }
    let lowest = figure
        .hate
        .iter()
        .enumerate()
        .min_by_key(|(_, e)| (e.hate, e.aggro))
        .map(|(i, e)| (i, *e));
    if let Some((i, low)) = lowest {
        if (entry.hate, entry.aggro) > (low.hate, low.aggro) {
            if let Some(slot) = figure.hate.get_mut(i) {
                *slot = entry;
            }
        }
    }
}

/// Set the aggro of `enemy` (0x006B6670): the entry becomes `{value, hate = 100 if value > 10000}`
/// and the figure is flagged AGGROED. No effect when `enemy` is the figure itself.
pub fn set_aggro(
    figure: &mut Figure,
    self_index: u16,
    enemy: u16,
    value: u16,
    rules: &crate::rules::Rules,
) {
    if enemy == self_index {
        return;
    }
    figure.flags |= figure_flags::AGGROED;
    let hate = if value > rules.engaged_aggro { 100 } else { 0 };
    insert_hate(
        figure,
        HateEntry {
            figure: enemy,
            aggro: value,
            hate,
        },
        false,
    );
}

/// Add to the aggro of `enemy` without touching its hate (0x006B6670 in its adding mode): what
/// the sight pass does for an enemy it sees beyond the aggression range (FIG-JOB-T5).
pub fn add_aggro(figure: &mut Figure, self_index: u16, enemy: u16, value: u16) {
    if enemy == self_index {
        return;
    }
    figure.flags |= figure_flags::AGGROED;
    insert_hate(
        figure,
        HateEntry {
            figure: enemy,
            aggro: value,
            hate: 0,
        },
        true,
    );
}

/// The hate table cools down (0x006AEA10, once per 16 ticks per figure, FIG-JOB-T5): every
/// entry's aggro loses 5 % (2 % while it is engaged, at or above 10,000); an entry whose aggro is
/// spent loses 1 % of its hate instead, and is emptied when that is spent too. When no entry has
/// anything left the figure is no longer AGGROED.
pub fn cool_hate(figure: &mut Figure, rules: &crate::rules::Rules) {
    let mut all_spent = true;
    for e in figure.hate.iter_mut().filter(|e| e.figure != 0) {
        let percent: u32 = if e.aggro < rules.engaged_aggro { 5 } else { 2 };
        e.aggro = ((100 - percent) * u32::from(e.aggro) / 100) as u16;
        if e.aggro != 0 {
            all_spent = false;
            continue;
        }
        if e.hate != 0 {
            e.hate = (u32::from(e.hate) * 99 / 100) as u16;
            if e.hate != 0 {
                all_spent = false;
            } else {
                *e = HateEntry::default();
            }
        }
    }
    if all_spent {
        figure.flags &= !figure_flags::AGGROED;
    }
}

/// Set the hate of `enemy` (0x006B6AE0 with mode 0, what Forget and Distract call): the figure is
/// flagged AGGROED and the **whole** entry becomes `{enemy, 0, hate}`, so its aggro is gone; an
/// enemy without an entry takes a free one (or a weaker one's, 0x006AE160).
pub fn replace_hate(figure: &mut Figure, enemy: u16, hate: u16) {
    figure.flags |= figure_flags::AGGROED;
    insert_hate(
        figure,
        HateEntry {
            figure: enemy,
            aggro: 0,
            hate,
        },
        false,
    );
}

/// Add hate for `enemy` (0x006B6AE0): the entry's hate rises by `amount`, saturating.
pub fn add_hate(figure: &mut Figure, enemy: u16, amount: u16) {
    figure.flags |= figure_flags::AGGROED;
    insert_hate(
        figure,
        HateEntry {
            figure: enemy,
            aggro: 0,
            hate: amount,
        },
        true,
    );
}

/// What `victim` records when `attacker` swings at it: a miss, a glance or a hit that deals
/// `damage` (COMBAT-01-03, COMBAT-01-06 step 9). An enemy not yet engaged becomes engaged
/// (aggro 12,000, hate 100); a hit adds hate by the share of the life bar it took. `life_max` is
/// the victim's maximum Life.
pub fn record_attack(
    victim: &mut Figure,
    victim_index: u16,
    attacker: u16,
    damage: u16,
    rules: &crate::rules::Rules,
) {
    if attacker == victim_index {
        return;
    }
    if aggro_of(victim, attacker) < rules.engaged_aggro {
        set_aggro(victim, victim_index, attacker, rules.provoked_aggro, rules);
    }
    victim.flags |= figure_flags::AGGROED;
    if damage > 0 {
        let max = u32::from(victim.stats.life.max()).max(1);
        let share = u32::from(damage).min(max) * 10_000 / max;
        add_hate(victim, attacker, u16::try_from(share).unwrap_or(u16::MAX));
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

    /// The Difficulty row's three entries (Normal, Low, High) are the engine's bytes 0, 1, 2; an
    /// unknown value is Normal.
    /// FIG-JOB-31 (0x007176B0): 15 at a tie, +5 a level the target is below, -2 a level above.
    #[test]
    fn the_cast_break_chance_follows_the_level_gap() {
        for (attacker, target, chance) in [
            (10, 10, 15),
            (11, 10, 20),
            (20, 10, 65),
            (26, 10, 95),
            (27, 10, 100),
            (60, 10, 100),
            (10, 11, 13),
            (10, 17, 1),
            (10, 18, 0),
            (1, 60, 0),
        ] {
            assert_eq!(
                cast_break_chance(attacker, target),
                chance,
                "{attacker} on {target}"
            );
        }
    }

    #[test]
    fn the_options_row_maps_to_the_engines_difficulty_bytes() {
        assert_eq!(
            [0, 1, 2, 3, -1].map(campaign_difficulty),
            [0, 1, 2, CAMPAIGN_DIFFICULTY, CAMPAIGN_DIFFICULTY]
        );
    }

    fn figure(level: u8, dexterity: u16, agility: u16, armour: u16, strength: u16) -> Figure {
        let mut f = Figure {
            level,
            ..Figure::default()
        };
        f.stats.dexterity.base = dexterity;
        f.stats.agility.base = agility;
        f.stats.armor.base = armour;
        f.stats.strength.base = strength;
        f
    }

    const PLAIN: DamageModifiers = DamageModifiers {
        sharpness: 0,
        blunt: 100,
        slash: 100,
    };

    /// NPCSPELL-r43: an enemy that hit a figure stays in its hate table while it lives and the
    /// aggro is cooling (COMBAT-01-06/-07, AI-01-20): the entry is not dropped by the cooling of
    /// the first ticks, and the figure stays AGGROED.
    #[test]
    fn an_attacker_stays_in_the_table_while_the_aggro_cools() {
        let mut monster = figure(1, 0, 0, 0, 0);
        record_attack(&mut monster, 9, 3, 2, &crate::rules::Rules::default());
        let before = monster
            .hate
            .iter()
            .find(|e| e.figure == 3)
            .copied()
            .unwrap();
        assert_eq!(before.aggro, crate::rules::Rules::default().provoked_aggro);
        for _ in 0..10 {
            cool_hate(&mut monster, &crate::rules::Rules::default());
        }
        let after = monster
            .hate
            .iter()
            .find(|e| e.figure == 3)
            .copied()
            .unwrap();
        assert!(after.aggro > 0 && after.aggro < before.aggro, "{after:?}");
        assert!(monster.has_flag(figure_flags::AGGROED));
    }

    #[test]
    fn hit_chance_matches_the_spec_vectors() {
        let hero = figure(1, 25, 25, 0, 25);
        assert_eq!(hit_chance(&hero, &figure(1, 0, 20, 0, 0), 0), 68);
        assert_eq!(hit_chance(&hero, &figure(1, 0, 12, 0, 0), 0), 81);
        assert_eq!(hit_chance(&hero, &figure(1, 0, 25, 0, 0), 0), 60);
        assert_eq!(
            hit_chance(&figure(1, 19, 0, 0, 0), &figure(1, 0, 25, 0, 0), 0),
            51
        );
        assert_eq!(
            hit_chance(&figure(1, 12, 0, 0, 0), &figure(1, 0, 25, 0, 0), 0),
            41
        );
    }

    #[test]
    fn the_difficulty_one_base_rises_for_a_player_owned_attacker() {
        let hero = figure(1, 25, 25, 0, 25);
        let wolf = figure(1, 0, 12, 0, 0);
        // The default figure is owner 0 (the NPC side), so difficulty 1 changes nothing.
        assert_eq!(hit_chance(&hero, &wolf, 1), hit_chance(&hero, &wolf, 0));
        // A player-owned attacker: base 90 instead of 60 at difficulty 1.
        let mut owned = hero.clone();
        owned.owner = 1;
        let easy = hit_chance(&owned, &wolf, 1);
        assert!(easy > hit_chance(&owned, &wolf, 0), "{easy}");
        // A charmed figure with a difficulty ability line also rises; without one it does not.
        let ctx = |charmed| HitContext {
            difficulty: 1,
            charmed_ability: charmed,
            ..HitContext::default()
        };
        let mut charmed = hero.clone();
        charmed.master = 5;
        assert!(
            hit_chance_ctx(&charmed, &wolf, ctx(true))
                > hit_chance_ctx(&charmed, &wolf, ctx(false))
        );
    }

    #[test]
    fn the_difficulty_two_bonus_only_hits_an_owner_zero_attacker() {
        let hero = figure(1, 0, 0, 0, 25);
        let wolf = figure(1, 0, 0, 10, 0);
        let plain = reduced_damage(&hero, &wolf, 10_000, PLAIN, false);
        let bonus = reduced_damage(&hero, &wolf, 10_000, PLAIN, true);
        // The owner-0 attacker's strength term grows 30 %: K 6818 -> 8864.
        assert_eq!(plain, 6818);
        assert_eq!(bonus, 8864);
        assert!(bonus > plain);
        // A player-owned attacker is not affected by the difficulty-2 arm; the caller passes false.
    }

    #[test]
    fn the_difficulty_two_bonus_also_raises_the_spell_arm() {
        // 0x00717070: the base is chosen for the action type (melee/ranged P, spells 10,000,000)
        // and the owner-0 difficulty-2 arm adds 30 % *before* the armour divide, so it covers the
        // spell arm too (r65 read; the spell entry point is spell_damage_factor).
        let target = figure(1, 0, 0, 10, 0);
        let plain = crate::spells::spell_damage_factor(0x2E, &target, (100, 100), false);
        let boosted = crate::spells::spell_damage_factor(0x2E, &target, (100, 100), true);
        // Armour 10: q = 10,000,000 / 110 -> K 9091; boosted q = 13,000,000 / 110 -> K 11818.
        assert_eq!(plain, 9091);
        assert_eq!(boosted, 11818);
    }

    #[test]
    fn hit_chance_with_zero_agility_does_not_divide_by_zero() {
        let hero = figure(1, 25, 25, 0, 25);
        // Agility read as 1: ratio 25000, chance 100 - 40000 / 25000 = 99.
        assert_eq!(hit_chance(&hero, &figure(1, 0, 0, 0, 0), 0), 99);
    }

    #[test]
    fn the_flag_0x20_halving_needs_a_spell_of_line_0x0a() {
        let hero = figure(1, 25, 25, 0, 25);
        let wolf = figure(1, 0, 25, 0, 0);
        let base = hit_chance(&hero, &wolf, 0);
        let halved = hit_chance_ctx(
            &hero,
            &wolf,
            HitContext {
                halve_for_spell_line: true,
                ..HitContext::default()
            },
        );
        // Without HAS_SPELLS the flag arm does nothing.
        assert_eq!(base, halved, "no HAS_SPELLS flag");
        // With it, the chance halves.
        let mut carrying = hero.clone();
        carrying.flags |= crate::spells::HAS_SPELLS;
        let halved = hit_chance_ctx(
            &carrying,
            &wolf,
            HitContext {
                halve_for_spell_line: true,
                ..HitContext::default()
            },
        );
        assert_eq!(halved, base / 2);
    }

    /// COMBAT-01-04: the hero (strength 25, level 1) against the wolf of armour 10 gives K = 6818.
    #[test]
    fn reduction_matches_the_spec_vectors() {
        let hero = figure(1, 0, 0, 0, 25);
        let wolf = figure(1, 0, 0, 10, 0);
        assert_eq!(reduced_damage(&hero, &wolf, 4, PLAIN, false), 3);
        assert_eq!(reduced_damage(&hero, &wolf, 3, PLAIN, false), 2);
        assert_eq!(reduced_damage(&hero, &wolf, 2, PLAIN, false), 1);
        assert_eq!(reduced_damage(&hero, &wolf, 10_000, PLAIN, false), 6818);
    }

    #[test]
    fn reduction_passes_raw_through_for_reserved_or_dead_attackers() {
        let wolf = figure(1, 0, 0, 10, 0);
        let mut dead = figure(1, 0, 0, 0, 25);
        dead.flags |= figure_flags::DEAD;
        assert_eq!(reduced_damage(&dead, &wolf, 4, PLAIN, false), 4);
        let mut free = figure(1, 0, 0, 0, 25);
        free.owner = 0xFFFF;
        assert_eq!(reduced_damage(&free, &wolf, 4, PLAIN, false), 4);
    }

    #[test]
    fn a_first_hit_engages_and_every_hit_adds_hate_by_the_share_of_life() {
        // T-001: a monster hits the hero (life 25) for 1: (12000, 100 + 400); again: +400.
        let mut hero = figure(1, 0, 0, 0, 0);
        hero.stats.life.base = 25;
        record_attack(&mut hero, 167, 212, 1, &crate::rules::Rules::default());
        assert_eq!(
            hero.hate[0],
            HateEntry {
                figure: 212,
                aggro: 12_000,
                hate: 500
            }
        );
        record_attack(&mut hero, 167, 212, 1, &crate::rules::Rules::default());
        assert_eq!(hero.hate[0].hate, 900);
        assert!(hero.has_flag(figure_flags::AGGROED));
        // The hero's blow of 3 on a wolf of life 10: 3000.
        let mut wolf = figure(1, 0, 0, 0, 0);
        wolf.stats.life.base = 10;
        record_attack(&mut wolf, 99, 167, 3, &crate::rules::Rules::default());
        assert_eq!(wolf.hate[0].hate, 3_100);
        assert_eq!(aggro_of(&wolf, 167), 12_000);
        assert_eq!(aggro_of(&wolf, 1), 0);
    }

    #[test]
    fn a_miss_engages_without_hate() {
        let mut wolf = figure(1, 0, 0, 0, 0);
        wolf.stats.life.base = 10;
        record_attack(&mut wolf, 99, 167, 0, &crate::rules::Rules::default());
        assert_eq!(
            wolf.hate[0],
            HateEntry {
                figure: 167,
                aggro: 12_000,
                hate: 100
            }
        );
    }

    #[test]
    fn a_full_table_keeps_the_ten_that_matter() {
        let mut f = figure(1, 0, 0, 0, 0);
        f.stats.life.base = 100;
        for enemy in 1..=10u16 {
            add_hate(&mut f, enemy, enemy * 10);
        }
        // Weaker than the weakest (10): ignored.
        add_hate(&mut f, 50, 5);
        assert!(f.hate.iter().all(|e| e.figure != 50));
        // Stronger: replaces the weakest.
        add_hate(&mut f, 60, 500);
        assert!(f.hate.iter().any(|e| e.figure == 60));
        assert!(f.hate.iter().all(|e| e.figure != 1));
        // A figure never records itself as an enemy.
        set_aggro(&mut f, 7, 7, 12_000, &crate::rules::Rules::default());
        assert!(f.hate.iter().all(|e| e.figure != 7 || e.aggro == 0));
    }

    #[test]
    fn apply_damage_caps_at_the_maximum_and_sets_dead() {
        let mut f = figure(1, 0, 0, 0, 0);
        f.stats.life.base = 15;
        apply_damage(&mut f, 10);
        assert_eq!(f.stats.life.used, 10);
        assert!(!f.has_flag(figure_flags::DEAD));
        apply_damage(&mut f, 10);
        assert_eq!(f.stats.life.used, 15);
        assert!(f.has_flag(figure_flags::DEAD));
    }

    #[test]
    fn the_enchant_chance_weighs_dexterity_more_on_the_poison_line() {
        // (dex + int + 100) * 5 on a normal line.
        assert_eq!(enchant_chance(10, 20, 0x20), 650);
        // dex * 8 + int * 5 + 1400 on the Poison line (5).
        assert_eq!(enchant_chance(10, 20, POISON_LINE), 1580);
        assert_eq!(POISON_LINE, 5);
    }
}

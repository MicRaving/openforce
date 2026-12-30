// SPDX-License-Identifier: GPL-3.0-or-later
//! Which handler each spell job runs, with the parameters it reads from the spell row
//! (SPELL-01-T2).
//!
//! The engine has one handler per spell job (the table at SPELL-01-10). Most of them are one of a
//! few shapes that differ only in the attribute they touch and in which `Params[i]` of the row
//! holds the amount, the duration or the radius; [`handler_kind`] names the shape and those
//! indices for every job handled here, each with the handler's address. Nothing here is a game
//! number: every amount comes from the row the spell was cast with.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// src/internal/handlers/sf_spelleffect_handlers.cpp: the Conservation, Self Illusion/Mirage and
// Assistance effect handlers.

use crate::stats::AttributeId;

/// Where an amount comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Amount {
    /// `Params[i]` as it stands.
    Param(u8),
    /// The caster's power: `(charisma of the caster + 15) * Params[i] * 2 / 100`.
    Charisma(u8),
}

/// One attribute a modifier changes, and the spell-data key the applied change is kept under
/// when it is computed (a charisma-scaled change is clamped and remembered for the undo).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatChange {
    pub stat: AttributeId,
    pub amount: Amount,
    pub key: u8,
}

/// How long a lasting spell holds, in milliseconds of the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Duration {
    Param(u8),
    /// `Params[a] * Params[b]` (Decay: ticks times interval).
    Product(u8, u8),
}

/// When a lasting spell provokes its target (0x00729C90).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provoke {
    Never,
    /// Before the resist roll.
    First,
    /// Before the resist roll, and again when the spell runs out (Slowness).
    EveryRun,
    /// After the change took hold.
    OnHit,
}

/// A spell that changes attributes of one figure for a while (the first run applies, the second
/// undoes; EndSpell undoes too).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Modifier {
    pub changes: &'static [StatChange],
    /// A curse lowers the attributes, a blessing raises them.
    pub lower: bool,
    pub duration: Duration,
    /// The resist roll and the length of the resisted record (0 = none is shown); `None` = no
    /// roll.
    pub resist: Option<u32>,
    pub provoke: Provoke,
    /// Whether an older spell of the line on the figure ends first (Refresh 0x00729F90).
    pub refresh: bool,
    /// Whether the duration is added to the countdown (`to_do += d`) or replaces it.
    pub additive: bool,
}

/// A spell that changes attributes of every figure around a map position for a while.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AreaModifier {
    pub stats: &'static [AttributeId],
    pub amount: u8,
    pub radius: u8,
    pub duration: u8,
    pub lower: bool,
    /// Curses roll the resist for each figure and provoke it; blessings do neither.
    pub resist: bool,
    /// Only the caster's enemies that carry no spell of this line yet (Darkness Area). Every
    /// other area takes each living figure in reach, friend or enemy.
    pub enemies_without: Option<u16>,
    /// The length of each figure's hit record: the duration, or a fixed number of ticks.
    pub hit_fx: Option<u32>,
}

/// How a bolt computes its damage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoltDamage {
    Param(u8),
    /// Shock: by the target's intelligence between `Params[3]` and `Params[2]`.
    ShockCurve,
}

/// A spell that strikes one figure once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bolt {
    pub damage: BoltDamage,
    /// The target must be a valid spell target (0x006FE704), not just alive.
    pub needs_valid: bool,
    /// A resist provokes the target.
    pub provoke_on_resist: bool,
    /// `Params[i]` dealt to the caster as well (Suicide Death).
    pub self_damage: Option<u8>,
    /// The caster gains the life taken, at most what the target had (Life Tap).
    pub drain: bool,
    /// The critical-magic set may double it (the handler reads set byte 8).
    pub set_roll: bool,
}

/// A spell that strikes once and then again every interval (Fire Burst, Poison, Fire Ball's
/// burn).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Burn {
    pub first: u8,
    pub tick: u8,
    pub ticks: u8,
    pub interval: u8,
    /// Fire Burst burns until the count has passed `Params[ticks]` (one more burn); Poison
    /// until it reaches it.
    pub past_count: bool,
    /// The first hit's record length.
    pub hit_fx: u32,
    /// Poison wants a valid spell target and a live caster.
    pub needs_valid: bool,
}

/// What a figure hold does to its target besides the figure flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hold {
    /// Figure flags set while it holds.
    pub figure_flags: u32,
    /// Slot flags ([`super::slot_flags`]) set while it holds.
    pub slot_flags: u8,
    /// How long, in ms.
    pub duration: Duration,
    pub resist: Option<u32>,
    pub provoke: Provoke,
    pub refresh: bool,
    pub additive: bool,
    /// A warrior in an interruptible job drops it (0x006F0EF0).
    pub interrupts: bool,
    /// The record it shows instead of a hit for its duration: `(kind, ticks)`.
    pub record: Option<(u16, u32)>,
    /// Only a target of a level below `Params[i]` (Demoralization); others resist.
    pub level_below: Option<u8>,
    /// The hold shows no record at all (Dominate's break, 0x00735F40).
    pub quiet: bool,
}

/// A heal of one figure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HealAmount {
    Charisma(u8),
    Param(u8),
    /// All the life it lacks.
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heal {
    pub amount: HealAmount,
    /// Only a friend other than the caster, and the caster takes `Params[1]` (Suicide Heal).
    pub sacrifice: bool,
}

/// Mana moved between two figures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManaMove {
    /// Mana Tap: resist roll; the target loses up to its mana, the caster gains it.
    Tap,
    /// Sacrifice Mana: the caster gives its power in mana to the target.
    Sacrifice,
    /// Cannibalize (self only): `Params[0]` damage for `Params[1]` mana.
    Cannibalize,
}

/// A spell that strikes every figure around a map position at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AreaStrike {
    /// Pain Area: `Params[0]` to each enemy within `Params[1]` of the target position.
    Damage,
    /// Shockwave: the Shock curve (`Params[0..4]`) to each enemy within `Params[4]` of the
    /// caster.
    Shock,
    /// Extinct: each enemy within `Params[1]` of the caster with at most `Params[0]` life left
    /// dies; one with more loses its missing share of `Params[0]`.
    Extinct,
}

/// A rain: waves of falling effects at random cells around the target (Rain of Fire, Blizzard,
/// Rain of Stone).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rain {
    /// The falling effect (`kGdEffect*Fall`) and its hit (`*Hit`).
    pub fall: u16,
    pub hit: u16,
    /// The fall carries the sub-spell `Params[4]` (fire, ice) or `Params[4]` physical damage
    /// (stone).
    pub physical: bool,
}

/// Which spell on the target a cure looks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CureMatch {
    /// A spell of this line (Poison 5, Pestilence 0x17).
    Line(u16),
    /// A spell that needs black magic, curses (ability 7, specialisation 3) in any of its four
    /// requirement slots.
    Curse,
}

/// The shape of a job's handler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A line with no job (0): `AddSpell` stores the spell and the dispatch never runs it, so the
    /// cast does nothing (SPELL-01-34; the five job-0 lines of SPELL-01-09).
    Inert,
    Bolt(Bolt),
    Burn(Burn),
    /// Ice Burst (8, 98): a hit, a freeze, damage that counts down.
    IceStrike,
    /// Ice 1 / Ice 2 (126, 127): `Params[1]` damage and a freeze of `Params[0]` ms.
    FrostBolt,
    Heal(Heal),
    /// Healing Area (38): every friend around the position.
    HealArea,
    /// Sentinel Healing (39): the hurt friends around the position, `Params[1..]` each.
    SentinelHealing,
    /// Regenerate (48): a heal every `Params[1]` ms, `Params[2]` times.
    Regenerate,
    ManaMove(ManaMove),
    /// Mana Drain (60).
    ManaDrain,
    Modifier(Modifier),
    AreaModifier(AreaModifier),
    AreaStrike(AreaStrike),
    /// Tower Extinct (129): kills every enemy around the caster whose life is at most `Params[0]`.
    TowerExtinct,
    /// Fire Resistance (131): `Params[0]` for every figure of the caster's owner on the map.
    FireWard,
    /// Acid Cloud (64): `Params[3]` damage every `Params[1]` ms, `Params[2]` times, to the
    /// figures inside `Params[0]` that its race table marks.
    AcidCloud,
    Rain(Rain),
    /// A projectile effect that carries a sub-spell to the target (Fire Ball 1 `Params[4]`,
    /// the elemental almightiness `Params[0]`).
    Missile {
        sub_spell: u8,
    },
    RockBullet,
    Hold(Hold),
    Freeze,
    ThornShield,
    Thorns,
    /// Cure Poison (5) / Cure Disease (26) / Remove Curse (72): the first matching spell on the
    /// target ends, with a chance by its level.
    Cure(CureMatch),
    Summon,
    /// An aura (job 73, 0x0072FD40): every `Params[0]` ms, while the caster has `Params[8]` mana,
    /// one figure within `Params[2]` of it of the kind `Params[5]` (1 friends of its owner, 2
    /// enemies, 3 any) that does not carry the sub-spell yet gets the sub-spell `Params[6]`,
    /// carried by an aura record.
    Aura,
    /// Petrify (0x00742440): the target's level against `Params[0..3]` gives the chance to resist
    /// (0, 50, 75, 100 %); a hit holds it like Freeze for `Params[3] * Params[4]` ms.
    Petrify,
    /// Freeze Area (0x0073B740): up to `Params[2]` enemies within `Params[1]` of the position
    /// that fail the resist roll are frozen for `Params[0]` ms.
    FreezeArea,
    /// A warrior ability that marks its figure (a [`Hold`]); draft: the blow modifiers.
    Ability(Hold),
    /// A wave (85, 0x0074A5A0): `Params[0]` targets, one more for each of `Params[1]` and
    /// `Params[2]` that `roll(100)` does not pass; that many enemies within `Params[4]` of the
    /// caster get a projectile carrying the sub-spell `Params[3]`.
    Wave,
    /// Fog and Illuminate: a record on the position for `Params[interval] * Params[runs]` ms;
    /// every `Params[interval]` ms the figures within `Params[radius]` are marked (flag 0x40,
    /// Fog also slot flag 4) anew, `Params[runs] - 1` times.
    AreaPulse {
        radius: u8,
        interval: u8,
        runs: u8,
        slot_flag: bool,
    },
    // ---- the mind spells (`mind.rs`) ----------------------------------------------------------
    /// Hypnotize (15 0x0073C980, 118 0x0073D3F0) and Hypnotize Area (154 0x0073CD90): the target
    /// stands frozen in periods of the caster's power of `Params[0]` ms while the period count
    /// stays within `Params[1]`; a target of level `Params[2]` or more resists. Job 118 provokes
    /// again at each period.
    Hypnotize {
        area: bool,
        rearm_provokes: bool,
    },
    /// Confuse (62 0x007329A0) and Confuse Area (156 0x00732C30): the target carries the line
    /// that silences a caster (0x48 / 0xD8, SPELL-01-04) for the caster's power of `Params[0]`.
    Confuse {
        area: bool,
    },
    /// Amok (61 0x0072F590): the target forgets its fights and attacks anyone for the caster's
    /// power of `Params[0]` ms; a target of level `Params[1]` or more resists.
    Amok,
    /// Charm, Charm Animal, Dominate, Dominate Animal, Dominate Undead: the target follows the
    /// caster's side (its master is the caster) while the caster keeps paying.
    Control(Control),
    /// Befriend (93 0x007309B0): an enemy of level below `Params[0]` forgets the caster's side.
    Befriend,
    /// Forget (55 0x0073B240): the target's hate for the caster falls by chance bands.
    Forget,
    /// Disrupt (63 0x00735930): a target of a low enough level drops what it does.
    Disrupt,
    /// Distract (99 0x00735C30): the enemies around the caster hate it `Params[1]` % less.
    Distract,
    // ---- illusions (`illusion.rs`) ----------------------------------------------------------
    /// Invisibility (70 0x0073F530): enemies forget the target by level bands.
    Invisibility,
    /// Feign Death (122 0x00739590): the target lies as dead; enemies forget it.
    FeignDeath,
    /// Self Illusion (104 0x007463C0, SFSF `effect_self_illusion`) and Mirage (164 0x00740920):
    /// copies of the caster that cost mana to keep.
    Illusion {
        mirage: bool,
    },
    // ---- death and the dead (`necro.rs`) ----------------------------------------------------
    /// Raise Dead (52 0x00743AC0): the caster's side's corpses around the position rise as the
    /// undead of the summon table (0x0066E9C0).
    RaiseDead,
    /// Pestilence (25 0x00742060): a disease that grows by `Params[2]` every `Params[3]` ticks.
    Pestilence,
    /// Hallow (49 0x0073BC60): an undead target burns `Params[2]` times.
    Hallow,
    /// Revenge (151 0x00744DC0): the corpses of the caster's side around the position heal and
    /// refill the living.
    Revenge,
    /// Torture (152 0x00749F40): the enemy corpses around the position hurt and drain the living
    /// enemies.
    Torture,
    // ---- nature (`nature.rs`) ---------------------------------------------------------------
    /// Roots (163 0x00745880) and Roots Area (144 0x00745C60): the target cannot step and takes
    /// `Params[1]` every `Params[0]` ms, `Params[5]` times.
    Roots {
        area: bool,
    },
    /// Feet of Clay (155 0x007390E0): fight and cast speed down by `Params[1]`, no walking.
    FeetOfClay,
    /// Spark (116 0x007481A0): `Params[0]` to the target and a 5-tick jump to each enemy around.
    Spark,
    /// Tower Arrow (96 0x0072F840): a tower's arrow.
    TowerArrow,
    /// The chains (162 0x00731510): the sub-spell `Params[3]` jumps from figure to figure.
    Chain,
    // ---- dispels and mana (`magic.rs`) ------------------------------------------------------
    /// Dispel White / Black Aura (82 0x00735680, 83 0x007353D0).
    Dispel {
        white: bool,
    },
    /// Disenchant (124 0x00735180): a summoned figure of a level below `Params[0]` loses its
    /// master.
    Disenchant,
    /// Meditation (91 0x00740600): the caster's mana is full again.
    Meditation,
    /// Conservation (101, SFSF `effect_conservation`): a shield of `Params[0]` absorbs blows.
    Conservation,
    /// Shift Mana (150 0x00746F70) / Shift Life (158 0x0072D880).
    ShiftMana,
    ShiftLife,
    /// Reinforcement (153 0x00744170): the caster's figures around the position go to its
    /// monument.
    Reinforcement,
    /// Detect Magic / Detect Metal (30 0x00734A20, 100 0x00734CB0).
    Detect {
        metal: bool,
    },
    // ---- warrior abilities (`abilities.rs`) -------------------------------------------------
    /// War Cry (105 0x0072DF90), Patronize (107 0x0072CF60), Endurance (108 0x0072CB90): the
    /// caster and up to `Params[2]` friends within `Params[3]` carry the line for `Params[0]`.
    GroupAbility {
        line: u16,
        needs_valid: bool,
    },
    /// Benefactions (106 0x0072C090).
    Benefactions,
    /// Boons (110 0x0072C670).
    Boons,
    // ---- essences (`essence.rs`) ------------------------------------------------------------
    /// Black essence / almightiness (132 0x00737450, 133 0x0072E730).
    Leech,
    /// White essence / almightiness (134 0x00738000, 135 0x0072F330).
    Sanctify,
    /// Mental essence / almightiness (138 0x00737D20, 139 0x0072F050).
    MindEssence,
    /// The elemental essences' burn (140 0x007379C0, 141 0x0072ECA0).
    ElementalEssence,
    /// Mutation (157 0x00740E60).
    Mutation,
    /// The fake spell (165 0x00738E00): a hit record of 35 ticks, nothing else.
    FakeHit,
}

/// How a controlling spell decides it holds (SPELL-01-T2 "Control").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlTest {
    /// A target of a level below `Params[6]` (Charm); `animal`: of a race whose flags carry bit 3.
    Level { animal: bool },
    /// Dominate: `target level * 1000 <= clamp((charisma / (2 * caster level + 40) + 0.1) * 1000,
    /// 600, 1100) * Params[2]`; `animal` as above.
    Charisma { animal: bool },
    /// Dominate Undead: an UNDEAD target of a level up to `Params[2]`.
    Undead,
}

/// What a controlling spell costs each period.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlUpkeep {
    /// Charm: `Params[5]` mana and a roll against the target's level band (`Params[1..5]`).
    Chance,
    /// Dominate: `Params[1]` mana.
    Mana,
}

/// A spell that makes its target follow the caster's side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Control {
    pub test: ControlTest,
    pub upkeep: ControlUpkeep,
    /// The hit record's length (0 = until the spell ends).
    pub hit_len: u32,
    /// Dominate Animal shows a damage-tick record on every odd period.
    pub odd_record: bool,
}

/// The kind of a spell job, `None` for a job this crate does not run (it is stored and ends
/// with a [`super::super::handlers::GameEvent::SpellUnsupported`]). Every job the install's spell
/// table uses has a kind (a walk over its 3456 rows found none that maps to `None`; the jobs
/// without one are 10, 53, 54 and 125, which no spell line maps to).
pub fn handler_kind(job: u16) -> Option<Kind> {
    use AttributeId as A;
    macro_rules! ch {
        ($stat:ident, $amount:expr, $key:expr) => {
            StatChange {
                stat: A::$stat,
                amount: $amount,
                key: $key,
            }
        };
    }
    const fn curse(stat: &'static [StatChange], dur: Duration, resist_fx: u32, p: Provoke) -> Kind {
        Kind::Modifier(Modifier {
            changes: stat,
            lower: true,
            duration: dur,
            resist: Some(resist_fx),
            provoke: p,
            refresh: true,
            additive: true,
        })
    }
    const fn bless(stat: &'static [StatChange], dur: Duration) -> Kind {
        Kind::Modifier(Modifier {
            changes: stat,
            lower: false,
            duration: dur,
            resist: None,
            provoke: Provoke::Never,
            refresh: true,
            additive: true,
        })
    }
    const fn area(
        stats: &'static [AttributeId],
        amount: u8,
        radius: u8,
        duration: u8,
        lower: bool,
        hit_fx: Option<u32>,
    ) -> Kind {
        Kind::AreaModifier(AreaModifier {
            stats,
            amount,
            radius,
            duration,
            lower,
            resist: lower,
            enemies_without: None,
            hit_fx,
        })
    }
    const fn bolt(damage: BoltDamage, needs_valid: bool, provoke_on_resist: bool) -> Kind {
        Kind::Bolt(Bolt {
            damage,
            needs_valid,
            provoke_on_resist,
            self_damage: None,
            drain: false,
            set_roll: true,
        })
    }
    /// A bolt whose handler makes no roll for the critical-magic set.
    const fn plain_bolt(needs_valid: bool, provoke_on_resist: bool) -> Kind {
        Kind::Bolt(Bolt {
            damage: BoltDamage::Param(0),
            needs_valid,
            provoke_on_resist,
            self_damage: None,
            drain: false,
            set_roll: false,
        })
    }
    #[allow(clippy::too_many_arguments)]
    const fn hold(
        figure_flags: u32,
        slot_flags: u8,
        duration: Duration,
        resist: Option<u32>,
        provoke: Provoke,
        refresh: bool,
        additive: bool,
        interrupts: bool,
    ) -> Kind {
        Kind::Hold(Hold {
            figure_flags,
            slot_flags,
            duration,
            resist,
            provoke,
            refresh,
            additive,
            interrupts,
            record: None,
            level_below: None,
            quiet: false,
        })
    }
    const P0: Amount = Amount::Param(0);
    const P2: Amount = Amount::Param(2);
    const C0: Amount = Amount::Charisma(0);
    const D0: Duration = Duration::Param(0);
    const D1: Duration = Duration::Param(1);
    const KEY: u8 = super::key::STAT_MODIFIER;

    Some(match job {
        // No job: the five lines AddSpell gives job 0 (57 Spell Holy Might, 71 Spell Fear, 77
        // Wall of Rocks, 78 Ring of Rocks, 242). The engine stores the spell and never processes
        // it, so the cast has no effect (SPELL-01-09, SPELL-01-34).
        0 => Kind::Inert,
        // 0x00739FC0 Fire Burst, 0x00739A20 Fire Ball's burn (line 147).
        1 | 103 => Kind::Burn(Burn {
            first: 0,
            tick: 1,
            ticks: 2,
            interval: 3,
            past_count: true,
            hit_fx: 10,
            needs_valid: false,
        }),
        // 0x0073C070 Healing.
        2 => Kind::Heal(Heal {
            amount: HealAmount::Charisma(0),
            sacrifice: false,
        }),
        // 0x00733DB0 Death.
        3 => bolt(BoltDamage::Param(0), false, true),
        // 0x00742BE0 Poison: `Params[0]` now and every `Params[1]` ms, `Params[2]` more times.
        4 => Kind::Burn(Burn {
            first: 0,
            tick: 0,
            ticks: 2,
            interval: 1,
            past_count: false,
            hit_fx: 15,
            needs_valid: true,
        }),
        // 0x00733560 Cure Poison (line 5), 0x00733360 Cure Disease (line 23), 0x007449A0
        // Remove Curse (line 0x29, Remediless).
        5 => Kind::Cure(CureMatch::Line(5)),
        26 => Kind::Cure(CureMatch::Line(0x17)),
        // 0x0073F7D0 Invulnerability: flags 0x60, slot flags 6, `Params[0]` ms.
        6 => hold(0x60, 6, D0, None, Provoke::Never, true, true, false),
        // 0x00730BC0 (line 85): provoke, resist; flag 0x40, slot flag 4, `Params[0]` ms.
        7 => hold(0x40, 4, D0, Some(10), Provoke::First, false, true, false),
        // 0x0073DD50 Ice Burst, 0x0073E620 Ice Burst 2.
        8 | 98 => Kind::IceStrike,
        // 0x00747B80 Slowness: walking speed down by `Params[0]` % for `Params[1]` ms.
        11 => curse(&[ch!(WalkSpeed, P0, 0)], D1, 10, Provoke::EveryRun),
        // 0x0073B4B0 Freeze.
        12 => Kind::Freeze,
        // 0x00734150 Decay: armour down by `Params[2]` for `Params[0] * Params[1]` ms; provokes
        // after the hit; a resist shows for 25 ticks.
        13 => Kind::Modifier(Modifier {
            changes: &[ch!(Armor, P2, 0)],
            lower: true,
            duration: Duration::Product(0, 1),
            resist: Some(25),
            provoke: Provoke::OnHit,
            refresh: true,
            additive: false,
        }),
        // 0x007418C0 Pain.
        14 => bolt(BoltDamage::Param(0), true, true),
        // 0x00739750 Fire Ball 1: a missile with the burn `Params[4]`.
        17 => Kind::Missile { sub_spell: 4 },
        // 0x0073A610 Fire Shield 1, 0x0073E210 Ice Shield 2: flags 0x60, slot flags 6.
        18 => hold(0x60, 6, D0, None, Provoke::Never, true, false, false),
        19 => hold(0x60, 6, D0, None, Provoke::Never, true, true, false),
        // 0x0073F990 Life Tap.
        20 => Kind::Bolt(Bolt {
            damage: BoltDamage::Param(0),
            needs_valid: true,
            provoke_on_resist: true,
            self_damage: None,
            drain: true,
            set_roll: true,
        }),
        // 0x00734390 Decay 2 (area): armour down by `Params[1]` within `Params[0]` for
        // `Params[2]` ms.
        21 => area(&[A::Armor], 1, 0, 2, true, Some(10)),
        // 0x0073E3B0 Ice Shield 3 (stun): resist; FREEZED and slot flag 1 for `Params[0]` ms.
        22 => hold(0x100, 1, D0, Some(10), Provoke::Never, false, false, true),
        // 0x007499B0 Summon.
        23 => Kind::Summon,
        // 0x00741AF0 Pain Area.
        27 => Kind::AreaStrike(AreaStrike::Damage),
        // 0x00733FC0 Death Grasp: flag 0x20, slot flag 2 for `Params[0] * Params[1]` ms.
        28 => Kind::Hold(Hold {
            figure_flags: 0x20,
            slot_flags: 2,
            duration: Duration::Product(0, 1),
            resist: None,
            provoke: Provoke::Never,
            refresh: true,
            additive: false,
            interrupts: false,
            record: Some((crate::effects::kind::SPELL_RESOLVE, 10)),
            level_below: None,
            quiet: false,
        }),
        // 0x0073EF50 Inflexibility: agility.
        29 => curse(&[ch!(Agility, P0, 0)], D1, 0, Provoke::First),
        // 0x0074AA10 Weaken: strength.
        31 => curse(&[ch!(Strength, P0, 0)], D1, 10, Provoke::First),
        // 0x00733760 Dark Banishing: black resistance; provokes after the hit.
        32 => curse(&[ch!(ResistBlack, P0, 0)], D1, 25, Provoke::OnHit),
        // 0x00747DD0 Slowness Area, 0x0073F150 Inflexibility Area, 0x0074AC60 Weaken Area:
        // `Params[1]` within `Params[0]` for `Params[2]` ms.
        33 => area(&[A::WalkSpeed], 1, 0, 2, true, None),
        34 => area(&[A::Agility], 1, 0, 2, true, None),
        35 => area(&[A::Strength], 1, 0, 2, true, None),
        // 0x00744750 Remediless: provoke, resist; flag 0x40 for `Params[0]` ms.
        37 => hold(0x40, 4, D0, Some(10), Provoke::First, true, true, false),
        // 0x0073C250 Healing Area, 0x00746AB0 Sentinel Healing.
        38 => Kind::HealArea,
        39 => Kind::SentinelHealing,
        // 0x007431B0 Quickness, 0x0073A970 Flexibility, 0x00748DB0 Strength: the caster's
        // power (`Params[0]`) for `Params[1]` ms.
        40 => bless(&[ch!(WalkSpeed, C0, KEY)], D1),
        43 => bless(&[ch!(Agility, C0, KEY)], D1),
        45 => bless(&[ch!(Strength, C0, KEY)], D1),
        // 0x00743400 Quickness Area, 0x0073ABC0 Flexibility Area, 0x00749000 Strength Area: none
        // of the three asks whose figure it is, so an enemy inside gains as well.
        41 => area(&[A::WalkSpeed], 1, 0, 2, false, None),
        44 => area(&[A::Agility], 1, 0, 2, false, None),
        46 => area(&[A::Strength], 1, 0, 2, false, None),
        // 0x00749BB0 Thorn Shield, 0x00749D70 Thorns.
        42 => Kind::ThornShield,
        51 => Kind::Thorns,
        // 0x0073BAD0 Guard: armour up by `Params[0]` for `Params[1]` ms (no refresh).
        47 => Kind::Modifier(Modifier {
            changes: &[ch!(Armor, P0, 0)],
            lower: false,
            duration: D1,
            resist: None,
            provoke: Provoke::Never,
            refresh: false,
            additive: false,
        }),
        // 0x00743F60 Regenerate.
        48 => Kind::Regenerate,
        // 0x0073A7B0 Fire Shield 2: the shield's answer, `Params[0]`.
        50 => plain_bolt(false, false),
        // 0x00744BB0 Retention, 0x00731190 Brilliance: wisdom up by `Params[0]`.
        56 | 57 => bless(&[ch!(Wisdom, P0, 0)], D1),
        // 0x00746240 Sacrifice Mana, 0x007401A0 Mana Tap, 0x007403D0 Mana Tap Aura,
        // 0x007313A0 Cannibalize.
        58 => Kind::ManaMove(ManaMove::Sacrifice),
        59 | 130 => Kind::ManaMove(ManaMove::Tap),
        146 => Kind::ManaMove(ManaMove::Cannibalize),
        // 0x0073FDF0 Mana Drain.
        60 => Kind::ManaDrain,
        // 0x0072E370 Acid Cloud.
        64 => Kind::AcidCloud,
        // 0x00743730 Rain of Fire, 0x00730E00 Blizzard, 0x00748640 Rain of Stone.
        65 => Kind::Rain(Rain {
            fall: crate::effects::kind::METEOR_FALL,
            hit: crate::effects::kind::METEOR_HIT,
            physical: false,
        }),
        67 => Kind::Rain(Rain {
            fall: crate::effects::kind::BLIZZARD_FALL,
            hit: crate::effects::kind::BLIZZARD_HIT,
            physical: false,
        }),
        68 => Kind::Rain(Rain {
            fall: crate::effects::kind::STONE_FALL,
            hit: crate::effects::kind::STONE_HIT,
            physical: true,
        }),
        // 0x00747310 Shock.
        66 => bolt(BoltDamage::ShockCurve, true, true),
        72 => Kind::Cure(CureMatch::Curse),
        // 0x00749330 Suffocation (stamina), 0x00747980 Slow Fighting, 0x0073ED50 Inability
        // (dexterity): a resist shows no record.
        74 => curse(&[ch!(Stamina, P0, 0)], D1, 0, Provoke::First),
        75 => curse(&[ch!(FightSpeed, P0, 0)], D1, 0, Provoke::First),
        76 => curse(&[ch!(Dexterity, P0, 0)], D1, 0, Provoke::First),
        // 0x00749570 Suicide Death: `Params[0]` to the target, `Params[1]` to the caster.
        77 => Kind::Bolt(Bolt {
            damage: BoltDamage::Param(0),
            needs_valid: true,
            provoke_on_resist: true,
            self_damage: Some(1),
            drain: false,
            set_roll: true,
        }),
        // 0x00736E40 Endurance (stamina), 0x00738E90 Fast Fighting, 0x00734F30 Dexterity.
        78 => bless(&[ch!(Stamina, C0, KEY)], D1),
        79 => bless(&[ch!(FightSpeed, C0, KEY)], D1),
        80 => bless(&[ch!(Dexterity, C0, KEY)], D1),
        // 0x007497A0 Suicide Heal.
        81 => Kind::Heal(Heal {
            amount: HealAmount::Charisma(0),
            sacrifice: true,
        }),
        // 0x007453F0 Rock Bullet.
        86 => Kind::RockBullet,
        // 0x007406D0 Melt Resistance (ice), 0x00732750 Chill Resistance (fire).
        87 => curse(&[ch!(ResistIce, P0, 0)], D1, 25, Provoke::OnHit),
        88 => curse(&[ch!(ResistFire, P0, 0)], D1, 25, Provoke::OnHit),
        // 0x00731BF0 Charisma.
        89 => bless(&[ch!(Charisma, P0, 0)], D1),
        // 0x007370F0 Enlightenment: intelligence and wisdom by the caster's power `Params[0]`.
        90 => bless(
            &[
                ch!(Intelligence, C0, KEY),
                ch!(Wisdom, C0, super::key::STAT_MODIFIER_2),
            ],
            D1,
        ),
        // 0x00747580 Shockwave.
        92 => Kind::AreaStrike(AreaStrike::Shock),
        // 0x0073C770 Healing Aura's heal: `Params[0]`.
        97 => Kind::Heal(Heal {
            amount: HealAmount::Param(0),
            sacrifice: false,
        }),
        // 0x0073FBF0 Life Tap Aura's tap.
        102 => Kind::Bolt(Bolt {
            damage: BoltDamage::Param(0),
            needs_valid: true,
            provoke_on_resist: true,
            self_damage: None,
            drain: true,
            set_roll: false,
        }),
        // 0x00741E90 Tower Pain, 0x00739E00 Fire Bullet.
        119 => plain_bolt(true, true),
        128 => plain_bolt(false, true),
        // 0x00743020 Cloak of Nor (line 164): `Params[0]` ms, no flags.
        121 => hold(0, 0, D1, None, Provoke::Never, true, true, false),
        // 0x0073D7D0 Ice 1, 0x0073DA90 Ice 2.
        126 | 127 => Kind::FrostBolt,
        // 0x0073A3E0 Fire Resistance.
        131 => Kind::FireWard,
        // 0x007376F0 / 0x0072E9D0 the elemental almightiness: a missile with `Params[0]`.
        136 | 137 => Kind::Missile { sub_spell: 0 },
        // 0x0073C8C0 Holy Touch.
        143 => Kind::Heal(Heal {
            amount: HealAmount::Full,
            sacrifice: false,
        }),
        // 0x00738260 Eternity: dexterity, agility, fight and walking speed, each by the caster's
        // power of `Params[0]` (`Params[1..4]` are never read), for `Params[4]` ms.
        145 => bless(
            &[
                ch!(Dexterity, C0, KEY),
                ch!(Agility, C0, super::key::STAT_MODIFIER_2),
                ch!(FightSpeed, C0, super::key::STAT_MODIFIER_3),
                ch!(WalkSpeed, C0, super::key::STAT_MODIFIER_4),
            ],
            Duration::Param(4),
        ),
        // 0x007339B0 Darkness Area: black resistance down by `Params[1]` within `Params[2]` for
        // `Params[0]` ms, on the caster's enemies that carry no spell of line 200 yet.
        148 => Kind::AreaModifier(AreaModifier {
            stats: &[A::ResistBlack],
            amount: 1,
            radius: 2,
            duration: 0,
            lower: true,
            resist: true,
            enemies_without: Some(200),
            hit_fx: None,
        }),
        // 0x00738670 Extinct, 0x00738A50 Tower Extinct.
        71 => Kind::AreaStrike(AreaStrike::Extinct),
        129 => Kind::TowerExtinct,
        // 0x0072FD40 the auras.
        73 => Kind::Aura,
        // 0x00742440 Petrify, 0x0073B740 Freeze Area.
        24 => Kind::Petrify,
        // 0x00734760 Demoralization: provoke; a target below level `Params[1]` rolls the resist;
        // flag 0x40 (slot flag 4) for `Params[0]` ms.
        117 => Kind::Hold(Hold {
            figure_flags: 0x40,
            slot_flags: 4,
            duration: D0,
            resist: Some(10),
            provoke: Provoke::First,
            refresh: false,
            additive: true,
            interrupts: false,
            record: None,
            level_below: Some(1),
            quiet: false,
        }),
        // The warrior abilities that only mark their figure (flag 0x20, slot flag 2, a record of
        // 150 ticks): Berserk 0x0072C4A0, Shelter 0x0072D6B0, Durability 0x0072C9C0, True Shot
        // 0x0072DDC0, Steel Skin 0x0072DBF0, Salvo 0x0072D4E0, Riposte 0x0072D330, Critical Hits
        // 0x0072C810, Feedback 0x0074A3F0. The mark lasts `Params[0]` ms, except Riposte and
        // Feedback, whose handlers take the time from `Params[1]` (their `Params[0]` is the
        // share the on-hit phase reads: {75, 10000} and {64, 10000}).
        // Draft: what the mark does to a blow (COMBAT-01) is not applied here.
        109 | 111..=115 | 159 | 160 | 166 => Kind::Ability(Hold {
            figure_flags: 0x20,
            slot_flags: 2,
            duration: if matches!(job, 159 | 166) { D1 } else { D0 },
            resist: None,
            provoke: Provoke::Never,
            refresh: false,
            additive: false,
            interrupts: false,
            record: Some((crate::effects::kind::SPELL_HIT_TARGET, 150)),
            level_below: None,
            quiet: false,
        }),
        // 0x0074A5A0 the waves (of fire, ice, rocks).
        85 => Kind::Wave,
        // 0x0073AEF0 Fog: within `Params[0]`, every `Params[1]` ms, `Params[2]` times; 0x0073EA50
        // Illuminate: within `Params[2]`, every `Params[1]` ms, `Params[0]` times.
        9 => Kind::AreaPulse {
            radius: 0,
            interval: 1,
            runs: 2,
            slot_flag: true,
        },
        16 => Kind::AreaPulse {
            radius: 2,
            interval: 1,
            runs: 0,
            slot_flag: false,
        },
        149 => Kind::FreezeArea,
        // 0x007489D0 Tower Stone: Rock Bullet's stone (its own line's damage factor).
        120 => Kind::RockBullet,
        // ---- mind ----
        15 => Kind::Hypnotize {
            area: false,
            rearm_provokes: false,
        },
        118 => Kind::Hypnotize {
            area: false,
            rearm_provokes: true,
        },
        154 => Kind::Hypnotize {
            area: true,
            rearm_provokes: false,
        },
        62 => Kind::Confuse { area: false },
        156 => Kind::Confuse { area: true },
        61 => Kind::Amok,
        // 0x00731DC0 Charm, 0x00732280 Charm Animal, 0x00736060 Dominate, 0x00736500 Dominate
        // Animal, 0x00736A10 Dominate Undead.
        95 => Kind::Control(Control {
            test: ControlTest::Level { animal: false },
            upkeep: ControlUpkeep::Chance,
            hit_len: 0,
            odd_record: false,
        }),
        69 => Kind::Control(Control {
            test: ControlTest::Level { animal: true },
            upkeep: ControlUpkeep::Chance,
            hit_len: 0,
            odd_record: false,
        }),
        94 => Kind::Control(Control {
            test: ControlTest::Charisma { animal: false },
            upkeep: ControlUpkeep::Mana,
            hit_len: 0,
            odd_record: false,
        }),
        84 => Kind::Control(Control {
            test: ControlTest::Charisma { animal: true },
            upkeep: ControlUpkeep::Mana,
            hit_len: 10,
            odd_record: true,
        }),
        147 => Kind::Control(Control {
            test: ControlTest::Undead,
            upkeep: ControlUpkeep::Mana,
            hit_len: 0,
            odd_record: false,
        }),
        // 0x00735F40 Dominate's break (the spell 1693 every control adds on its target): flag
        // 0x20 / slot flag 2 for `Params[0]` ms, no record.
        123 => Kind::Hold(Hold {
            figure_flags: 0x20,
            slot_flags: 2,
            duration: D0,
            resist: None,
            provoke: Provoke::Never,
            refresh: false,
            additive: false,
            interrupts: false,
            record: None,
            level_below: None,
            quiet: true,
        }),
        93 => Kind::Befriend,
        55 => Kind::Forget,
        63 => Kind::Disrupt,
        99 => Kind::Distract,
        // ---- illusions ----
        70 => Kind::Invisibility,
        122 => Kind::FeignDeath,
        104 => Kind::Illusion { mirage: false },
        164 => Kind::Illusion { mirage: true },
        // ---- the dead ----
        52 => Kind::RaiseDead,
        25 => Kind::Pestilence,
        49 => Kind::Hallow,
        151 => Kind::Revenge,
        152 => Kind::Torture,
        // 0x00742700 Plague Area: agility, dexterity, stamina, strength, fight and walk speed
        // down by `Params[1]` within `Params[0]` of the position for `Params[2]` ms.
        36 => area(
            &[
                A::Agility,
                A::Dexterity,
                A::Stamina,
                A::Strength,
                A::FightSpeed,
                A::WalkSpeed,
            ],
            1,
            0,
            2,
            true,
            None,
        ),
        // ---- nature ----
        163 => Kind::Roots { area: false },
        144 => Kind::Roots { area: true },
        155 => Kind::FeetOfClay,
        116 => Kind::Spark,
        96 => Kind::TowerArrow,
        162 => Kind::Chain,
        // ---- dispels, mana, detection ----
        82 => Kind::Dispel { white: true },
        83 => Kind::Dispel { white: false },
        124 => Kind::Disenchant,
        91 => Kind::Meditation,
        101 => Kind::Conservation,
        // 0x00740000 Manashield: refresh; flags 0x60, slot flags 6 for `Params[0]` ms; blows are
        // paid from mana while it holds (the damage phase, `damage.rs`).
        161 => hold(0x60, 6, D0, None, Provoke::Never, true, false, false),
        // 0x0072FBC0 Assistance (SFSF `effect_assistance`): flag 0x20, slot flag 2 for
        // `Params[2]` ms; blows on the target are shared (the on-hit phase).
        142 => hold(
            0x20,
            2,
            Duration::Param(2),
            None,
            Provoke::Never,
            true,
            false,
            false,
        ),
        150 => Kind::ShiftMana,
        158 => Kind::ShiftLife,
        153 => Kind::Reinforcement,
        30 => Kind::Detect { metal: false },
        100 => Kind::Detect { metal: true },
        // ---- warrior abilities ----
        105 => Kind::GroupAbility {
            line: 0x94,
            needs_valid: true,
        },
        107 => Kind::GroupAbility {
            line: 0x96,
            needs_valid: false,
        },
        108 => Kind::GroupAbility {
            line: 0x97,
            needs_valid: true,
        },
        106 => Kind::Benefactions,
        110 => Kind::Boons,
        // ---- essences ----
        132 | 133 => Kind::Leech,
        134 | 135 => Kind::Sanctify,
        138 | 139 => Kind::MindEssence,
        140 | 141 => Kind::ElementalEssence,
        157 => Kind::Mutation,
        165 => Kind::FakeHit,
        _ => return None,
    })
}

/// The jobs [`handler_kind`] knows, in job order.
pub const IMPLEMENTED_JOBS: &[u16] = &[
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26,
    27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50,
    51, 52, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76,
    77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99,
    100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, 115, 116, 117, 118,
    119, 120, 121, 122, 123, 124, 126, 127, 128, 129, 130, 131, 132, 133, 134, 135, 136, 137, 138,
    139, 140, 141, 142, 143, 144, 145, 146, 147, 148, 149, 150, 151, 152, 153, 154, 155, 156, 157,
    158, 159, 160, 161, 162, 163, 164, 165, 166,
];

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn the_implemented_list_is_the_kind_table() {
        let known: Vec<u16> = (0..=170).filter(|j| handler_kind(*j).is_some()).collect();
        assert_eq!(known, IMPLEMENTED_JOBS);
    }
}

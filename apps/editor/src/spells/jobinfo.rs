// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell job table (SPELL-01-T2): which handler a spell line's job runs, the shape it has
//! here, and which `Params[i]` of the row it reads.
//!
//! One entry per job the shipped lines use; the job id of a line is the engine's own
//! `spell_job` mapping (`sf_game::spells::spell_job`, SPELL-01-09), so only the three display
//! strings come from the spec's inventory table. The names are SFSF's `GdSpellJob` names, the
//! shape names are `sf-game`'s handler shapes, and the parameter text is what the handler reads
//! from the row (P0 = `Params[0]`). A line whose job is 0 has no handler at all: the spell is
//! stored and never processed (SPELL-01-09).

/// One spell job as the editor shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobInfo {
    /// The job id (`GdSpellJob`).
    pub job: u16,
    /// The engine's name for the job ("Fireburst", "Pain").
    pub name: &'static str,
    /// The handler shape in `sf-game` ("Burn", "Bolt").
    pub shape: &'static str,
    /// Which row parameters the handler reads, with their meaning.
    pub params: &'static str,
}

const fn job(job: u16, name: &'static str, shape: &'static str, params: &'static str) -> JobInfo {
    JobInfo {
        job,
        name,
        shape,
        params,
    }
}

/// Every job the shipped spell lines use (159 of them), ascending.
pub const JOB_INFO: &[JobInfo] = &[
    job(
        1,
        "Fireburst",
        "Burn",
        "P0 hit, P1 burn, P2 burns-1, P3 interval ms",
    ),
    job(2, "Healing", "Heal", "P0 power (charisma-scaled heal)"),
    job(3, "Death", "Bolt", "P0 damage"),
    job(
        4,
        "Poison",
        "Burn",
        "P0 damage now and per tick, P1 interval ms, P2 ticks",
    ),
    job(
        5,
        "CurePoison",
        "Cure",
        "P0/P1/P2 level bands (cure always / 30 % / 10 %)",
    ),
    job(6, "Invulerability", "Hold", "P0 ms"),
    job(
        8,
        "Icestrike1",
        "IceStrike",
        "P0 hit, P1 interval ms, P2 freeze ms",
    ),
    job(9, "Fog", "AreaPulse", ""),
    job(11, "Slowness", "Modifier", "P0 walk %, P1 ms"),
    job(12, "Freeze", "Freeze", "P0 ms"),
    job(13, "Decay", "Modifier", "P0*P1 ms, P2 armour %"),
    job(14, "Pain", "Bolt", "P0 damage"),
    job(
        15,
        "IceShield",
        "Hypnotize",
        "P0 period power, P1 periods, P2 level limit",
    ),
    job(16, "Illuminate", "AreaPulse", ""),
    job(17, "FireBall1", "Missile", "P4 burn spell"),
    job(18, "FireShield1", "Hold", "P0 ms, P1 answer spell"),
    job(19, "IceShield2", "Hold", "P0 ms, P1 answer spell"),
    job(20, "Lifetap", "Bolt", "P0 damage = life drained"),
    job(22, "Iceshield3", "Hold", "P0 ms"),
    job(23, "Summon", "Summon", "P0 upkeep ms, P1 mana, P2 unit"),
    job(24, "Petrify", "Petrify", ""),
    job(
        25,
        "Pestilence",
        "Pestilence",
        "P0 damage, P1 ms, P2 growth, P3 every n-th, P4 level",
    ),
    job(26, "CureDisease", "Cure", "as 5"),
    job(27, "PainArea", "AreaStrike", "P0 damage, P1 radius"),
    job(28, "DeathGrasp", "Hold", "P0*P1 ms"),
    job(29, "Inflexibility", "Modifier", "P0 agility %, P1 ms"),
    job(30, "DetectMagic", "Detect", "P0 radius"),
    job(31, "Weaken", "Modifier", "P0 strength %, P1 ms"),
    job(32, "DarkBanishing", "Modifier", "P0 black res. %, P1 ms"),
    job(
        33,
        "SlownessArea",
        "AreaModifier",
        "P0 radius, P1 walk %, P2 ms",
    ),
    job(
        34,
        "InflexibilityArea",
        "AreaModifier",
        "P0 radius, P1 agility %, P2 ms",
    ),
    job(
        36,
        "PlaugeArea",
        "AreaModifier",
        "P0 radius, P1 six attributes %, P2 ms",
    ),
    job(37, "Remediless", "Hold", "P0 ms"),
    job(38, "HealingArea", "HealArea", "P0 radius, P1 power"),
    job(
        39,
        "SentinelHealing",
        "SentinelHealing",
        "P0 radius, P1..P3 powers by rank",
    ),
    job(40, "Quickness", "Modifier", "P0 power (walk), P1 ms"),
    job(
        41,
        "QuicknessArea",
        "AreaModifier",
        "P0 radius, P1 walk %, P2 ms",
    ),
    job(42, "Thornshield", "ThornShield", "P0 ms, P1 thorn spell"),
    job(43, "Flexibility", "Modifier", "P0 power (agility), P1 ms"),
    job(
        44,
        "FlexibilityArea",
        "AreaModifier",
        "P0 radius, P1 agility %, P2 ms",
    ),
    job(45, "Strength", "Modifier", "P0 power (strength), P1 ms"),
    job(
        46,
        "StrengthArea",
        "AreaModifier",
        "P0 radius, P1 strength %, P2 ms",
    ),
    job(47, "Guard", "Modifier", "P0 armour %, P1 ms"),
    job(
        48,
        "Regenerate",
        "Regenerate",
        "P0 power, P1 interval ms, P2 heals",
    ),
    job(49, "Hallow", "Hallow", "P0 power, P1 ms, P2 runs"),
    job(50, "Fireshield2", "Bolt", "P0 damage"),
    job(51, "Thorns", "Thorns", "P0 thorn power (damage factor)"),
    job(52, "RaiseDead", "RaiseDead", "P0 level %, P2 radius"),
    job(55, "Forget", "Forget", "P0..P3 chance bands"),
    job(56, "Retention", "Modifier", "P0 wisdom %, P1 ms"),
    job(57, "Brilliance", "Modifier", "P0 wisdom %, P1 ms"),
    job(58, "SacrificeMana", "ManaMove", "P0 power (mana given)"),
    job(59, "ManaTap", "ManaMove", "P0 power (mana taken)"),
    job(60, "ManaDrain", "ManaDrain", "P0 power (mana drained)"),
    job(61, "Amok", "Amok", "P0 power, P1 level limit"),
    job(62, "Confuse", "Confuse", "P0 power (silence)"),
    job(63, "Disrupt", "Disrupt", "P0..P3 level bands"),
    job(
        64,
        "AcidCloud",
        "AcidCloud",
        "P0 radius, P1 interval ms, P2 ticks, P3 damage",
    ),
    job(
        65,
        "RainOfFire",
        "Rain",
        "P0 wave ms, P1 waves, P2 ring, P3 falls, P4 sub-spell",
    ),
    job(
        66,
        "Shock",
        "Bolt",
        "P0 high, P1 low, P2 top int., P3 bottom int.",
    ),
    job(67, "Blizzard", "Rain", "as 65"),
    job(68, "RainOfStone", "Rain", "as 65, P4 physical damage"),
    job(69, "CharmAnimal", "Control", "as 95, animals only"),
    job(
        70,
        "Invisibility",
        "Invisibility",
        "P0 period ms, P1 periods, P2..P5 level bands",
    ),
    job(
        71,
        "Extinct",
        "AreaStrike",
        "P0 life threshold/damage, P1 radius",
    ),
    job(72, "RemoveCurse", "Cure", "as 5 (curses: req 7/3)"),
    job(
        73,
        "Aura",
        "Aura",
        "P0 pulse ms, P2 radius, P5 targets, P6 sub-spell, P8 mana",
    ),
    job(74, "Suffocation", "Modifier", "P0 stamina %, P1 ms"),
    job(75, "SlowFighting", "Modifier", "P0 fight speed %, P1 ms"),
    job(76, "Inability", "Modifier", "P0 dexterity %, P1 ms"),
    job(77, "SuicideDeath", "Bolt", "P0 damage, P1 self damage"),
    job(78, "Endurance", "Modifier", "P0 power (stamina), P1 ms"),
    job(
        79,
        "FastFighting",
        "Modifier",
        "P0 power (fight speed), P1 ms",
    ),
    job(80, "Dexterity", "Modifier", "P0 power (dexterity), P1 ms"),
    job(81, "SuicideHeal", "Heal", "P0 power, P1 self damage"),
    job(82, "DispelWhiteAura", "Dispel", "P0..P2 level bands, P3 ms"),
    job(83, "DispelBlackAura", "Dispel", "as 82 (black auras)"),
    job(84, "DominateAnimal", "Control", "as 94, animals only"),
    job(85, "Wave", "Wave", ""),
    job(86, "RockBullet", "RockBullet", "P0 power (damage factor)"),
    job(87, "MeltResistance", "Modifier", "P0 ice res. %, P1 ms"),
    job(88, "ChillResistance", "Modifier", "P0 fire res. %, P1 ms"),
    job(89, "Charisma", "Modifier", "P0 charisma %, P1 ms"),
    job(
        90,
        "Enlightement",
        "Modifier",
        "P0 power (int. and wisdom), P1 ms",
    ),
    job(91, "Meditation", "Meditation", "(mana full)"),
    job(
        92,
        "Shockwave",
        "AreaStrike",
        "P0..P3 Shock curve, P4 radius",
    ),
    job(93, "Befriend", "Befriend", "P0 level limit"),
    job(
        94,
        "Dominate",
        "Control",
        "P0 period ms, P1 mana, P2 strength factor",
    ),
    job(
        95,
        "Charm",
        "Control",
        "P0 period ms, P1..P4 level bands, P5 mana, P6 level limit",
    ),
    job(
        96,
        "TowerArrow",
        "TowerArrow",
        "P0 power (damage factor of that spell line)",
    ),
    job(97, "HealingAura", "Heal", "P0 heal"),
    job(98, "IceStrike2", "IceStrike", "as 8"),
    job(99, "Distract", "Distract", "P0 radius, P1 hate %"),
    job(100, "DetectMetal", "Detect", "P0 radius"),
    job(101, "Conservation", "Conservation", "P0 shield, P1 ms"),
    job(102, "LifeTapAura", "Bolt", "P0 damage = life drained"),
    job(
        103,
        "Fireball2",
        "Burn",
        "as 1 (the burn Fire Ball carries)",
    ),
    job(
        104,
        "SelfIllusion",
        "Illusion",
        "P0 copies, P1 %, P2 upkeep ms, P3 mana",
    ),
    job(
        105,
        "AbilityWarCry",
        "GroupAbility",
        "P0 ms, P1 blow %, P2 friends, P3 radius",
    ),
    job(
        106,
        "AbilityBenefactions",
        "Benefactions",
        "P0 life %, P1 friends, P2 radius",
    ),
    job(107, "AbilityPatronize", "GroupAbility", "as 105"),
    job(108, "AbilityEndurance", "GroupAbility", "as 105"),
    job(109, "AbilityBerserk", "Ability", ""),
    job(110, "AbilityBoons", "Boons", "P0 life %"),
    job(111, "AbilityShelter", "Ability", ""),
    job(112, "AbilityDurability", "Ability", ""),
    job(113, "AbilityTrueShot", "Ability", ""),
    job(114, "AbilitySteelskin", "Ability", ""),
    job(115, "AbilitySalvo", "Ability", ""),
    job(
        116,
        "Spark",
        "Spark",
        "P0 damage (target and the 8 cells around)",
    ),
    job(117, "Demoralization", "Hold", ""),
    job(
        118,
        "Hypnotize",
        "Hypnotize",
        "as 15, re-provokes each period",
    ),
    job(119, "TowerPain", "Bolt", "P0 damage"),
    job(120, "TowerStone", "RockBullet", ""),
    job(121, "CloakOfNor", "Hold", "P1 ms"),
    job(
        122,
        "FeignDeath",
        "FeignDeath",
        "P0 period ms, P1..P4 level bands",
    ),
    job(123, "DominateBreak", "Hold (quiet)", "P0 ms"),
    job(124, "Disenchant", "Disenchant", "P0 level limit"),
    job(126, "Ice1", "FrostBolt", "P0 freeze ms, P1 damage"),
    job(127, "Ice2", "FrostBolt", "as 126"),
    job(128, "FireBullet", "Bolt", "P0 damage"),
    job(129, "TowerExtinct", "AreaStrike", "as 71"),
    job(130, "ManaTapAura", "ManaMove", "as 59"),
    job(131, "FireResistance", "Modifier", "P0 fire res. %, P1 ms"),
    job(
        132,
        "EssenceBlack",
        "Leech",
        "P0 damage, P1 drain %, P2 agility, P3 fight speed, P4 ms",
    ),
    job(133, "AlmightinessBlack", "Leech", "as 132"),
    job(
        134,
        "EssenceWhite",
        "Sanctify",
        "P0 power, P1 thorn spell, P2 dexterity, P3 fight speed, P4 ms",
    ),
    job(135, "AlmightinessWhite", "Sanctify", "as 134"),
    job(136, "EssenceElemental", "Missile", "P0 sub-spell"),
    job(137, "AlmightinessElemental", "Missile", "P0 sub-spell"),
    job(
        138,
        "EssenceMental",
        "MindEssence",
        "P0..P3 int curve, P4 mana power, P5 level",
    ),
    job(139, "AlmightinessMental", "MindEssence", "as 138"),
    job(
        140,
        "EssenceElemental2",
        "ElementalEssence",
        "P0/P2 first, P1/P3 tick, P4 physical, P5 ticks, P6 ms",
    ),
    job(141, "AlmightinessMental2", "ElementalEssence", "as 140"),
    job(
        142,
        "Assistance",
        "Hold",
        "P2 ms (blows shared: P0 radius, P1 friends)",
    ),
    job(143, "HolyTouch", "Heal", "(full heal)"),
    job(
        144,
        "RootsArea",
        "Roots (area)",
        "P0 ms, P1 damage, P2 radius, P3+1 figures, P4 level, P5 periods",
    ),
    job(
        145,
        "Eternity",
        "Modifier",
        "P0..P3 powers (dex, agi, fight, walk), P4 ms",
    ),
    job(146, "Cannibalize", "ManaMove", "P0 self damage, P1 mana"),
    job(
        147,
        "DominateUndead",
        "Control",
        "P0 period ms, P1 mana, P2 level limit (undead)",
    ),
    job(
        148,
        "DarknessArea",
        "AreaModifier",
        "P0 ms, P1 black res. %, P2 radius",
    ),
    job(149, "FreezeArea", "FreezeArea", ""),
    job(150, "ShiftMana", "ShiftMana", "P0 radius"),
    job(
        151,
        "Revenge",
        "Revenge",
        "P0 radius, P1 corpses, P2 life power, P3 mana power",
    ),
    job(
        152,
        "Torture",
        "Torture",
        "P0 radius, P1 corpses, P2 damage, P3 mana",
    ),
    job(153, "Reinforcement", "Reinforcement", "P0 radius"),
    job(
        154,
        "HypnotizeArea",
        "Hypnotize (area)",
        "P0 period power, P1 periods, P2 level, P3 radius, P4+1 figures",
    ),
    job(
        155,
        "FeetOfClay",
        "FeetOfClay",
        "P0 ms, P1 fight/cast speed %, P2 radius, P3+1, P4 level, P5 periods",
    ),
    job(
        156,
        "ConfuseArea",
        "Confuse (area)",
        "P0 power, P1 level, P2 radius, P3+1 figures",
    ),
    job(157, "Mutation", "Mutation", "P0 ms, P1..P2 factor range"),
    job(158, "AbilityShiftLife", "ShiftLife", "P0 radius"),
    job(159, "AbilityRiposte", "Ability", ""),
    job(160, "AbilityCriticalHits", "Ability", ""),
    job(
        161,
        "AbilityManashield",
        "Hold",
        "P0 ms (blows paid from mana)",
    ),
    job(
        162,
        "Chain",
        "Chain",
        "P0 ms, P1 radius, P2 kind, P3 sub-spell, P4 jumps",
    ),
    job(
        163,
        "Roots",
        "Roots",
        "P0 ms, P1 damage, P4 level, P5 periods",
    ),
    job(
        164,
        "Mirage",
        "Illusion (mirage)",
        "P0 %, P1 upkeep ms, P2 mana",
    ),
    job(165, "FakeSpellOneFigure", "FakeHit", "(hit record of 35)"),
    job(166, "Feedback", "Ability", ""),
];

/// The information for one job.
pub fn job_info(job: u16) -> Option<&'static JobInfo> {
    JOB_INFO.iter().find(|info| info.job == job)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_sorted_and_named() {
        let mut last = 0;
        for info in JOB_INFO {
            assert!(info.job > last, "job {} is not ascending", info.job);
            assert!(!info.name.is_empty(), "job {} has no name", info.job);
            assert!(!info.shape.is_empty(), "job {} has no shape", info.job);
            last = info.job;
        }
        assert_eq!(JOB_INFO.len(), 159);
    }

    #[test]
    fn a_known_job_reads_its_row_parameters() {
        let pain = job_info(14).expect("job 14 is Pain");
        assert_eq!(pain.name, "Pain");
        assert_eq!(pain.shape, "Bolt");
        assert_eq!(pain.params, "P0 damage");
        assert!(job_info(0).is_none());
        assert!(job_info(65535).is_none());
    }
}

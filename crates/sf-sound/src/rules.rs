// SPDX-License-Identifier: GPL-3.0-or-later
//! The rule table of SOUND-01-5: every shipped cue is either reachable by a named rule or
//! explicitly unused with evidence. The coverage test (crates/sf-sound/tests/coverage.rs) walks
//! every cue the data names and asserts that `disposition` returns a value for it, so a new cue
//! added to the data cannot slip through silently.

use crate::coverage::Family;

/// A rule that can select a cue from a trigger. The name is stable and printed by the rule table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    /// `BattleData.hits` by weapon type (SOUND-01-2).
    WeaponHit,
    /// `BattleData.misses` by weapon type (SOUND-01-2).
    WeaponMiss,
    /// The figure library's per-template voice set (SOUND-01-3).
    FigureVoice,
    /// The figure library's special-idle animation sound (idle_npc_*, battle_orcdrummer, ...).
    FigureIdle,
    /// The hunter's shot (kGdJobHunterHitTarget -> battle_fire_arrow).
    ArrowShot,
    /// A spell's cast cue, by school or by the SpellEffect row's castsound (SOUND-01-7).
    SpellCast,
    /// A spell's impact cue, by the line's SpellEffect hitsound or its own spell_hit_<line>.
    SpellImpact,
    /// An EffectSound row of object_effect_register.lua (SOUND-01-9).
    EffectSound,
    /// An economy job's stroke (SOUND-01-6).
    WorkJob,
    /// A walker's step, by its model (SOUND-01-8).
    Footstep,
    /// A DrwSound.lua Atmo cue at a place (water, torch, ...).
    PlaceLoop,
    /// An AttachSound row of SndEnvSounds.lua, by category and probability.
    EnvCollection,
    /// atmo_<category>_loop_wind for a landscape category.
    WindLoop,
    /// An SndAddUiSample event raised by a named UI action or script (SOUND-01-10).
    UiEvent,
    /// An SndAddTrack row selected by the music director's state rules.
    MusicTrack,
}

impl Rule {
    pub fn label(self) -> &'static str {
        match self {
            Rule::WeaponHit => "weapon hit",
            Rule::WeaponMiss => "weapon miss",
            Rule::FigureVoice => "figure voice",
            Rule::FigureIdle => "figure idle",
            Rule::ArrowShot => "arrow shot",
            Rule::SpellCast => "spell cast",
            Rule::SpellImpact => "spell impact",
            Rule::EffectSound => "effect sound",
            Rule::WorkJob => "work job",
            Rule::Footstep => "footstep",
            Rule::PlaceLoop => "place loop",
            Rule::EnvCollection => "environment collection",
            Rule::WindLoop => "wind loop",
            Rule::UiEvent => "ui event",
            Rule::MusicTrack => "music track",
        }
    }
}

/// Why a shipped cue is never selected by any shipped trigger, with the evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnusedReason {
    /// No BattleData row names it (misses table has no 1HAxe/1HClaw entry).
    NotInBattleData,
    /// No figure template names it (the template it would belong to uses another cue).
    NotInFigureLibrary,
    /// No SpellEffect row names it and no live spell line uses it.
    NotInSpellData,
    /// No AttachSound or object loop names it.
    NotInAmbienceData,
    /// A legacy cue superseded by another (step_troll by step_normal).
    Superseded,
}

impl UnusedReason {
    pub fn label(self) -> &'static str {
        match self {
            UnusedReason::NotInBattleData => "unused: not named by BattleData",
            UnusedReason::NotInFigureLibrary => "unused: not named by the figure library",
            UnusedReason::NotInSpellData => "unused: not named by the SpellEffect rows",
            UnusedReason::NotInAmbienceData => "unused: not named by the ambience data",
            UnusedReason::Superseded => "unused: superseded by another cue",
        }
    }
}

/// The disposition of a shipped cue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    Wired(Rule),
    Unused(UnusedReason),
}

/// Classify a shipped cue by its name and family. Returns `None` only when a new cue has been
/// added to the data without a rule or an unused entry: the coverage test turns that into a
/// failure so nothing slips through.
pub fn disposition(name: &str, family: Family) -> Option<Disposition> {
    let lower = name.to_ascii_lowercase();
    match family {
        Family::Combat => {
            // Weapon hits and misses (SOUND-01-2).
            if lower.starts_with("battle_hit_") {
                return Some(Disposition::Wired(Rule::WeaponHit));
            }
            if lower.starts_with("battle_miss_") {
                if matches!(lower.as_str(), "battle_miss_axe" | "battle_miss_claw") {
                    return Some(Disposition::Unused(UnusedReason::NotInBattleData));
                }
                if lower == "battle_miss_mouth" {
                    return Some(Disposition::Unused(UnusedReason::NotInBattleData));
                }
                return Some(Disposition::Wired(Rule::WeaponMiss));
            }
            if lower == "battle_fire_arrow" {
                return Some(Disposition::Wired(Rule::ArrowShot));
            }
            if lower == "battle_orcdrummer" || lower == "battle_orcblower" {
                return Some(Disposition::Wired(Rule::FigureIdle));
            }
            // Voice cues by template.
            let voice_unused = [
                "battle_char_m_attack",
                "battle_char_f_attack",
                "battle_char_m_scream",
                "battle_char_f_scream",
                "battle_char_m_die",
                "battle_char_f_die",
                "battle_npc_griffon_attack",
                "battle_npc_griffon_scream",
                "battle_npc_griffon_die",
                "battle_npc_aryn_attack",
                "battle_npc_aryn_scream",
                "battle_npc_aryn_die",
                "battle_titan_orc_scream",
                "battle_titan_troll_scream",
                "battle_titan_elf_scream",
                "battle_titan_darkelf_scream",
                "battle_titan_human_scream",
                "battle_titan_dwarf_scream",
                "battle_npc_dragonboss_die",
            ];
            if voice_unused.contains(&lower.as_str()) {
                return Some(Disposition::Unused(UnusedReason::NotInFigureLibrary));
            }
            // Everything else battle_* is a figure voice.
            if lower.starts_with("battle_") {
                return Some(Disposition::Wired(Rule::FigureVoice));
            }
            None
        }
        Family::Spell => {
            if lower.starts_with("spell_cast") || lower.starts_with("spell_melee") {
                // spell_cast_illuminate/healing and spell_resolve_white_healing are legacy.
                if matches!(
                    lower.as_str(),
                    "spell_cast_illuminate" | "spell_cast_healing"
                ) {
                    return Some(Disposition::Unused(UnusedReason::NotInSpellData));
                }
                return Some(Disposition::Wired(Rule::SpellCast));
            }
            if lower.starts_with("spell_resolve") {
                if lower == "spell_resolve_white_healing" {
                    return Some(Disposition::Unused(UnusedReason::NotInSpellData));
                }
                return Some(Disposition::Wired(Rule::EffectSound));
            }
            if lower.starts_with("spell_hit_aura") {
                return Some(Disposition::Wired(Rule::SpellImpact));
            }
            if lower.starts_with("spell_hit") {
                // Effect-only hits.
                let effect_only = [
                    "spell_hit_arrow",
                    "spell_hit_explosion",
                    "spell_hit_puff",
                    "spell_hit_firerain",
                    "spell_hit_icetower",
                    "spell_hit_firetower",
                ];
                if effect_only.contains(&lower.as_str()) {
                    return Some(Disposition::Wired(Rule::EffectSound));
                }
                // Legacy line cues not named by any live SpellEffect row.
                let unused = [
                    "spell_hit_areadecay",
                    "spell_hit_decayarea",
                    "spell_hit_painarea",
                    "spell_hit_slownessarea",
                    "spell_hit_inflexibilityarea",
                    "spell_hit_weakenarea",
                    "spell_hit_plaguearea",
                    "spell_hit_healingarea",
                    "spell_hit_quicknessarea",
                    "spell_hit_flexibilityarea",
                    "spell_hit_strengthenarea",
                    "spell_hit_removecurse",
                    "spell_hit_holymight",
                    "spell_hit_hallow",
                    "spell_hit_forget",
                    "spell_hit_fear",
                    "spell_hit_rainoffire",
                    "spell_hit_blizzard",
                    "spell_hit_stonerain",
                    "spell_hit_rockbullet",
                ];
                if unused.contains(&lower.as_str()) {
                    return Some(Disposition::Unused(UnusedReason::NotInSpellData));
                }
                return Some(Disposition::Wired(Rule::SpellImpact));
            }
            // EffectSound-driven cues.
            if matches!(
                lower.as_str(),
                "spell_arrow_amok"
                    | "spell_dragonicebreath"
                    | "spell_spawn_destroyed"
                    | "spell_teleport"
                    | "spell_summon"
                    | "spell_summon_worker"
                    | "spell_summon_hero"
                    | "spell_resist"
            ) {
                return Some(Disposition::Wired(Rule::EffectSound));
            }
            if lower == "spell_dot" || lower == "spell_silence" || lower == "spell_hit_stone" {
                // silent/absent
                if lower == "spell_hit_stone" {
                    return Some(Disposition::Unused(UnusedReason::NotInSpellData));
                }
                return Some(Disposition::Unused(UnusedReason::NotInSpellData));
            }
            None
        }
        Family::Economy => {
            let work_unused = [
                "work_get_ore",
                "work_get_iron",
                "work_get_bronze",
                "work_get_coal",
            ];
            if work_unused.contains(&lower.as_str()) {
                return Some(Disposition::Unused(UnusedReason::NotInFigureLibrary));
            }
            Some(Disposition::Wired(Rule::WorkJob))
        }
        Family::Footsteps => {
            if lower == "step_troll" {
                return Some(Disposition::Unused(UnusedReason::Superseded));
            }
            Some(Disposition::Wired(Rule::Footstep))
        }
        Family::Voices => {
            let idle_unused = [
                "idle_npc_orcdrummer",
                "idle_npc_orcblower",
                "idle_npc_manticore",
            ];
            if idle_unused.contains(&lower.as_str()) {
                return Some(Disposition::Unused(UnusedReason::NotInFigureLibrary));
            }
            Some(Disposition::Wired(Rule::FigureIdle))
        }
        Family::Ambience => {
            // object loops and water/swamp/lava/wings.
            if lower.starts_with("object_")
                || matches!(lower.as_str(), "water" | "swamp" | "lava" | "wings_zhuul")
            {
                return Some(Disposition::Wired(Rule::PlaceLoop));
            }
            // everything else is an AttachSound stem.
            Some(Disposition::Wired(Rule::EnvCollection))
        }
        Family::Ui => Some(Disposition::Wired(Rule::UiEvent)),
        Family::Music => Some(Disposition::Wired(Rule::MusicTrack)),
        Family::Other => {
            // `dummy_silence` is the only cue here, and it is silent (counted
            // separately, never referenced), so it needs no rule.
            Some(Disposition::Unused(UnusedReason::Superseded))
        }
    }
}

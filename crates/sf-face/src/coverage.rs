// SPDX-License-Identifier: GPL-3.0-or-later
//! Which meshes get a face rig (FACE-01-13, WP-F6): only figures that speak. The shipped meshes
//! number 781 `figure_*` stems; a rig for an animal, a spider, a skeleton, a siege engine or a
//! head under a full helmet is wasted at best and a visible defect at worst (the finder reads a
//! helmet's pattern as eyes). The rules are ours, from the stems' names (`figure_<kind>_...`) and
//! the voices the game has (`sound/speech`, DIALOG-01): hero heads, bosses and NPCs that talk in
//! cutscenes, and the race units that stand in as dialog partners.

use crate::rig::FaceRig;
use serde::Serialize;

/// Bumped when the rules below change what gets a rig, so the converter runs again.
pub const VERSION: u32 = 2;

/// Who speaks with this mesh's head.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Role {
    /// A player character head (`figure_hero_{male,female}_head_*`).
    Hero,
    /// A named boss who talks in cutscenes (Rohen, Raith, Aryn...).
    Boss,
    /// A humanoid campaign figure (`figure_npc_*`) that talks.
    Npc,
    /// A race unit (human, elf, dwarf, dark elf, orc, troll) standing in as a dialog partner.
    Unit,
}

/// The bosses that are people. The others (bonecrusher, demon, dragon, giant, the mounted
/// Rohan) are creatures.
const SPEAKING_BOSSES: &[&str] = &[
    "aryn",
    "belial",
    "dryade",
    "dryade_ghost",
    "fial_darg",
    "raith",
    "raith_nocap",
    "rohen",
    "rohan_undead",
    "rohan_undead_ghost",
    "soulforger",
];

/// Speakers with a human face that the name rules below turn away, taken in by review
/// (FACE-02-23: each head's landmarks were looked at on its review sheet; ghosts are the
/// living figure's head drawn translucent). The reviewed refusals - the desert warriors' veils,
/// the gladiators' cage, the kithar's cat face, the sleeping dwarf's and the paladin ghost's
/// full helmets, the dwarf elder's blindfold - are `reject` entries in `data/overrides.json`.
const REVIEWED_SPEAKERS: &[(&str, Role)] = &[
    ("figure_npc_sleepingelf", Role::Npc),
    ("figure_npc_uru_ghost", Role::Npc),
    ("figure_elf_healer_cold_ghost", Role::Unit),
    ("figure_elf_ranger_ghost", Role::Unit),
    ("figure_human_mentalist_cold_ghost", Role::Unit),
    ("figure_human_clan_order_of_dawn_shadow", Role::Unit),
];

/// Is `rest` (the stem after `figure_npc_`) a humanoid campaign figure?
fn npc_speaks(rest: &str) -> bool {
    // The others of the review (the muscleman, the orc-cave healer, Aryn's small form, the
    // gladiators and desert warriors with their cages and veils) have no face to move.
    const PREFIXES: &[&str] = &["darkelf_", "elf_", "imperatorial_"];
    rest == "dervish" || PREFIXES.iter().any(|p| rest.starts_with(p))
}

/// Why a stem's head does not speak, or its [`Role`]. The reasons are short phrases for reports.
pub fn classify(stem: &str) -> Result<Role, &'static str> {
    if let Some((_, role)) = REVIEWED_SPEAKERS.iter().find(|(s, _)| *s == stem) {
        return Ok(*role);
    }
    let name = stem.strip_prefix("figure_").ok_or("not a figure mesh")?;
    let (kind, rest) = name.split_once('_').unwrap_or((name, ""));
    match kind {
        "animal" => Err("animal"),
        "titan" => Err("titan statue"),
        "hero" => {
            if rest.starts_with("male_head_") || rest.starts_with("female_head_") {
                Ok(Role::Hero)
            } else {
                Err("hero body part")
            }
        }
        "boss" => {
            if SPEAKING_BOSSES.contains(&rest) {
                Ok(Role::Boss)
            } else {
                Err("creature boss")
            }
        }
        "npc" => {
            if npc_speaks(rest) {
                Ok(Role::Npc)
            } else {
                Err("creature")
            }
        }
        // Tusked faces: the finder puts the lip line in the teeth or the tusks and the jaw tears
        // them (reviewed on all 100+ meshes, FACE-01-13); they are not dialog partners either.
        "orc" | "troll" => Err("orc or troll face"),
        "human" | "dwarf" | "elf" | "darkelf" => {
            if rest.starts_with("swarm_") {
                Err("swarm creature")
            } else if rest.starts_with("siege") {
                Err("siege engine")
            } else if rest.starts_with("totem") || rest.starts_with("tower_") {
                Err("totem or tower")
            } else if rest.contains("_ghost") || rest.contains("_shadow") {
                Err("spectral unit")
            } else {
                Ok(Role::Unit)
            }
        }
        _ => Err("unknown figure kind"),
    }
}

/// The least confidence of the eyes and the mouth the finder had for a rig to be trusted.
pub const MIN_CONFIDENCE: f32 = 0.5;

/// Chroma (max - min over max) of the skin colour above the eyes below which the "face" is
/// metal or bone, not skin: a helmet's pattern.
pub const MIN_SKIN_CHROMA: f32 = 0.08;

/// Is a found rig believable as a speaking face? `Err` names why not: a landmark the finder was
/// unsure about, or a face region with no skin colour (a full helmet, a mask).
pub fn trust(rig: &FaceRig) -> Result<(), &'static str> {
    let l = &rig.landmarks;
    let least = l
        .eye_left
        .confidence
        .min(l.eye_right.confidence)
        .min(l.mouth_centre.confidence);
    if least < MIN_CONFIDENCE {
        return Err("low landmark confidence");
    }
    if let Some(o) = &rig.overlays {
        let c = o.lid_colour;
        let hi = c.iter().cloned().fold(f32::MIN, f32::max);
        let lo = c.iter().cloned().fold(f32::MAX, f32::min);
        if hi > 0.0 && (hi - lo) / hi < MIN_SKIN_CHROMA {
            return Err("no skin colour (helmet or mask)");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speakers_and_rejects() {
        assert_eq!(classify("figure_hero_male_head_bald"), Ok(Role::Hero));
        assert_eq!(
            classify("figure_hero_female_head_blacktail"),
            Ok(Role::Hero)
        );
        assert_eq!(
            classify("figure_hero_male_chest_naked"),
            Err("hero body part")
        );
        assert_eq!(classify("figure_boss_rohen"), Ok(Role::Boss));
        assert_eq!(classify("figure_boss_dragon"), Err("creature boss"));
        assert_eq!(classify("figure_npc_darkelf_bard"), Ok(Role::Npc));
        assert_eq!(classify("figure_npc_basilisk"), Err("creature"));
        assert_eq!(classify("figure_animal_wolf_grey"), Err("animal"));
        assert_eq!(classify("figure_human_worker_warm"), Ok(Role::Unit));
        assert_eq!(
            classify("figure_elf_swarm_pixie_cold"),
            Err("swarm creature")
        );
        assert_eq!(classify("figure_dwarf_siege_warm"), Err("siege engine"));
        assert_eq!(
            classify("figure_troll_worker_warm"),
            Err("orc or troll face")
        );
        assert_eq!(classify("figure_npc_muscleman"), Err("creature"));
        assert_eq!(classify("figure_dwarf_elder_ghost"), Err("spectral unit"));
        assert_eq!(classify("terrain_grass"), Err("not a figure mesh"));
    }

    #[test]
    fn reviewed_speakers_come_in_by_name_not_by_kind() {
        assert_eq!(classify("figure_npc_sleepingelf"), Ok(Role::Npc));
        assert_eq!(classify("figure_elf_healer_cold_ghost"), Ok(Role::Unit));
        assert_eq!(
            classify("figure_human_clan_order_of_dawn_shadow"),
            Ok(Role::Unit)
        );
        // Their neighbours stay out: the rule is the list, not the name.
        assert_eq!(classify("figure_npc_sleepingdwarf"), Err("creature"));
        assert_eq!(classify("figure_npc_desertwarrior1"), Err("creature"));
        assert_eq!(classify("figure_human_paladin_ghost"), Err("spectral unit"));
        // Every listed stem is a figure mesh and none is listed twice.
        for (k, (s, _)) in REVIEWED_SPEAKERS.iter().enumerate() {
            assert!(s.starts_with("figure_"), "{s}");
            assert!(
                !REVIEWED_SPEAKERS.iter().skip(k + 1).any(|(o, _)| o == s),
                "{s} twice"
            );
        }
    }
}

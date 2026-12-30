// SPDX-License-Identifier: GPL-3.0-or-later
//! Footsteps: the `step_*` cues of `DrwSound.lua` and the player's own `walk` cue
//! (`docs/spec/SOUND-01.md` SOUND-01-8).
//!
//! The data has **no per-surface cue**: the script names `step_normal`, `step_troll`,
//! `step_talon`, `step_titan` and `step_blade` by the walker, not by ground. The ground the
//! walker stands on is therefore not consulted here (steps by ground are ours, `crate::variety`);
//! a model is matched to its library's cue by name, and the avatar's own steps use `walk`, which
//! the script gives a wider fall-off (15..200) than the world's steps (4..60).

/// World units between two footsteps of a walking figure. A figure's cell walk covers one cell
/// (5 world units, `std_camera::CELL_SIZE`) in four animation steps, so a stride of 1.25 units
/// gives four steps per cell. The value is the `audio.footstep_stride` key (round 47).
pub fn stride() -> f32 {
    sf_config::f32(sf_config::audio::FOOTSTEP_STRIDE).max(0.05)
}

/// The cue a figure's footstep plays, `None` for a walker whose library gives its walk clip no
/// sound or `dummy_silence` (`object_figure_init.lua`, `kGdJobGroupWalk`; SOUND-01-8): all the
/// animals, the goblins, the undead, the spiders and a few more walk silently. `avatar` is the
/// player's own figure, whose steps are the `walk` cue.
pub fn footstep_cue(model_name: &str, avatar: bool) -> Option<&'static str> {
    if avatar {
        return Some("walk");
    }
    let lower = model_name.to_ascii_lowercase();
    let stem = lower.split('+').next().unwrap_or(&lower);
    let mut words = stem.strip_prefix("figure_").unwrap_or(stem).split('_');
    let mut word = || words.next().unwrap_or("");
    let (family, kind, more) = (word(), word(), word());
    match (family, kind) {
        ("animal", _) | ("orc", "drummer") | ("titan", "human") | ("elf", "siege") => return None,
        ("human", "siege") if more == "mage" => return None,
        ("troll" | "elf" | "darkelf", "swarm") if matches!(more, "vulture" | "pixie" | "bat") => {
            return None;
        }
        (
            "npc",
            "goblin" | "ghoul" | "wraith" | "skeleton" | "succubus" | "medusa" | "manticore"
            | "ogre" | "beastman" | "elemental" | "minotaur" | "zombie" | "spectre" | "basilisk"
            | "giantspider" | "giantbeetle",
        ) => return None,
        ("npc", "gargoyle" | "smalldragon") | ("boss", "demon") => return Some("step_talon"),
        ("npc", "demon") if more == "lesser" => return Some("step_talon"),
        ("npc", "golem" | "giant" | "zhuul") | ("boss", "bonecrusher") => {
            return Some("step_titan");
        }
        ("boss", "fial") => return Some("step_titan"),
        ("npc", "scorpionblade") | ("boss", "soulforger") => return Some("step_blade"),
        _ => {}
    }
    Some(if stem.contains("titan") {
        "step_titan"
    } else if stem.contains("talon") {
        "step_talon"
    } else if stem.contains("blade") {
        "step_blade"
    } else {
        "step_normal"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_avatars_steps_are_the_walk_cue_and_a_walker_follows_its_library() {
        assert_eq!(footstep_cue("figure_hero_male_head", true), Some("walk"));
        for (model, cue) in [
            ("figure_boss_titan_ice", Some("step_titan")),
            ("figure_npc_talon", Some("step_talon")),
            ("figure_npc_orc_worker", Some("step_normal")),
            ("figure_npc_giant_ice", Some("step_titan")),
            ("figure_npc_demon_lesser", Some("step_talon")),
            ("figure_npc_blade_weaver", Some("step_blade")),
            ("figure_titan_orc", Some("step_titan")),
            ("figure_titan_human", None),
            ("figure_animal_rabbit_normal", None),
            ("figure_npc_goblin_axe", None),
            ("figure_npc_giantspider", None),
            ("figure_human_siege_mage", None),
        ] {
            assert_eq!(footstep_cue(model, false), cue, "{model}");
        }
    }
}

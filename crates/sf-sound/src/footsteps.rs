// SPDX-License-Identifier: GPL-3.0-or-later
//! Footsteps: the `step_*` cues of `DrwSound.lua` and the player's own `walk` cue
//! (`docs/spec/SOUND-01.md` SOUND-01-8).
//!
//! The data has **no per-surface cue**: the script names `step_normal`, `step_troll`,
//! `step_talon`, `step_titan` and `step_blade` by the walker, not by ground. The ground the
//! walker stands on is therefore not consulted; a model is matched to its cue by name
//! (`figure_boss_titan...` walks on `step_titan`), and the avatar's own steps use `walk`, which
//! the script gives a wider fall-off (15..200) than the world's steps (4..60).

/// World units between two footsteps of a walking figure. A figure's cell walk covers one cell
/// (5 world units, `std_camera::CELL_SIZE`) in four animation steps, so a stride of 1.25 units
/// gives four steps per cell. The value is the `audio.footstep_stride` key (round 47).
pub fn stride() -> f32 {
    sf_config::f32(sf_config::audio::FOOTSTEP_STRIDE).max(0.05)
}

/// The cue a figure's footstep plays. `avatar` is the player's own figure, whose steps are the
/// `walk` cue; every other walker uses the `step_*` cue its model names.
pub fn footstep_cue(model_name: &str, avatar: bool) -> &'static str {
    if avatar {
        return "walk";
    }
    let lower = model_name.to_ascii_lowercase();
    if lower.contains("titan") {
        "step_titan"
    } else if lower.contains("talon") {
        "step_talon"
    } else if lower.contains("blade") {
        "step_blade"
    } else {
        "step_normal"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_avatars_steps_are_the_walk_cue_and_a_walker_follows_its_model() {
        assert_eq!(footstep_cue("figure_hero_male_head", true), "walk");
        assert_eq!(footstep_cue("figure_boss_titan_ice", false), "step_titan");
        assert_eq!(footstep_cue("figure_npc_talon", false), "step_talon");
        assert_eq!(footstep_cue("figure_npc_orc_worker", false), "step_normal");
    }
}

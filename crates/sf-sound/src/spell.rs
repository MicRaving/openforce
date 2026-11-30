// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell sounds: the `spell_cast_*` cue a cast begins with and the `spell_hit_*` cue its
//! effect plays (`docs/spec/SOUND-01.md` SOUND-01-7).
//!
//! The hook is the spell's **line handle** (chunk 2054's `MeshName`, e.g.
//! `ui_spell_EM_Fire_FireBurst`): its second word names the magic school
//! (`EM_Fire`, `EM_Ice`, `EM_Earth`, `EM_Air`, `WM` white, `BM` black, `MM` mental) and its last
//! word the line (`FireBurst`, `Healing`, `Pain`). The cast cue is the school's; the impact cue
//! is the line's own `spell_hit_<line>` when `DrwSound.lua` carries it, else the school's
//! default. The mapping is by name, so a line whose handle the data spells differently falls
//! back to the school and is reported by the coverage test rather than guessed.

/// The magic school a line's handle names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum School {
    Fire,
    Ice,
    Earth,
    Air,
    White,
    Black,
    Mental,
    Unknown,
}

fn school_of(handle: &str) -> School {
    let lower = handle.to_ascii_lowercase();
    if lower.contains("em_fire") {
        School::Fire
    } else if lower.contains("em_ice") {
        School::Ice
    } else if lower.contains("em_earth") {
        School::Earth
    } else if lower.contains("em_air") {
        School::Air
    } else if lower.contains("wm_") || lower.contains("white") {
        School::White
    } else if lower.contains("bm_") || lower.contains("black") {
        School::Black
    } else if lower.contains("mm_") || lower.contains("mental") {
        School::Mental
    } else {
        School::Unknown
    }
}

/// The line's own word in the handle (`FireBurst` of `ui_spell_EM_Fire_FireBurst`).
fn line_name(handle: &str) -> &str {
    handle.rsplit('_').next().unwrap_or(handle)
}

/// The cue a cast of this spell line begins with (`DrwSound.lua`'s `spell_cast_*` table).
pub fn cast_cue(line_handle: &str) -> &'static str {
    match school_of(line_handle) {
        School::Fire => "spell_cast_fire",
        School::Ice => "spell_cast_ice",
        School::Earth => "spell_cast_earth",
        School::Air => "spell_cast_air",
        School::White => "spell_cast_white",
        School::Black => "spell_cast_black",
        School::Mental => "spell_cast_mental",
        School::Unknown => "spell_cast",
    }
}

/// The line's own hit cue, when the script names one. The table follows the shipped
/// `object_effect_register.lua` `SpellEffect{line=..., hitsound=...}` rows for the common
/// lines; a line that is not listed uses its school's default in [`impact_cue`].
fn named_hit(line: &str) -> Option<&'static str> {
    let line = line.to_ascii_lowercase();
    Some(match line.as_str() {
        "fireburst" => "spell_hit_fireburst",
        "fireball" => "spell_hit_fireball",
        "iceburst" => "spell_hit_iceburst",
        "freeze" | "iceblock" => "spell_hit_freeze",
        "pain" => "spell_hit_pain",
        "areapain" | "painarea" => "spell_hit_painarea",
        "lifetap" => "spell_hit_lifetap",
        "hypnotize" => "spell_hit_hypnotize",
        "healing" | "greaterhealing" => "spell_hit_healing",
        "petrify" | "petryfy" => "spell_hit_petrify",
        "fireshield" => "spell_hit_fireshield",
        "iceshield" => "spell_hit_iceshield",
        "poison" => "spell_hit_poison",
        "weaken" | "weakness" => "spell_hit_weaken",
        "pestilence" | "plague" => "spell_hit_pestilence",
        "inflexibility" => "spell_hit_inflexibility",
        "slowness" => "spell_hit_slowness",
        "remediless" => "spell_hit_remediless",
        "darkbanishing" => "spell_hit_darkbanishing",
        "shock" => "spell_hit_shock",
        "manadrain" => "spell_hit_manadrain",
        "manatap" => "spell_hit_manatap",
        "quickness" => "spell_hit_quickness",
        "flexibility" => "spell_hit_flexibility",
        "strengthen" => "spell_hit_strengthen",
        "guard" | "hallow" => "spell_hit_guard",
        "regenerate" => "spell_hit_regenerate",
        "curedisease" => "spell_hit_curedisease",
        "curepoison" => "spell_hit_curepoison",
        "summongoblin" => "spell_hit_summongoblin",
        "summonskeleton" => "spell_hit_summonskeleton",
        "summondemon" => "spell_hit_summondemon",
        "fog" => "spell_hit_fog",
        "illuminate" => "spell_hit_illuminate",
        "death" => "spell_hit_death",
        "rainoffire" => "spell_hit_rainoffire",
        "blizzard" => "spell_hit_blizzard",
        "mutation" => "spell_hit_mutation",
        "vodoo" | "voodoo" => "spell_hit_vodoo",
        "spanghost" => "spell_hit_spanghost",
        "decay" => "spell_hit_decay",
        "deathtouch" => "spell_hit_death",
        _ => return None,
    })
}

/// The cue a resolved spell line plays at its target.
pub fn impact_cue(line_handle: &str) -> &'static str {
    if let Some(hit) = named_hit(line_name(line_handle)) {
        return hit;
    }
    match school_of(line_handle) {
        School::Fire => "spell_hit",
        School::Ice => "spell_hit_freeze",
        School::Earth => "spell_hit_petrify",
        School::Air => "spell_hit_elektro",
        School::White => "spell_hit_healing",
        School::Black => "spell_hit_default_black",
        School::Mental => "spell_hit_hypnotize",
        School::Unknown => "spell_hit",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_school_picks_the_cast_cue_and_the_line_the_hit_cue() {
        assert_eq!(cast_cue("ui_spell_EM_Fire_FireBurst"), "spell_cast_fire");
        assert_eq!(cast_cue("ui_spell_EM_Ice_Freeze"), "spell_cast_ice");
        assert_eq!(cast_cue("ui_spell_BM_Death_Pain"), "spell_cast_black");
        assert_eq!(cast_cue("ui_spell_WM_Life_Healing"), "spell_cast_white");
        assert_eq!(
            cast_cue("ui_spell_MM_Offensive_Hypnotize"),
            "spell_cast_mental"
        );
        assert_eq!(
            impact_cue("ui_spell_EM_Fire_FireBurst"),
            "spell_hit_fireburst"
        );
        assert_eq!(
            impact_cue("ui_spell_EM_Fire_FireBall"),
            "spell_hit_fireball"
        );
        assert_eq!(impact_cue("ui_spell_BM_Death_Pain"), "spell_hit_pain");
        assert_eq!(
            impact_cue("ui_spell_BM_Death_AreaPain"),
            "spell_hit_painarea"
        );
        // A line the table does not name falls back to its school.
        assert_eq!(
            impact_cue("ui_spell_BM_Death_UnknownLine"),
            "spell_hit_default_black"
        );
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Varied sounds (ours, `docs/spec/SOUND-01.md` SOUND-01-47..-52): steps by ground, layers for a
//! falling and a burning house, cries for the animals the script leaves silent, calls of the bird
//! flocks, a slight pitch change of short repeating noises, and the pick of the fight track.
//!
//! The original has none of this except the fight track's random pick; each rule names what it
//! does instead. Everything here only decides what is heard: the choices come from generators of
//! this module's callers, never the sim's. The recordings (`sound/of_*.wav`) are an optional pack
//! (`tools/sounds`): a cue lists only the files the mount holds, and without any the shipped cue
//! plays.

use crate::combat::{CueDef, CueTable, Voice};
use crate::footsteps::footstep_cue;
use crate::music::SplitMix;
use sf_audio::stream::Pick;
use sf_audio::StreamLibrary;
pub use sf_map::ground::Ground;

/// The ground's name in the pack's file names; `None` keeps the shipped step, which is the sound of
/// bare soil.
fn step_stem(ground: Ground) -> Option<&'static str> {
    Some(match ground {
        Ground::Grass => "grass",
        Ground::Snow => "snow",
        Ground::Sand => "sand",
        Ground::Gravel => "gravel",
        Ground::Stone => "stone",
        Ground::Earth | Ground::Mud => return None,
    })
}

const STEP_GROUNDS: [&str; 5] = ["grass", "snow", "sand", "gravel", "stone"];
/// Recordings per ground in the pack.
const STEPS_PER_GROUND: u32 = 8;

/// The script's cue of a falling house (`object_effect_register.lua`, `Destroy`).
pub const HOUSE_FALLS: &str = "object_house_destroy";
/// The script's loop at a burning house (`BuildingFireSound`).
pub const HOUSE_BURNS: &str = "object_house_burn";
/// The layers of a falling house, `(seconds after the fall begins, cue)` (SOUND-01-49).
pub const COLLAPSE_LAYERS: [(f32, &str); 3] = [
    (0.0, "of_collapse_crush"),
    (0.1, "of_collapse_wood"),
    (0.6, "of_collapse_stone"),
];
/// The now-and-then layer over a burning house's loop.
pub const FIRE_LAYER: &str = "of_fire_layer";

/// The call of a bird flock over a map of this landscape category (SOUND-01-51); `None` where the
/// data has no birds (lava, ice caves).
pub fn bird_call_cue(category: &str) -> Option<&'static str> {
    Some(match category {
        "grass" => "of_flock_grass",
        "desert" => "of_flock_desert",
        "snow" => "of_flock_snow",
        "stone" => "of_flock_stone",
        "swamp" => "of_flock_swamp",
        _ => return None,
    })
}

/// Put this module's cues into the script's table. `present` answers whether the mount holds a
/// sample; a cue without a file is left out. Volumes and fall-offs are those of the script cue a
/// sound replaces or joins.
pub fn add_cues(table: &mut CueTable, present: &dyn Fn(&str) -> bool) {
    let mut add = |name: String, base: &str, volume: f32, atmo: bool, files: Vec<String>| {
        let Some(base) = table.get(base).cloned() else {
            return;
        };
        let files: Vec<String> = files.into_iter().filter(|f| present(f)).collect();
        if !files.is_empty() {
            let volume = base.volume * volume;
            table.insert(
                &name,
                CueDef {
                    files,
                    volume,
                    atmo,
                    ..base
                },
            );
        }
    };
    let numbered =
        |stem: &str, n: u32| -> Vec<String> { (1..=n).map(|i| format!("{stem}_{i:02}")).collect() };
    for ground in STEP_GROUNDS {
        let files = numbered(&format!("of_step_{ground}"), STEPS_PER_GROUND);
        for base in ["step_normal", "walk"] {
            add(
                format!("of_{base}_{ground}"),
                base,
                1.0,
                false,
                files.clone(),
            );
        }
    }
    let house = HOUSE_FALLS;
    // The two shipped samples no script cue plays; the fall's own file stays the loudest.
    let crush = vec!["landscape_crush_building".to_string()];
    add("of_collapse_crush".into(), house, 0.6, false, crush);
    let mut wood = numbered("of_collapse_wood", 3);
    wood.push("landscape_tree_fall".to_string());
    add("of_collapse_wood".into(), house, 0.7, false, wood);
    let stone = numbered("of_collapse_stone", 4);
    add("of_collapse_stone".into(), house, 0.8, false, stone);
    let mut fire = numbered("of_fire_crackle", 4);
    fire.extend(["destroy_house_burn_01", "destroy_house_burn_03"].map(str::to_string));
    // At full volume (0.8 of the loop's cue x 1.25): short, 3 dB over the loop, under the fall.
    add(FIRE_LAYER.into(), HOUSE_BURNS, 1.25, false, fire);
    for (cue, n) in [
        ("of_rabbit_hit", 3),
        ("of_rabbit_die", 2),
        ("of_deer_hit", 3),
        ("of_moose_hit", 2),
    ] {
        let files = numbered(cue, n);
        add(cue.into(), "battle_npc_deer_die", 0.8, false, files);
    }
    for (category, n) in [
        ("grass", 11),
        ("desert", 10),
        ("snow", 9),
        ("stone", 10),
        ("swamp", 10),
    ] {
        let files = numbered(&format!("atmo_{category}_one_bird"), n);
        // On the ambience volume, with a battle cry's reach: a flock is 11 to 17 units up.
        let name = format!("of_flock_{category}");
        add(name, "battle_npc_deer_die", 0.5, true, files);
    }
}

/// The cue of a footstep (SOUND-01-8, SOUND-01-47): the walker's own, or with `ground` (varied
/// sounds on, the walker on dry land) that ground's when the walker's is the plain shoe step.
/// `None` for a walker whose library gives its walk no sound.
pub fn step_cue(
    table: &CueTable,
    model_name: &str,
    avatar: bool,
    ground: Option<Ground>,
) -> Option<String> {
    let own = footstep_cue(model_name, avatar)?;
    let by_ground = ground
        .and_then(step_stem)
        .filter(|_| matches!(own, "step_normal" | "walk"))
        .map(|ground| format!("of_{own}_{ground}"))
        .filter(|cue| table.get(cue).is_some());
    Some(by_ground.unwrap_or_else(|| own.to_string()))
}

/// The cry of an animal the script gives only silence (SOUND-01-50).
pub fn animal_cue(model_name: &str, voice: Voice) -> Option<&'static str> {
    let animal = model_name.strip_prefix("figure_animal_")?;
    let animal = animal.split(['_', '+']).next()?;
    Some(match (animal, voice) {
        ("rabbit", Voice::Scream) => "of_rabbit_hit",
        ("rabbit", Voice::Die) => "of_rabbit_die",
        ("deer", Voice::Scream) => "of_deer_hit",
        ("moose", Voice::Scream) => "of_moose_hit",
        _ => return None,
    })
}

/// How far a cue's pitch may differ from the recording's, as a share of it (SOUND-01-48): the
/// short noises that repeat many times a minute. Voices, music, UI samples and spells keep theirs
/// (0), and so do the two cues whose sample is an animal's voice.
pub fn pitch_spread(cue: &str) -> f32 {
    let noise = [
        "battle_hit_",
        "battle_miss_",
        "work_",
        "step_",
        "of_step_",
        "of_walk_",
    ]
    .iter()
    .any(|p| cue.starts_with(p))
        || matches!(cue, "battle_fire_arrow" | "walk");
    if noise && !matches!(cue, "battle_hit_mouth" | "work_cattlebreeding") {
        0.04
    } else {
        0.0
    }
}

/// The fight track (SOUND-01-52): `SndFindTrackByType`'s random pick among the tracks of the
/// type, made when a fight starts and again when a skirmish grows to a battle, and kept until the
/// fight is over (`SndSystemInit.lua`, `SndSetCombatStatus`).
#[derive(Clone, Debug)]
pub struct FightMusic {
    combat: Vec<(u32, String)>,
    battle: Vec<(u32, String)>,
    /// The track asked for now and whether it is a battle's.
    current: Option<(u32, bool)>,
    last_file: Option<String>,
    picks: SplitMix,
}

impl Default for FightMusic {
    fn default() -> Self {
        FightMusic::from_tracks(Vec::new(), Vec::new(), 0)
    }
}

impl FightMusic {
    pub fn new(library: &StreamLibrary, seed: u64) -> Self {
        let of = |kind: &str| {
            library
                .tracks_of_type(kind)
                .into_iter()
                .filter_map(|id| Some((id, library.track(id)?.file.to_ascii_lowercase())))
                .collect()
        };
        Self::from_tracks(of("Combat"), of("Battle"), seed)
    }

    fn from_tracks(combat: Vec<(u32, String)>, battle: Vec<(u32, String)>, seed: u64) -> Self {
        FightMusic {
            combat,
            battle,
            current: None,
            last_file: None,
            picks: SplitMix(seed),
        }
    }

    /// Follow the combat status: `None` without a fight, else whether it is a battle. With
    /// `no_repeat` (ours) the file heard last is left out while the type has another one: two of
    /// the shipped tracks are the same file.
    pub fn follow(&mut self, fight: Option<bool>, no_repeat: bool) -> Option<u32> {
        let Some(battle) = fight else {
            self.current = None;
            return None;
        };
        // A battle that shrinks keeps its track, as the script does.
        let keep = self.current.is_some_and(|(_, is)| is || !battle);
        if !keep {
            let set = if battle { &self.battle } else { &self.combat };
            let fresh: Vec<&(u32, String)> = set
                .iter()
                .filter(|(_, file)| !no_repeat || Some(file) != self.last_file.as_ref())
                .collect();
            let all: Vec<&(u32, String)> = set.iter().collect();
            let from = if fresh.is_empty() { all } else { fresh };
            let at = self.picks.pick(from.len());
            let picked = from.get(at).map(|(id, file)| (*id, file.clone()));
            if let Some((id, file)) = picked {
                self.current = Some((id, battle));
                self.last_file = Some(file);
            }
        }
        self.track()
    }

    /// The track asked for now.
    pub fn track(&self) -> Option<u32> {
        self.current.map(|(id, _)| id)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const SCRIPT: &str = r#"
local Data = {
    walk = {File = {"step_normal_01"}, Volume=0.9, FallOffMin=15, FallOffMax=200},
    step_normal = {File = {"step_normal_01"}, Volume=0.7, FallOffMin=4, FallOffMax=60},
    object_house_destroy = {File = {"destroy_house_03"}, Volume=0.8, FallOffMin=4, FallOffMax=60},
    object_house_burn = {File = {"destroy_house_burn_02"}, Volume=0.8, FallOffMin=4, FallOffMax=60},
    battle_npc_deer_die = {File = "battle_npc_deer_die", },
}
"#;

    fn table(present: &dyn Fn(&str) -> bool) -> CueTable {
        let mut table = CueTable::from_script(SCRIPT);
        add_cues(&mut table, present);
        table
    }

    #[test]
    fn a_step_takes_the_grounds_recording_with_the_walkers_own_reach() {
        let t = table(&|_| true);
        let cue = |model: &str, avatar, ground| step_cue(&t, model, avatar, ground);
        let snow = cue("figure_human_militia", false, Some(Ground::Snow)).unwrap();
        assert_eq!(snow, "of_step_normal_snow");
        assert_eq!(t.get(&snow).unwrap().falloff_max, 60.0);
        let hero = cue("figure_hero_male", true, Some(Ground::Stone)).unwrap();
        assert_eq!(hero, "of_walk_stone");
        assert_eq!(t.get(&hero).unwrap().falloff_max, 200.0);
        // Bare soil, water and the switch off (no ground), and a heavy walker keep the script's.
        let earth = cue("figure_human_militia", false, Some(Ground::Earth));
        assert_eq!(earth.as_deref(), Some("step_normal"));
        let mud = cue("figure_human_militia", false, Some(Ground::Mud));
        assert_eq!(mud.as_deref(), Some("step_normal"));
        assert_eq!(
            cue("figure_human_militia", false, None).as_deref(),
            Some("step_normal")
        );
        let golem = cue("figure_npc_golem", false, Some(Ground::Snow));
        assert_eq!(golem.as_deref(), Some("step_titan"));
        assert_eq!(
            cue("figure_animal_rabbit", false, Some(Ground::Snow)),
            None,
            "a silent walker stays silent"
        );
    }

    #[test]
    fn without_the_pack_only_the_shipped_layers_are_there() {
        let t = table(&|file| !file.starts_with("of_"));
        let step = step_cue(&t, "figure_human_militia", false, Some(Ground::Snow));
        assert_eq!(step.as_deref(), Some("step_normal"));
        assert!(t.get("of_collapse_stone").is_none());
        assert!(t.get("of_rabbit_die").is_none());
        assert_eq!(
            t.get("of_collapse_wood").unwrap().files,
            ["landscape_tree_fall"]
        );
        assert_eq!(t.get(FIRE_LAYER).unwrap().files.len(), 2);
        let flock = t.get(bird_call_cue("grass").unwrap()).unwrap();
        assert!(flock.atmo, "on the ambience volume");
        assert!(bird_call_cue("lava").is_none());
    }

    #[test]
    fn only_short_repeating_noises_change_their_pitch() {
        for cue in [
            "battle_hit_1hsword",
            "battle_fire_arrow",
            "walk",
            "of_walk_snow",
            "work_build",
        ] {
            assert!(pitch_spread(cue) > 0.0, "{cue}");
        }
        for cue in [
            "battle_hero_m_scream",
            "battle_npc_deer_die",
            "battle_hit_mouth",
            "work_cattlebreeding",
            "of_deer_hit",
            "of_flock_grass",
            "spell_cast_fire",
            "ui_default_click.wav",
            "object_house_burn",
        ] {
            assert_eq!(pitch_spread(cue), 0.0, "{cue}");
        }
    }

    fn fights(seed: u64) -> FightMusic {
        let track = |id: u32, file: &str| (id, file.to_string());
        FightMusic::from_tracks(
            vec![track(18, "combat_music2.mp3"), track(81, "a.mp3")],
            vec![track(82, "combat_music2.mp3"), track(17, "b.mp3")],
            seed,
        )
    }

    #[test]
    fn the_fight_track_is_kept_until_the_fight_ends_or_grows() {
        let mut seen = std::collections::BTreeSet::new();
        for seed in 0..32 {
            let mut m = fights(seed);
            let combat = m.follow(Some(false), false).unwrap();
            seen.insert(combat);
            assert_eq!(m.follow(Some(false), false), Some(combat));
            let battle = m.follow(Some(true), false).unwrap();
            assert!([82, 17].contains(&battle));
            assert_eq!(m.follow(Some(false), false), Some(battle), "kept");
            assert_eq!(m.follow(None, false), None);
            assert_eq!(m.track(), None);
        }
        assert_eq!(seen.len(), 2, "every track of the type comes up");
    }

    #[test]
    fn with_varied_sounds_two_fights_never_start_with_one_file() {
        let mut m = fights(7);
        let mut last = m.follow(Some(false), true).unwrap();
        for _ in 0..20 {
            m.follow(None, true);
            let next = m.follow(Some(false), true).unwrap();
            assert_ne!(next, last);
            last = next;
        }
        // The same file under another number counts as a repeat.
        m.follow(None, true);
        if last == 18 {
            m.follow(Some(false), true);
            m.follow(None, true);
        }
        assert_eq!(m.follow(Some(false), true), Some(18));
        assert_eq!(m.follow(Some(true), true), Some(17));
        assert_eq!(FightMusic::default().follow(Some(true), true), None);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Fighting sounds: which cue plays for a swing, a hit, a miss, a hurt figure and a death
//! (`docs/spec/SOUND-01.md`).
//!
//! The cue tables are the shipped script's own: `script\DrwSound.lua` lists every `battle_*` cue
//! with its files, `Volume`, `FallOffMin` and `FallOffMax`, and its `BattleData` table maps a
//! weapon type to the cue a hit or a miss plays (exact). [`CueTable::from_script`] reads the
//! cues out of that text, so the files are the data's, not ours. Which of a cue's files plays is
//! the script's own pick: `SndPlayDrw` takes `random(getn(File))` of the list (SOUND-01-1), a
//! uniform draw over the expanded entries, so the repeat factors weight the files and a
//! `dummy_silence` entry is a swing without a shout. What is **draft**: the figure's voice set
//! (`battle_npc_<x>`, `battle_race_<r>`, `battle_hero_m`) is read from the model's mesh name,
//! because the table that binds an animation set to its three cues is compiled Lua
//! (`object\object_figure_init.lua`); the naming is regular enough to follow (SOUND-01-3).

use crate::system::SoundSystem;
use crate::VoiceId;
use sf_audio::spatial::CueSpatial;
use sf_audio::{CueKind, Vec3};
use sf_core::error::R;
use std::collections::BTreeMap;

/// One logical cue of the script.
#[derive(Clone, Debug, PartialEq)]
pub struct CueDef {
    /// The sample stems, with `"name1-3"` ranges and repeat factors expanded.
    pub files: Vec<String>,
    pub volume: f32,
    pub falloff_min: f32,
    pub falloff_max: f32,
    /// The cue's `Atmo` field: 1 means it sounds on the ambience channel scale (`VolumeAtmo`),
    /// 0/absent on the effects one (`CAppSound::PlayDrw` -> `CreateSample3D(path, atmo)`,
    /// `0x005BE530`; `SOUND-01-32`).
    pub atmo: bool,
    /// The cue's `Length` in seconds, 0 without one: how long a play keeps farther plays of the
    /// same file away (`SOUND-01-31`), not the recording's own length.
    pub length: f32,
}

/// The cues of `DrwSound.lua` (battle, spell, work, footstep and object cues alike).
#[derive(Clone, Debug, Default)]
pub struct CueTable {
    cues: BTreeMap<String, CueDef>,
}

impl CueTable {
    /// Read every cue of the script's `local Data = { ... }` table (not just `battle_*`):
    /// battle, spell, work, footstep and object/ambience cues all live there.
    pub fn from_script(text: &str) -> Self {
        let mut cues = BTreeMap::new();
        let Some(at) = text.find("local Data") else {
            return CueTable { cues };
        };
        let Some(open) = text.get(at..).and_then(|t| t.find('{')).map(|i| at + i) else {
            return CueTable { cues };
        };
        let Some(body) = text.get(open + 1..).and_then(balanced) else {
            return CueTable { cues };
        };
        // Only top-level entries: the cue bodies themselves contain `File = { ... }`.
        let mut at = 0usize;
        while at < body.len() {
            let Some(rel) = body
                .get(at..)
                .and_then(|t| t.find(|c: char| c.is_ascii_alphabetic() || c == '_'))
            else {
                break;
            };
            let start = at + rel;
            if commented(body, start) {
                at = start + 1;
                continue;
            }
            let Some(name) = text_name(body, start) else {
                at = start + 1;
                continue;
            };
            let after = start + name.len();
            let gap = body
                .get(after..)
                .map_or(0, |t| t.len() - t.trim_start().len());
            let eq = after + gap;
            if body.as_bytes().get(eq) != Some(&b'=') {
                at = after;
                continue;
            }
            let rest = body.get(eq + 1..).unwrap_or_default();
            let gap = rest.len() - rest.trim_start().len();
            let open = eq + 1 + gap;
            if body.as_bytes().get(open) != Some(&b'{') {
                at = eq + 1;
                continue;
            }
            let Some(inner) = body.get(open + 1..) else {
                break;
            };
            let Some(cue_body) = balanced(inner) else {
                break;
            };
            if let Some(def) = parse_cue(cue_body) {
                cues.insert(name.to_ascii_lowercase(), def);
            }
            at = open + 1 + cue_body.len() + 1;
        }
        CueTable { cues }
    }

    /// A cue by name.
    pub fn get(&self, name: &str) -> Option<&CueDef> {
        self.cues.get(&name.to_ascii_lowercase())
    }

    /// Put a cue of ours beside the script's (`crate::variety`).
    pub fn insert(&mut self, name: &str, def: CueDef) {
        self.cues.insert(name.to_ascii_lowercase(), def);
    }

    /// Every cue in name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &CueDef)> {
        self.cues.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn len(&self) -> usize {
        self.cues.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cues.is_empty()
    }
}

/// Whether the position starts inside a `--` comment line.
fn commented(text: &str, at: usize) -> bool {
    let line_start = text
        .get(..at)
        .and_then(|t| t.rfind('\n'))
        .map_or(0, |i| i + 1);
    text.get(line_start..at)
        .is_some_and(|prefix| prefix.contains("--"))
}

/// The identifier at `at` in `text`, if one starts there.
fn text_name(text: &str, at: usize) -> Option<&str> {
    let bytes = text.as_bytes();
    let first = *bytes.get(at)?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let mut end = at;
    while bytes
        .get(end)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
    {
        end += 1;
    }
    text.get(at..end)
}

/// The text of a `{ ... }` body up to its closing brace (the opening one already consumed).
fn balanced(text: &str) -> Option<&str> {
    let mut depth = 1u32;
    for (i, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return text.get(..i);
                }
            }
            _ => {}
        }
    }
    None
}

fn number_after(body: &str, key: &str) -> Option<f32> {
    let at = body.find(key)?;
    let rest = body.get(at + key.len()..)?.trim_start().strip_prefix('=')?;
    let rest = rest.trim_start();
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .unwrap_or(rest.len());
    rest.get(..end)?.parse().ok()
}

fn parse_cue(body: &str) -> Option<CueDef> {
    let at = body.find("File")?;
    let rest = body
        .get(at + 4..)?
        .trim_start()
        .strip_prefix('=')?
        .trim_start();
    // Items: quoted strings, and numbers that set the repeat factor of those after them.
    let list = match rest.strip_prefix('{') {
        Some(inner) => balanced(inner)?,
        None => rest.split(',').next()?,
    };
    let mut files = Vec::new();
    let mut factor = 1usize;
    let mut chars = list.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '"' {
            let close = list.get(i + 1..)?.find('"')? + i + 1;
            let item = list.get(i + 1..close)?;
            while chars.peek().is_some_and(|(j, _)| *j <= close) {
                chars.next();
            }
            // Some entries list two stems in one string ("a, b").
            for stem in item.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                for name in expand_range(stem) {
                    for _ in 0..factor {
                        files.push(name.clone());
                    }
                }
            }
        } else if c.is_ascii_digit() {
            let rest = list.get(i..)?;
            let end = rest
                .find(|ch: char| !ch.is_ascii_digit())
                .unwrap_or(rest.len());
            factor = rest.get(..end)?.parse().unwrap_or(1).clamp(1, 16);
            while chars.peek().is_some_and(|(j, _)| *j < i + end) {
                chars.next();
            }
        }
    }
    if files.is_empty() {
        return None;
    }
    Some(CueDef {
        files,
        volume: number_after(body, "Volume").unwrap_or(1.0),
        falloff_min: number_after(body, "FallOffMin").unwrap_or(15.0),
        falloff_max: number_after(body, "FallOffMax").unwrap_or(100.0),
        atmo: number_after(body, "Atmo").unwrap_or(0.0) != 0.0,
        length: number_after(body, "Length").unwrap_or(0.0),
    })
}

/// `"name1-3"` means `name1`, `name2`, `name3` (the script's own rule).
fn expand_range(stem: &str) -> Vec<String> {
    let digits = |s: &str| s.chars().rev().take_while(char::is_ascii_digit).count();
    if let Some((left, right)) = stem.rsplit_once('-') {
        if right.chars().all(|c| c.is_ascii_digit()) && !right.is_empty() {
            let n = digits(left);
            if n > 0 {
                let (base, from) = left.split_at(left.len() - n);
                if let (Ok(a), Ok(b)) = (from.parse::<u32>(), right.parse::<u32>()) {
                    if a <= b && b - a < 32 {
                        return (a..=b).map(|k| format!("{base}{k}")).collect();
                    }
                }
            }
        }
    }
    vec![stem.to_string()]
}

/// The script's drawing weapon type of a database weapon type: the `kDrwWt*` value the engine
/// registers (`DrwSound.lua:865-901`; the numbers are the engine's own, `0x007CADD3..0x007CB017`,
/// `0x007D5A6E..0x007D5CB2`). The database id **is** the `kDrwWt` value, so `1` Default … `19`
/// 1HClaw, and the add-on's two extra types: `20` Mouth, `21` Throw.
fn weapon_name(db_type: u16) -> Option<&'static str> {
    Some(match db_type {
        1 => "Default",
        2 => "Hand",
        3 => "1HDagger",
        4 => "1HSword",
        5 => "1HAxe",
        6 => "1HMaceSpiky",
        7 => "1HHammer",
        8 => "1HStaff",
        9 => "2HSword",
        10 => "2HAxe",
        11 => "2HMace",
        12 => "2HHammer",
        13 => "2HStaff",
        14 => "2HSpear",
        15 => "2HHalberd",
        16 => "2HBow",
        17 => "2HCrossbow",
        18 => "1HMaceBlunt",
        19 => "1HClaw",
        20 => "Mouth",
        21 => "Throw",
        _ => return None,
    })
}

/// The hunter's bow shot (`battle_fire_arrow`). `object/object_figure_init.lua` gives the
/// `kGdJobHunterHitTarget` animation rows the clip (`attackbow1`, `attackcrossbow2`, ...) **and**
/// `sound = "battle_fire_arrow"` (readable source at `object/object_figure_init.lua:395, 522,
/// 1135, 1268, 1380`), so the cue plays at the hunter when the shot's clip begins. A figure that
/// merely carries a bow (job 71/74) plays the weapon's own voice, not this cue (`COMBAT-01` 351:
/// the hunter's job 128 deals its damage at once, with no arrow).
pub const ARROW_SHOT_CUE: &str = "battle_fire_arrow";

/// The cue of a hunter's shot ([`ARROW_SHOT_CUE`]).
pub const fn arrow_shot_cue() -> &'static str {
    ARROW_SHOT_CUE
}

/// The cue a **hit** with this weapon type plays at the target (`BattleData.hits`, `DrwSound.lua`).
/// `None` for a weapon type the table does not register (Throw, or anything the data never names):
/// the engine's sound library then has no entry and nothing plays.
pub fn hit_cue(db_type: u16) -> Option<&'static str> {
    Some(match weapon_name(db_type)? {
        "Default" | "Hand" => "battle_hit_fist",
        "1HDagger" => "battle_hit_1hdagger",
        "1HSword" => "battle_hit_1hsword",
        "1HAxe" => "battle_hit_1haxe",
        "1HMaceSpiky" => "battle_hit_1hmacespiky",
        "1HMaceBlunt" => "battle_hit_1hmaceblunt",
        "1HHammer" => "battle_hit_1hhammer",
        "1HStaff" => "battle_hit_1hstaff",
        "2HSword" => "battle_hit_2hsword",
        "2HAxe" => "battle_hit_2haxe",
        "2HMace" => "battle_hit_2hmace",
        "2HHammer" => "battle_hit_2hhammer",
        "2HStaff" => "battle_hit_2hstaff",
        "2HSpear" => "battle_hit_2hspear",
        "2HHalberd" => "battle_hit_2hhalberd",
        "2HBow" => "battle_hit_2hbow",
        "2HCrossbow" => "battle_hit_2hcrossbow",
        "1HClaw" => "battle_hit_claw",
        // `kDrwWtMouth` is the bite/teeth "weapon" (a mouth attack on the throw's table).
        "Mouth" => "battle_hit_mouth",
        _ => return None,
    })
}

/// The cue a **miss** with this weapon type plays at the attacker (`BattleData.misses`). The
/// shipped table registers fewer types than `hits`: the claw has no miss entry and the mouth's
/// miss names the *hit* sound (`DrwSound.lua`), so `None` covers a type with no entry.
pub fn miss_cue(db_type: u16) -> Option<&'static str> {
    Some(match weapon_name(db_type)? {
        "Default" | "Hand" => "battle_miss_fist",
        "1HDagger" | "1HSword" | "1HAxe" | "2HSword" | "2HAxe" | "2HHalberd" => "battle_miss_sword",
        "1HMaceSpiky" | "1HMaceBlunt" | "1HHammer" | "2HMace" | "2HHammer" => "battle_miss_hammer",
        "1HStaff" | "2HStaff" | "2HSpear" | "2HBow" => "battle_miss_staff",
        "2HCrossbow" => "battle_miss_bow",
        // The shipped quirk: the mouth's miss list names the hit sound, not a miss.
        "Mouth" => "battle_hit_mouth",
        // `1HClaw` (19) and `Throw` (21) have no miss entry.
        _ => return None,
    })
}

/// Which of a figure's three voice cues.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voice {
    /// The war cry of a swing.
    Attack,
    /// The cry of being hit.
    Scream,
    /// The death cry.
    Die,
}

impl Voice {
    fn suffix(self) -> &'static str {
        match self {
            Voice::Attack => "attack",
            Voice::Scream => "scream",
            Voice::Die => "die",
        }
    }
}

/// The cue names a figure's voice may have, in order of preference, from the mesh name of its
/// model (`figure_npc_skerg`, `figure_darkelf_havoc_warm`, `figure_hero_male_...`). Draft: see
/// the module docs.
pub fn voice_cues(model_name: &str, voice: Voice) -> Vec<String> {
    let stem = model_name.split('+').next().unwrap_or(model_name);
    let mut parts = stem.strip_prefix("figure_").unwrap_or(stem).split('_');
    let (first, second) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let v = voice.suffix();
    let mut out = Vec::new();
    match first {
        "hero" => {
            let sex = if second == "female" { "f" } else { "m" };
            out.push(format!("battle_hero_{sex}_{v}"));
        }
        "npc" | "boss" | "animal" => {
            // Two animal libraries name another animal's cues (`object_figure_init.lua`): the
            // buffalo the cattle's, the moose's death the deer's (SOUND-01-50).
            match (second, voice) {
                ("buffalo", Voice::Scream | Voice::Die) => {
                    out.push(format!("battle_npc_cattle_{v}"));
                }
                ("moose", Voice::Die) => out.push(format!("battle_npc_deer_{v}")),
                _ => {}
            }
            out.push(format!("battle_npc_{second}_{v}"));
            // The animals' cue names drop the habitat word of the mesh (`swine_clean`).
            if second == "swine" {
                out.push(format!("battle_npc_wildboar_{v}"));
            }
        }
        "human" | "orc" | "elf" | "darkelf" | "troll" | "dwarf" => {
            if stem.contains("swarm") {
                out.push(format!("battle_{first}_swarm_{v}"));
            }
            out.push(format!("battle_race_{first}_{v}"));
        }
        "titan" => out.push(format!("battle_titan_{second}_{v}")),
        _ => {}
    }
    out
}

impl SoundSystem {
    /// One entry of a cue's file list: the script's own pick, `random(getn(File))` in
    /// `SndPlayDrw` (`script\SndSystemInit.lua`: `sample_name[random(getn(sample_name))]`, its
    /// `random` seeded from the clock at init) - a uniform draw over the expanded list, so a
    /// repeated stem (the `File = {"a", 2, "b"}` factor) is twice as likely and a
    /// `dummy_silence` entry is picked as often as it is listed. Presentation only: a seeded
    /// stream of its own, so a scenario replays its cues and the sim's RNG is never read.
    pub fn pick_file(&mut self, len: usize) -> usize {
        use sf_audio::stream::Pick;
        self.picks.pick(len)
    }

    /// Play a cue of the script's `DrwSound.lua` table at a world position. The file is the
    /// script's own pick, `SndPlayDrw`'s `random(getn(File))` (SOUND-01-1): one entry of the
    /// cue's list drawn at random, repeat factors and `dummy_silence` entries included, so a
    /// silent entry is a silent play. A stem the install does not ship (the script names a few
    /// it lacks) is skipped for the next one. The cue's own `Atmo` field picks the ambience
    /// channel scale (`0x005BE530`).
    pub fn play_script_cue(
        &mut self,
        table: &CueTable,
        cue: &str,
        position: Vec3,
        looped: bool,
    ) -> R<Option<VoiceId>> {
        let Some(def) = table.get(cue) else {
            return Ok(None);
        };
        if def.volume <= 0.0 || def.files.is_empty() {
            return Ok(None);
        }
        let spatial = CueSpatial::new(def.volume, def.falloff_min, def.falloff_max)?;
        let n = def.files.len();
        let first = self.pick_file(n);
        // Ours (SOUND-01-48): a slight pitch change, drawn once per play from its own stream.
        let spread = crate::variety::pitch_spread(cue);
        let pitch = if self.varied && !looped && spread > 0.0 {
            use sf_audio::stream::Pick;
            1.0 + spread * (self.pitches.pick(2001) as f32 / 1000.0 - 1.0)
        } else {
            1.0
        };
        let mut last = None;
        for step in 0..n {
            let Some(file) = def.files.get((first + step) % n) else {
                continue;
            };
            if file.contains("silence") {
                return Ok(None);
            }
            let played = self
                .world_request(CueKind::Sample, file, position, spatial, looped, def.atmo)
                .and_then(|mut request| {
                    request.pitch = pitch;
                    request.lock_seconds = def.length;
                    if looped {
                        // Ours: a bed is one looping voice for the cue, where the engine plays the
                        // file again and again; moving it must not wait for its own lock.
                        request.sound_key = None;
                    }
                    self.play_clip(request)
                });
            match played {
                Ok(voice) => return Ok(Some(voice)),
                Err(e) => last = Some(e),
            }
        }
        last.map_or(Ok(None), Err)
    }

    /// Play a `battle_*` cue of `table` at a world position (the file is the script's own random
    /// pick, [`SoundSystem::play_script_cue`]).
    pub fn play_battle(
        &mut self,
        table: &CueTable,
        cue: &str,
        position: Vec3,
    ) -> R<Option<VoiceId>> {
        self.play_script_cue(table, cue, position, false)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const SCRIPT: &str = r#"
local Data = {
	battle_npc_goblin_scream = {File = {"battle_npc_goblin_hit_01", "battle_npc_goblin_hit_02"}, Volume=1, FallOffMin=15, FallOffMax=90},
	battle_npc_goblin_die = {File = "battle_npc_goblin_die", },
	-- battle_npc_screamer_scream = {File = {"nope"}},
	battle_hit_1hsword =
	{
	File = {"battle_hit_1hsword_01", 2, "battle_hit_1haxe_1-2"},
	Volume=0.5,
	FallOffMin=10,
	FallOffMax=80,
	},
	water = {File = "water", Volume=0.6, FallOffMin=2, FallOffMax=25, Length = 3.0, Atmo=1},
	lava = {File = "lava", Atmo = 0},
}
"#;

    #[test]
    fn the_script_cues_are_read_with_their_files_and_spatial_data() {
        let t = CueTable::from_script(SCRIPT);
        let c = t.get("battle_npc_goblin_scream").unwrap();
        assert_eq!(c.files.len(), 2);
        assert_eq!((c.volume, c.falloff_min, c.falloff_max), (1.0, 15.0, 90.0));
        let d = t.get("battle_npc_goblin_die").unwrap();
        assert_eq!(d.files, ["battle_npc_goblin_die"]);
        assert_eq!(d.falloff_max, 100.0);
        assert!(t.get("battle_npc_screamer_scream").is_none());
        let s = t.get("battle_hit_1hsword").unwrap();
        // The factor 2 repeats the files after it; the range expands.
        assert_eq!(
            s.files,
            [
                "battle_hit_1hsword_01",
                "battle_hit_1haxe_1",
                "battle_hit_1haxe_1",
                "battle_hit_1haxe_2",
                "battle_hit_1haxe_2"
            ]
        );
        assert_eq!(s.volume, 0.5);
        // The `Atmo` flag: 1 on the ambience scale, absent or 0 on the effects one.
        assert!(t.get("water").unwrap().atmo);
        assert!(!t.get("lava").unwrap().atmo);
        assert!(!t.get("battle_hit_1hsword").unwrap().atmo);
    }

    #[test]
    fn weapons_map_to_the_battle_data_cues() {
        assert_eq!(hit_cue(4), Some("battle_hit_1hsword"));
        assert_eq!(hit_cue(2), Some("battle_hit_fist"));
        assert_eq!(miss_cue(4), Some("battle_miss_sword"));
        assert_eq!(miss_cue(7), Some("battle_miss_hammer"));
        // The add-on types (19..21): the claw, the mouth, and the throw with no entry.
        assert_eq!(hit_cue(19), Some("battle_hit_claw"));
        assert_eq!(miss_cue(19), None, "the table registers no claw miss");
        assert_eq!(hit_cue(20), Some("battle_hit_mouth"));
        assert_eq!(miss_cue(20), Some("battle_hit_mouth"), "the shipped quirk");
        assert_eq!(hit_cue(21), None, "Throw is not in the table");
        assert_eq!(miss_cue(21), None);
        assert_eq!(hit_cue(0), None);
        assert_eq!(hit_cue(99), None);
    }

    #[test]
    fn a_voice_follows_the_model_name() {
        assert_eq!(
            voice_cues("figure_npc_skerg", Voice::Scream),
            ["battle_npc_skerg_scream"]
        );
        assert_eq!(
            voice_cues("figure_darkelf_havoc_warm", Voice::Die),
            ["battle_race_darkelf_die"]
        );
        assert_eq!(
            voice_cues(
                "figure_hero_male_chest_naked+figure_hero_male_head",
                Voice::Attack
            ),
            ["battle_hero_m_attack"]
        );
        // The buffalo and the moose use another animal's cues first (SOUND-01-50).
        assert_eq!(
            voice_cues("figure_animal_buffalo_normal", Voice::Scream)[0],
            "battle_npc_cattle_scream"
        );
        assert_eq!(
            voice_cues("figure_animal_moose_normal", Voice::Die)[0],
            "battle_npc_deer_die"
        );
    }

    #[test]
    fn the_shipped_script_has_the_cues_the_fight_needs() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            return;
        };
        let path = std::path::Path::new(&root)
            .join("script")
            .join("DrwSound.lua");
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let t = CueTable::from_script(&text);
        for need in [
            "battle_hit_1hsword",
            "battle_hit_fist",
            "battle_miss_sword",
            "battle_hero_m_scream",
            "battle_npc_giantbeetle_scream",
            "battle_npc_giantbeetle_die",
        ] {
            assert!(t.get(need).is_some(), "{need}");
        }
        assert!(t.len() > 150);
    }

    /// The `hits`/`misses` rows of the script's `BattleData` table (`DrwSound.lua`), as
    /// `(kDrwWt name, cue)`.
    fn battle_data(text: &str, table: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let Some(start) = text.find(&format!("{table} =")) else {
            return out;
        };
        let Some(open) = text
            .get(start..)
            .and_then(|t| t.find('{'))
            .map(|i| start + i)
        else {
            return out;
        };
        let Some(inner) = text.get(open + 1..) else {
            return out;
        };
        let mut depth = 1i32;
        let mut end = inner.len();
        for (i, c) in inner.char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i;
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(body) = inner.get(..end) else {
            return out;
        };
        for line in body.lines() {
            let line = line.trim();
            let Some((name, rest)) = line.split_once('=') else {
                continue;
            };
            let name = name.trim();
            let Some(stem) = name.strip_prefix("kDrwWt") else {
                continue;
            };
            let cue = rest
                .trim()
                .trim_end_matches(',')
                .trim()
                .trim_matches('"')
                .to_string();
            if cue.is_empty() {
                continue;
            }
            out.push((stem.to_string(), cue));
        }
        out
    }

    /// The weapon-type table is the script's own: every `BattleData` row resolves and my table
    /// must not name a cue for a weapon type the shipped text does not register.
    #[test]
    fn the_battle_data_table_is_the_shipped_one() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            return;
        };
        let path = std::path::Path::new(&root)
            .join("script")
            .join("DrwSound.lua");
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        for (table, pick) in [
            ("hits", hit_cue as fn(u16) -> Option<&'static str>),
            ("misses", miss_cue),
        ] {
            let rows = battle_data(&text, table);
            assert!(!rows.is_empty(), "{table}");
            let mut registered: Vec<u16> = Vec::new();
            for (name, cue) in rows {
                let type_id = (1u16..=21)
                    .find(|t| weapon_name(*t) == Some(name.as_str()))
                    .unwrap_or_else(|| panic!("{name} is not a kDrwWt name"));
                assert_eq!(pick(type_id), Some(cue.as_str()), "{table} {name}");
                registered.push(type_id);
            }
            for t in 1..=21u16 {
                if !registered.contains(&t) {
                    assert_eq!(
                        pick(t),
                        None,
                        "type {t} has no shipped {table} row but the table names one"
                    );
                }
            }
        }
    }
}

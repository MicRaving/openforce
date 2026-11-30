// SPDX-License-Identifier: GPL-3.0-or-later
//! The sound coverage report (`docs/spec/SOUND-01.md` SOUND-01-5): every cue the game data
//! names, by family, and whether the install ships a file for it.
//!
//! The population is stated, never guessed:
//!
//! * **Drw cues** - every top-level entry of `script\DrwSound.lua`'s `Data` table, split by the
//!   engine's own name prefix (`battle_`, `spell_`, `work_`, `step_`, `idle_`, `object_`);
//! * **UI samples** - every distinct file `SndAddUiSample` names in `script\SndTracks.lua`;
//! * **Environment stems** - every distinct stem `EnvSoundCol:AttachSound` names in
//!   `script\SndEnvSounds.lua`;
//! * **Music** - every distinct `File` of a `SndAddTrack` row in `script\SndTracks.lua`.
//!
//! A cue with only `dummy_silence` files is counted **silent**, not missing: the data itself
//! asks for silence. A cue whose files are all absent is **missing** and named, so the table can
//! say which sounds the install does not ship (not our bug).

use std::collections::BTreeSet;

use sf_audio::{resolve_cue, BattleSounds, CueKind};
use sf_io::vfs::Vfs;

use crate::ambience;
use crate::combat::CueTable;
use crate::rules::disposition as classify;
use crate::rules::Disposition;

/// The families a player hears.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    /// Weapon hits and misses, the figure voices.
    Combat,
    /// Spell cast and impact.
    Spell,
    /// The economy's work cues.
    Economy,
    /// Footsteps.
    Footsteps,
    /// Idle figure voices.
    Voices,
    /// Object and landscape ambience, the environment collection.
    Ambience,
    /// UI samples (clicks, windows, feedback).
    Ui,
    /// Streaming music.
    Music,
    /// A cue with no family prefix.
    #[default]
    Other,
}

impl Family {
    pub fn label(self) -> &'static str {
        match self {
            Family::Combat => "combat",
            Family::Spell => "spell",
            Family::Economy => "economy",
            Family::Footsteps => "footsteps",
            Family::Voices => "voices",
            Family::Ambience => "ambience",
            Family::Ui => "ui",
            Family::Music => "music",
            Family::Other => "other",
        }
    }
}

/// One family's counts.
#[derive(Clone, Debug, Default)]
pub struct FamilyReport {
    pub family: Family,
    /// Distinct cues (Drw/env/music) or distinct files (UI) in the data.
    pub referenced: usize,
    /// Names with at least one shipped file.
    pub resolved: usize,
    /// Names whose files are all `dummy_silence`.
    pub silent: usize,
    /// Names the install does not ship, with the stems that are absent.
    pub missing: Vec<(String, Vec<String>)>,
    /// Names reachable by a named rule.
    pub wired: usize,
    /// Names explicitly unused, with the reason.
    pub unused: Vec<(String, &'static str)>,
}

impl FamilyReport {
    /// Names that are neither silent nor resolvable.
    pub fn missing_count(&self) -> usize {
        self.missing.len()
    }

    /// Names that can play (resolved, including silent cues counted separately elsewhere).
    pub fn plays(&self) -> usize {
        self.resolved
    }
}

/// The whole table.
#[derive(Clone, Debug, Default)]
pub struct CoverageReport {
    pub families: Vec<FamilyReport>,
}

impl CoverageReport {
    pub fn family(&self, family: Family) -> Option<&FamilyReport> {
        self.families.iter().find(|f| f.family == family)
    }

    pub fn totals(&self) -> (usize, usize, usize, usize, usize) {
        let mut refs = 0;
        let mut resolved = 0;
        let mut missing = 0;
        let mut silent = 0;
        let mut wired = 0;
        for f in &self.families {
            refs += f.referenced;
            resolved += f.resolved;
            missing += f.missing_count();
            silent += f.silent;
            wired += f.wired;
        }
        (refs, resolved, missing, silent, wired)
    }

    /// The table as the spec prints it, one row per family.
    pub fn table(&self) -> String {
        let mut out = String::from("| family | referenced | resolved | missing | silent |\n");
        out.push_str("|---|---|---|---|---|\n");
        for f in &self.families {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                f.family.label(),
                f.referenced,
                f.resolved,
                f.missing_count(),
                f.silent
            ));
        }
        let (refs, resolved, missing, silent, _wired) = self.totals();
        out.push_str(&format!(
            "| **total** | **{refs}** | **{resolved}** | **{missing}** | **{silent}** |\n"
        ));
        out
    }

    /// Every missing name, `family: cue (stems)`.
    pub fn missing_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for f in &self.families {
            for (name, stems) in &f.missing {
                out.push(format!(
                    "{}: {} ({})",
                    f.family.label(),
                    name,
                    stems.join(", ")
                ));
            }
        }
        out
    }
}

/// The family a `DrwSound.lua` cue belongs to.
pub fn family_of(cue: &str) -> Family {
    if cue.starts_with("battle_") {
        Family::Combat
    } else if cue.starts_with("spell_") {
        Family::Spell
    } else if cue.starts_with("work_") {
        Family::Economy
    } else if cue.starts_with("step_") || cue == "walk" {
        Family::Footsteps
    } else if cue.starts_with("idle_") {
        Family::Voices
    } else if cue.starts_with("object_")
        || cue.starts_with("wings")
        || matches!(cue, "water" | "swamp" | "lava")
    {
        Family::Ambience
    } else {
        Family::Other
    }
}

/// Build the report from the three shipped script texts and the mount.
pub fn coverage(
    vfs: &Vfs,
    battle: &BattleSounds,
    drw_text: &str,
    ui_text: &str,
    env_text: &str,
) -> CoverageReport {
    let mut reports: Vec<FamilyReport> = Vec::new();
    fn family_at(reports: &mut Vec<FamilyReport>, family: Family) -> usize {
        if let Some(at) = reports.iter().position(|r| r.family == family) {
            at
        } else {
            reports.push(FamilyReport {
                family,
                ..FamilyReport::default()
            });
            reports.len() - 1
        }
    }

    // The Drw cues.
    let table = CueTable::from_script(drw_text);
    let mut per_family: Vec<(Family, Vec<(&str, &crate::CueDef)>)> = Vec::new();
    for (name, def) in table.iter() {
        let family = family_of(name);
        match per_family.iter_mut().find(|(f, _)| *f == family) {
            Some((_, list)) => list.push((name, def)),
            None => per_family.push((family, vec![(name, def)])),
        }
    }
    for (family, cues) in per_family {
        let at = family_at(&mut reports, family);
        for (name, def) in cues {
            let Some(report) = reports.get_mut(at) else {
                continue;
            };
            if def.files.iter().all(|f| f.contains("silence")) {
                report.silent += 1;
                continue;
            }
            report.referenced += 1;
            let audible: Vec<&String> = def
                .files
                .iter()
                .filter(|f| !f.contains("silence"))
                .collect();
            let missing: Vec<String> = audible
                .iter()
                .filter(|f| resolve_cue(vfs, CueKind::Sample, f, battle).is_err())
                .map(|f| (*f).clone())
                .collect();
            if missing.len() < audible.len() {
                report.resolved += 1;
            } else {
                report.missing.push((name.to_string(), missing));
            }
            match classify(name, family) {
                Some(Disposition::Wired(_)) => report.wired += 1,
                Some(Disposition::Unused(reason)) => {
                    report.unused.push((name.to_string(), reason.label()));
                }
                None => {}
            }
        }
    }

    // The UI samples, by distinct file.
    let at = family_at(&mut reports, Family::Ui);
    let mut files = BTreeSet::new();
    for (_, file) in ui_samples(ui_text) {
        files.insert(file);
    }
    for file in files {
        let Some(report) = reports.get_mut(at) else {
            continue;
        };
        if file.contains("silence") {
            report.silent += 1;
            continue;
        }
        report.referenced += 1;
        if resolve_cue(vfs, CueKind::Ui, &file, battle).is_ok() {
            report.resolved += 1;
        } else {
            report.missing.push((file, Vec::new()));
        }
        report.wired += 1;
    }

    // The environment collection, by distinct stem.
    let at = family_at(&mut reports, Family::Ambience);
    let mut stems = BTreeSet::new();
    for sound in ambience::attach_sounds(env_text) {
        stems.insert(sound.stem);
    }
    for stem in stems {
        let Some(report) = reports.get_mut(at) else {
            continue;
        };
        report.referenced += 1;
        if resolve_cue(vfs, CueKind::Environment, &stem, battle).is_ok() {
            report.resolved += 1;
        } else {
            report.missing.push((stem, Vec::new()));
        }
        report.wired += 1;
    }

    // The music tracks, by distinct file.
    let at = family_at(&mut reports, Family::Music);
    for file in music_tracks(ui_text) {
        let Some(report) = reports.get_mut(at) else {
            continue;
        };
        report.referenced += 1;
        if resolve_cue(vfs, CueKind::Stream, &file, battle).is_ok() {
            report.resolved += 1;
        } else {
            report.missing.push((file, Vec::new()));
        }
        report.wired += 1;
    }

    reports.sort_by_key(|r| r.family);
    CoverageReport { families: reports }
}

/// The `SndAddUiSample(event, "file")` rows.
pub fn ui_samples(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(rel) = text.get(from..).and_then(|t| t.find("SndAddUiSample")) {
        let at = from + rel;
        from = at + "SndAddUiSample".len();
        if commented(text, at) {
            continue;
        }
        let Some(args) = call_args(text, from) else {
            continue;
        };
        let Some((event, file)) = args.split_once(',') else {
            continue;
        };
        let event = event.trim().to_string();
        let file = file.trim().trim_matches('"').trim().to_ascii_lowercase();
        if event.is_empty() || file.is_empty() {
            continue;
        }
        out.push((event, file));
    }
    out
}

/// The `File` of every `SndAddTrack{...}` row.
pub fn music_tracks(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut from = 0usize;
    while let Some(rel) = text.get(from..).and_then(|t| t.find("SndAddTrack{")) {
        let at = from + rel;
        if commented(text, at) {
            from = at + 1;
            continue;
        }
        let open = at + "SndAddTrack".len();
        from = open + 1;
        let Some(body) = text.get(open + 1..).and_then(balanced) else {
            continue;
        };
        let Some(file_at) = body.find("File") else {
            continue;
        };
        let rest = body.get(file_at + 4..).unwrap_or_default();
        let Some(start) = rest.find('"') else {
            continue;
        };
        let after = rest.get(start + 1..).unwrap_or_default();
        let Some(end) = after.find('"') else {
            continue;
        };
        if let Some(file) = after.get(..end) {
            out.insert(file.to_ascii_lowercase());
        }
    }
    out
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

fn call_args(script: &str, from: usize) -> Option<&str> {
    let rest = script.get(from..)?;
    let open = rest.find('(')?;
    let inner = rest.get(open + 1..)?;
    let mut quoted = false;
    for (i, c) in inner.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ')' if !quoted => return inner.get(..i),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_family_follows_the_engines_prefixes() {
        assert_eq!(family_of("battle_hit_1hsword"), Family::Combat);
        assert_eq!(family_of("spell_hit_fireball"), Family::Spell);
        assert_eq!(family_of("work_cut_tree"), Family::Economy);
        assert_eq!(family_of("step_titan"), Family::Footsteps);
        assert_eq!(family_of("walk"), Family::Footsteps);
        assert_eq!(family_of("idle_npc_orcdrummer"), Family::Voices);
        assert_eq!(family_of("object_torch"), Family::Ambience);
        assert_eq!(family_of("water"), Family::Ambience);
        assert_eq!(family_of("landscape_crush_building"), Family::Other);
    }

    #[test]
    fn the_ui_and_music_rows_are_read_from_the_script_text() {
        let text = "SndAddUiSample(kMnuSoundClick, \"ui_default_click.wav\")\n\
                    SndAddTrack{Id = 1, File = \"spellforce.mp3\", Type = \"MainMenu\"}";
        assert_eq!(
            ui_samples(text),
            [("kMnuSoundClick".to_string(), "ui_default_click.wav".into())]
        );
        assert_eq!(music_tracks(text).len(), 1);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The project's AI profiles: the mod's `ai/profiles.json` (AI-02-40, EDITOR-FACTION-14).
//!
//! This is the one document of the project that is not a table row or a file an editor writes
//! at once. It holds the typed section [`sf_ai::AiProfileSet`] with its own undo and redo
//! stacks: each committed change is one named step of the project History
//! ([`Owner::FactionAi`]), and the file is only staged ([`crate::staged`]), so the editor's one
//! Save writes it with the rest. The schema, its bounds and its JSON reader are `sf-ai`'s; this
//! module never states a rule of its own.
//!
//! A section the editor cannot read (a broken file, a version this build does not read, a value
//! outside the bounds) is **never overwritten**: the document says why, refuses every edit and
//! leaves the file as it is.

use std::path::{Path, PathBuf};

use sf_ai::profile::{AiProfile, AiProfileSet};

use crate::ui::history::{Hook, Owner, Step};

/// The section's path inside the mod folder, where the game reads it (`sf_mod::aiprofiles`).
pub const FILE: &str = sf_mod::aiprofiles::AI_PROFILE_FILE;

/// How many steps the document keeps to take back.
const MAX_UNDO: usize = 256;

/// The AI section of the open project.
#[derive(Clone, Debug, Default)]
pub struct AiDoc {
    /// The mod folder the section belongs to, once the project has one.
    dir: Option<PathBuf>,
    /// The section as the editor now shows it. An empty map is Automatic for every race.
    set: AiProfileSet,
    /// The section as the folder's file held it when it was read (`None`: there was no file).
    base: Option<(AiProfileSet, Vec<u8>)>,
    /// Why the file cannot be edited.
    error: Option<String>,
    undo: Vec<AiProfileSet>,
    redo: Vec<AiProfileSet>,
    steps: Hook,
    /// Counts every change, so a cache of the checklist knows to evaluate again.
    serial: u64,
}

/// The section as the editor writes it: two-space JSON that names only the fields a race
/// overrides (D2: an absent key is Automatic).
fn section_text(set: &AiProfileSet) -> Result<String, String> {
    let said = |e: serde_json::Error| format!("{FILE}: {e}");
    // Through the schema's own text, which writes an `f32` as its shortest form (`0.1`);
    // a direct conversion to a value would widen it to `0.10000000149…`.
    let mut value: serde_json::Value = serde_json::from_str(&set.to_json()?).map_err(said)?;
    if let Some(races) = value.get_mut("races").and_then(|r| r.as_object_mut()) {
        for profile in races.values_mut() {
            if let Some(fields) = profile.as_object_mut() {
                fields.retain(|_, field| !field.is_null());
            }
        }
    }
    let mut text = serde_json::to_string_pretty(&value).map_err(said)?;
    text.push('\n');
    Ok(text)
}

/// The section with no race entry that overrides nothing: an Automatic race has no entry.
fn normalised(mut set: AiProfileSet) -> AiProfileSet {
    set.version = sf_ai::profile::VERSION;
    set.races.retain(|_, profile| !profile.is_automatic());
    set
}

/// A profile with the lists that say nothing dropped: an empty build order or army overrides
/// nothing, so the field goes back to Automatic.
pub fn tidy(mut profile: AiProfile) -> AiProfile {
    if profile.build_order.as_ref().is_some_and(Vec::is_empty) {
        profile.build_order = None;
    }
    if profile.army.as_ref().is_some_and(Vec::is_empty) {
        profile.army = None;
    }
    profile
}

impl AiDoc {
    /// Read the section of a mod folder: staged bytes first, then the disk.
    fn read(dir: &Path) -> (Option<(AiProfileSet, Vec<u8>)>, Option<String>) {
        let path = dir.join(FILE);
        let Some(bytes) = crate::staged::read(&path) else {
            return (None, None);
        };
        match sf_mod::aiprofiles::parse(&path.display().to_string(), &bytes) {
            Ok(set) => (Some((normalised(set), bytes)), None),
            Err(why) => (None, Some(why)),
        }
    }

    /// Point the document at the project's folder. The same folder is a no-op, so calling it
    /// every frame costs nothing. Edits made while the project had no folder move onto it.
    pub fn set_dir(&mut self, dir: Option<&Path>) {
        if self.dir.as_deref() == dir {
            return;
        }
        let waiting = (self.dir.is_none() && !self.undo.is_empty()).then(|| self.set.clone());
        self.dir = dir.map(Path::to_path_buf);
        let (base, error) = self.dir.as_deref().map_or((None, None), AiDoc::read);
        self.set = base
            .as_ref()
            .map_or_else(AiProfileSet::automatic, |(set, _)| set.clone());
        self.base = base;
        self.error = error;
        self.serial += 1;
        if let (Some(set), None) = (waiting, &self.error) {
            self.set = set;
            if let Err(why) = self.stage() {
                self.error = Some(why);
            }
        } else {
            self.undo.clear();
            self.redo.clear();
        }
    }

    /// The section as it stands.
    pub fn set(&self) -> &AiProfileSet {
        &self.set
    }

    /// One race's profile (Automatic when the section has no entry).
    pub fn profile(&self, race: u8) -> AiProfile {
        self.set.for_race(race)
    }

    /// Why the file cannot be edited, when it cannot.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Counts the changes: two equal serials mean the same section.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// Whether the section differs from the file the folder held: work the Save will write.
    pub fn has_unsaved(&self) -> bool {
        match &self.base {
            Some((base, _)) => *base != self.set,
            None => !self.set.races.is_empty(),
        }
    }

    /// Whether the project's folder holds the section's file on the disk.
    pub fn file_on_disk(&self) -> bool {
        self.dir
            .as_ref()
            .is_some_and(|dir| dir.join(FILE).is_file())
    }

    /// Give a race a profile, as one named History step. The profile is checked against the
    /// schema's bounds first; a refusal changes nothing. `Ok(false)` when nothing differs.
    pub fn change(
        &mut self,
        race: u8,
        profile: AiProfile,
        name: impl Into<String>,
    ) -> Result<bool, String> {
        if let Some(why) = &self.error {
            return Err(format!("the AI profiles are not edited: {why}"));
        }
        let profile = tidy(profile);
        profile.validate()?;
        if self.set.for_race(race) == profile {
            return Ok(false);
        }
        let mut next = self.set.clone();
        next.races.insert(race, profile);
        let next = normalised(next);
        self.undo.push(std::mem::replace(&mut self.set, next));
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.serial += 1;
        self.steps.note(Owner::FactionAi, name);
        self.stage()?;
        Ok(true)
    }

    /// Take the last change back.
    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo.push(std::mem::replace(&mut self.set, previous));
        self.after_walk()
    }

    /// Bring the last change taken back again.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.set, next));
        self.after_walk()
    }

    fn after_walk(&mut self) -> bool {
        self.serial += 1;
        match self.stage() {
            Ok(()) => true,
            Err(why) => {
                self.error = Some(why);
                false
            }
        }
    }

    /// The steps committed since the last drain, for the project History.
    pub fn take_steps(&mut self) -> Vec<Step> {
        self.steps.take()
    }

    /// Hand the section to the staging store, so every reader of the project sees it and the
    /// one Save writes it. A section equal to what the file held takes the pending write back;
    /// a section with no override at all removes the file.
    fn stage(&self) -> Result<(), String> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        let path = dir.join(FILE);
        match &self.base {
            Some((base, bytes)) if *base == self.set => crate::staged::revert(&path, Some(bytes)),
            _ if self.set.races.is_empty() => crate::staged::revert(&path, None),
            _ => {
                let text = section_text(&self.set)?;
                crate::staged::write(&path, text.as_bytes())
            }
        }
    }

    /// The part of the one Save: make the section's pending state belong to `dir`, which the
    /// flush that follows writes. A document that was never edited stages nothing, so a Save
    /// never rewrites or removes a file the editor did not change.
    pub fn save_into(&mut self, dir: &Path) -> Result<(), String> {
        if self.error.is_some() {
            return Ok(());
        }
        if self.dir.as_deref() != Some(dir) {
            // A first Save of a project, or a Save under a new name: the edits belong to the
            // project, so they move onto the new folder.
            let set = self.set.clone();
            let moved = self.has_unsaved() || !set.races.is_empty();
            self.dir = Some(dir.to_path_buf());
            let (base, error) = AiDoc::read(dir);
            self.base = base;
            self.error = error;
            if !moved {
                self.set = self
                    .base
                    .as_ref()
                    .map_or_else(AiProfileSet::automatic, |(set, _)| set.clone());
                return Ok(());
            }
            if let Some(why) = &self.error {
                return Err(format!("the AI profiles were not written: {why}"));
            }
        }
        if self.has_unsaved() {
            self.stage()?;
        }
        Ok(())
    }

    /// The Save wrote the staged files: what the section says now is what the file holds.
    pub fn saved(&mut self) {
        if self.error.is_some() {
            return;
        }
        let Some(dir) = &self.dir else {
            return;
        };
        self.base = std::fs::read(dir.join(FILE))
            .ok()
            .map(|bytes| (self.set.clone(), bytes));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use sf_ai::profile::ArmyWeight;
    use sf_ai::Defence;

    /// A project folder under the system temp directory that is the staging store's root.
    struct Project(PathBuf);

    impl Project {
        fn new(name: &str) -> Project {
            let dir = std::env::temp_dir().join(format!(
                "openforce-editor-aidoc-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            crate::staged::set_root(Some(dir.clone()));
            crate::staged::discard();
            Project(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join(FILE)
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            crate::staged::set_root(None);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fortified() -> AiProfile {
        AiProfile {
            attack_margin_shift: Some(0.1),
            first_raid_delay: Some(-3_000),
            home_crew_shift: Some(1),
            defence: Some(Defence::Fortified),
            build_order: Some(vec![40]),
            army: Some(vec![ArmyWeight {
                unit: 550,
                weight: 5,
            }]),
        }
    }

    #[test]
    fn a_change_waits_for_save_and_the_game_reads_what_the_save_wrote() {
        let project = Project::new("round-trip");
        let mut doc = AiDoc::default();
        doc.set_dir(Some(&project.0));
        assert!(!doc.has_unsaved());
        assert_eq!(doc.change(3, fortified(), "elves: fortified"), Ok(true));
        assert!(doc.has_unsaved());
        assert!(!project.file().is_file(), "nothing is written before Save");
        assert!(crate::staged::is_pending(&project.file()));
        // The one Save: the document's part, then the flush of everything staged.
        doc.save_into(&project.0).unwrap();
        assert_eq!(crate::staged::flush().unwrap(), 1);
        doc.saved();
        assert!(!doc.has_unsaved());

        // What the game's loader reads from the mod (a mods root listing the project folder).
        let mods = project.0.join("mods-root");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(project.0.join("sfmod.json"), r#"{ "id": "aidoc_test" }"#).unwrap();
        std::fs::write(
            mods.join("mods.json"),
            format!(
                r#"{{ "mods": [ {{ "id": "aidoc_test", "path": "{}" }} ] }}"#,
                project.0.to_string_lossy().replace('\\', "/")
            ),
        )
        .unwrap();
        let (read, notes) = sf_mod::read_ai_profiles(&sf_mod::ModSet::resolve(&mods));
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(read.for_race(3), fortified());
        assert_eq!(read.for_race(1), AiProfile::default());

        // The file is sparse: a field left Automatic has no key.
        let written = std::fs::read_to_string(project.file()).unwrap();
        assert!(!written.contains("null"), "{written}");

        // A second document opened on the saved folder shows the same section.
        let mut again = AiDoc::default();
        again.set_dir(Some(&project.0));
        assert_eq!(again.profile(3), fortified());
        assert!(!again.has_unsaved());
    }

    #[test]
    fn one_change_is_one_step_and_undo_takes_the_pending_write_back() {
        let project = Project::new("history");
        let mut doc = AiDoc::default();
        doc.set_dir(Some(&project.0));
        doc.change(3, fortified(), "first").unwrap();
        let steps = doc.take_steps();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps.first().map(Step::owner), Some(Owner::FactionAi));
        assert_eq!(steps.first().map(Step::name), Some("first"));
        // The same profile again is no edit and no step.
        assert_eq!(doc.change(3, fortified(), "again"), Ok(false));
        assert!(doc.take_steps().is_empty());
        assert!(doc.undo());
        assert_eq!(doc.profile(3), AiProfile::default());
        assert_eq!(crate::staged::pending_count(), 0, "the write is taken back");
        assert!(!doc.has_unsaved());
        assert!(doc.take_steps().is_empty(), "an undo is not an edit");
        assert!(doc.redo());
        assert_eq!(doc.profile(3), fortified());
        assert!(crate::staged::is_pending(&project.file()));
        assert!(!doc.redo());
    }

    #[test]
    fn back_to_automatic_removes_the_entry_and_the_file() {
        let project = Project::new("automatic");
        let mut doc = AiDoc::default();
        doc.set_dir(Some(&project.0));
        doc.change(3, fortified(), "on").unwrap();
        doc.save_into(&project.0).unwrap();
        crate::staged::flush().unwrap();
        doc.saved();
        assert!(project.file().is_file());
        doc.change(3, AiProfile::default(), "Automatic").unwrap();
        assert!(doc.set().races.is_empty());
        doc.save_into(&project.0).unwrap();
        crate::staged::flush().unwrap();
        doc.saved();
        assert!(!project.file().is_file(), "Automatic keeps no file");
        // An empty list says nothing, so it is not an override either.
        let empty = AiProfile {
            army: Some(Vec::new()),
            build_order: Some(Vec::new()),
            ..AiProfile::default()
        };
        assert_eq!(doc.change(3, empty, "empty"), Ok(false));
    }

    #[test]
    fn the_schema_bounds_refuse_a_value_and_a_broken_file_is_never_overwritten() {
        let project = Project::new("bounds");
        let mut doc = AiDoc::default();
        doc.set_dir(Some(&project.0));
        let wild = AiProfile {
            attack_margin_shift: Some(0.5),
            ..AiProfile::default()
        };
        let why = doc.change(3, wild, "wild").unwrap_err();
        assert!(why.contains("attack_margin_shift"), "{why}");
        assert!(doc.take_steps().is_empty());
        assert_eq!(crate::staged::pending_count(), 0);

        let broken = Project::new("broken");
        std::fs::create_dir_all(broken.0.join("ai")).unwrap();
        std::fs::write(broken.file(), r#"{ "version": 9, "races": {} }"#).unwrap();
        let mut doc = AiDoc::default();
        doc.set_dir(Some(&broken.0));
        assert!(doc.error().is_some_and(|e| e.contains("version 9")));
        assert!(doc.change(3, fortified(), "no").is_err());
        doc.save_into(&broken.0).unwrap();
        assert_eq!(crate::staged::pending_count(), 0);
        assert_eq!(
            std::fs::read_to_string(broken.file()).unwrap(),
            r#"{ "version": 9, "races": {} }"#
        );
    }

    #[test]
    fn a_save_that_changed_nothing_leaves_a_hand_written_file_alone() {
        let project = Project::new("untouched");
        std::fs::create_dir_all(project.0.join("ai")).unwrap();
        let text = "{\"version\":1,\"races\":{\"3\":{\"defence\":\"light\"}}}";
        std::fs::write(project.file(), text).unwrap();
        let mut doc = AiDoc::default();
        doc.set_dir(Some(&project.0));
        assert!(!doc.has_unsaved());
        doc.save_into(&project.0).unwrap();
        assert_eq!(crate::staged::pending_count(), 0);
        assert_eq!(std::fs::read_to_string(project.file()).unwrap(), text);
        // An edit and its undo leave the same bytes pending nothing.
        doc.change(3, fortified(), "x").unwrap();
        assert!(doc.undo());
        assert_eq!(crate::staged::pending_count(), 0);
    }

    /// The mod the game's scenario `factionai26_profile` plays is exactly what this document
    /// writes: the same override for the six playable races.
    #[test]
    fn the_games_scenario_fixture_is_what_the_editor_writes() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../openforce/scenarios/fixtures/mods_factionai26/mod");
        let committed = std::fs::read_to_string(fixture.join(FILE))
            .unwrap()
            .replace("\r\n", "\n");
        let project = Project::new("fixture");
        let mut doc = AiDoc::default();
        doc.set_dir(Some(&project.0));
        for race in 1..=6 {
            let profile = AiProfile {
                attack_margin_shift: Some(0.1),
                first_raid_delay: Some(-3_000),
                home_crew_shift: Some(2),
                defence: Some(Defence::Fortified),
                ..AiProfile::default()
            };
            assert_eq!(doc.change(race, profile, "fixture"), Ok(true));
        }
        doc.save_into(&project.0).unwrap();
        crate::staged::flush().unwrap();
        assert_eq!(std::fs::read_to_string(project.file()).unwrap(), committed);
    }

    #[test]
    fn edits_made_before_the_first_save_move_into_the_new_folder() {
        let project = Project::new("first-save");
        let mut doc = AiDoc::default();
        doc.change(3, fortified(), "early").unwrap();
        assert!(doc.has_unsaved());
        // The shell points the editor at the folder, then the Save runs.
        doc.save_into(&project.0).unwrap();
        crate::staged::flush().unwrap();
        doc.saved();
        let (read, error) = AiDoc::read(&project.0);
        assert_eq!(error, None);
        assert_eq!(read.map(|(set, _)| set.for_race(3)), Some(fortified()));
        // And the frame that follows does not lose them either.
        doc.set_dir(Some(&project.0));
        assert_eq!(doc.profile(3), fortified());
    }
}

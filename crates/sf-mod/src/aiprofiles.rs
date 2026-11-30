// SPDX-License-Identifier: GPL-3.0-or-later
//! A mod's per-race AI profiles: `ai/profiles.json` (AI-02-40, owner decisions D1-D3 of
//! 2026-11-29; AI-PLAN package 8).
//!
//! **Ours.** A race's AI profile is a typed JSON section of a mod, not a `GameData.cff` row: the
//! original tables cannot express a per-race free-game policy (AI-01-25), and a text overlay would
//! have to invent a column. The section's schema, its bounds and its reader live in
//! [`sf_ai::profile`]; this module only knows *where* a mod keeps it and how a run's mods add up.
//!
//! - The file sits at the mod's root, beside `data/`, `script/` and `tuning.conf`:
//!   `<mod folder>/ai/profiles.json`, or `ai/profiles.json` at the root of an `.ofpak`.
//! - Each enabled mod's section is read in load order and folded per race: a later mod's entry
//!   for a race replaces an earlier one, the same "the later mod wins" rule as the text overlays
//!   and the mounts (`docs/MODS.md` 3, 3a). A mod with no section contributes nothing.
//! - A section that does not parse, names a version this build does not read, or gives a value
//!   outside the schema is a **note** and contributes nothing: a broken profile must never stop a
//!   free game from starting, and it must never be half-applied. The note names the mod.
//!
//! The profile never changes a rule of the game: it shifts the seat's own choices inside the
//! difficulty's bounds (AI-02-41). No section means every race plays Automatic, exactly as before
//! this section existed.

use std::path::{Path, PathBuf};

use sf_ai::profile::AiProfileSet;

use crate::modfiles::ModFiles;
use crate::runtime::ModSet;

/// The file a mod keeps its per-race AI profiles in, relative to the mod's root.
pub const AI_PROFILE_FILE: &str = "ai/profiles.json";
/// The most the section may cost: a few dozen races of a few dozen fields (64 KiB is plenty, and
/// a bound keeps a corrupt size from being read).
pub const AI_PROFILE_MAX_BYTES: u64 = 64 * 1024;

/// Where a mod folder keeps its section.
pub fn section_path(dir: &Path) -> PathBuf {
    dir.join(AI_PROFILE_FILE)
}

/// The section one mod folder carries: `Ok(None)` when it has no file, `Err` when the file is
/// there but is not a section this build reads.
pub fn read_dir(dir: &Path) -> Result<Option<AiProfileSet>, String> {
    let path = section_path(dir);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    parse(&path.display().to_string(), &bytes).map(Some)
}

/// Parse the bytes of one section (`who` names the mod or path in the message).
pub fn parse(who: &str, bytes: &[u8]) -> Result<AiProfileSet, String> {
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > AI_PROFILE_MAX_BYTES {
        return Err(format!(
            "{who}: {AI_PROFILE_FILE} is larger than {AI_PROFILE_MAX_BYTES} bytes"
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|e| format!("{who}: {AI_PROFILE_FILE}: {e}"))?;
    let set = AiProfileSet::from_json(text).map_err(|e| format!("{who}: {e}"))?;
    Ok(set)
}

/// Fold one mod's section into the run's: its race entries replace the ones already there.
fn merge(into: &mut AiProfileSet, section: AiProfileSet) {
    for (race, profile) in section.races {
        into.races.insert(race, profile);
    }
}

/// What a run's mod set says: every mod's section in load order, the later mod's entry for a race
/// winning, and one note per section that could not be read.
pub fn read_set(set: &ModSet) -> (AiProfileSet, Vec<String>) {
    let mut section = AiProfileSet::automatic();
    let mut notes = Vec::new();
    // A folder mod's `assets/` payload first and then its root, in load order (the same order
    // [`ModSet::named_loose_roots`] mounts them): the root's file is the later one.
    for (id, root) in set.named_loose_roots() {
        match read_dir(&root) {
            Ok(Some(read)) => merge(&mut section, read),
            Ok(None) => {}
            Err(e) => notes.push(format!("mods: {id}: {e}; its AI profiles are not read")),
        }
    }
    // A packed mod's section lies at the archive's root.
    for path in set.package_paths() {
        let read = ModFiles::open(&path)
            .and_then(|files| files.read_limited(AI_PROFILE_FILE, AI_PROFILE_MAX_BYTES));
        match read {
            Ok(Some(bytes)) => match parse(&path.display().to_string(), &bytes) {
                Ok(read) => merge(&mut section, read),
                Err(e) => notes.push(format!("mods: {e}; its AI profiles are not read")),
            },
            Ok(None) => {}
            Err(e) => notes.push(format!(
                "mods: {}: {e}; its AI profiles are not read",
                path.display()
            )),
        }
    }
    (section, notes)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A unique folder under the system temp directory, removed by the test.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!(
                "openforce-mod-aiprofiles-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_folder_section_is_read_and_a_bad_one_is_said() {
        let dir = TempDir::new("read");
        // No file: no section (the plain game).
        assert_eq!(read_dir(&dir.0).unwrap(), None);
        // A section with one race.
        let text = r#"{ "version": 1, "races": { "3": { "defence": "fortified",
                        "army": [{ "unit": 40, "weight": 5 }] } } }"#;
        std::fs::create_dir_all(dir.0.join("ai")).unwrap();
        std::fs::write(section_path(&dir.0), text).unwrap();
        let read = read_dir(&dir.0).unwrap().expect("a section");
        assert_eq!(read.races.len(), 1);
        assert_eq!(read.for_race(3).defence, Some(sf_ai::Defence::Fortified));
        assert_eq!(read.for_race(4), sf_ai::AiProfile::default());
        // A version this build does not read is refused with its version in the message.
        std::fs::write(section_path(&dir.0), r#"{ "version": 7, "races": {} }"#).unwrap();
        let error = read_dir(&dir.0).unwrap_err();
        assert!(error.contains("version 7"), "{error}");
        // A file that is not JSON is refused too.
        std::fs::write(section_path(&dir.0), b"not json").unwrap();
        assert!(read_dir(&dir.0).is_err());
    }

    #[test]
    fn a_later_mods_entry_for_a_race_wins() {
        // Race 22 is a copied faction's own engine race (not one of the six shipped ids): the
        // profile is keyed by race, so a copy carries its own policy (owner D1).
        let first = AiProfileSet::from_json(
            r#"{ "version": 1, "races": { "3": { "defence": "light" },
                                          "4": { "home_crew_shift": 1 },
                                          "22": { "army": [{ "unit": 40, "weight": 4 }] } } }"#,
        )
        .unwrap();
        let later = AiProfileSet::from_json(
            r#"{ "version": 1, "races": { "3": { "defence": "fortified" } } }"#,
        )
        .unwrap();
        let mut merged = AiProfileSet::automatic();
        merge(&mut merged, first);
        merge(&mut merged, later);
        // Race 3 is the later mod's; race 4 and the copied race 22 keep the earlier mod's entry.
        assert_eq!(merged.for_race(3).defence, Some(sf_ai::Defence::Fortified));
        assert_eq!(merged.for_race(4).home_crew_shift, Some(1));
        assert_eq!(merged.for_race(22).weight_of(40), 4);
        assert_eq!(merged.for_race(5), sf_ai::AiProfile::default());
    }

    #[test]
    fn an_oversized_section_is_refused() {
        let bytes = vec![b' '; usize::try_from(AI_PROFILE_MAX_BYTES).unwrap() + 1];
        assert!(parse("too big", &bytes).is_err());
    }

    #[test]
    fn a_run_reads_each_mods_section_in_load_order() {
        let root = TempDir::new("set");
        for (name, id) in [("a", "a"), ("b", "b")] {
            let dir = root.0.join("mods").join(name);
            std::fs::create_dir_all(dir.join("ai")).unwrap();
            std::fs::write(dir.join("sfmod.json"), format!(r#"{{ "id": "{id}" }}"#)).unwrap();
        }
        std::fs::write(
            root.0.join("mods/a/ai/profiles.json"),
            r#"{ "version": 1, "races": { "3": { "defence": "light" },
                                          "22": { "home_crew_shift": 1 } } }"#,
        )
        .unwrap();
        std::fs::write(
            root.0.join("mods/b/ai/profiles.json"),
            r#"{ "version": 1, "races": { "3": { "defence": "fortified" } } }"#,
        )
        .unwrap();
        std::fs::write(
            root.0.join("mods.json"),
            r#"{ "mods": [ { "id": "a", "path": "mods/a" },
                           { "id": "b", "path": "mods/b" } ] }"#,
        )
        .unwrap();
        let set = crate::runtime::ModSet::resolve(&root.0);
        let (section, notes) = read_set(&set);
        assert!(notes.is_empty(), "{notes:?}");
        // The later mod's race 3 wins; the copied race 22 keeps the earlier mod's entry.
        assert_eq!(section.for_race(3).defence, Some(sf_ai::Defence::Fortified));
        assert_eq!(section.for_race(22).home_crew_shift, Some(1));
        // A broken section is a note and hides nothing of the mod before it.
        std::fs::write(root.0.join("mods/b/ai/profiles.json"), b"{ nonsense }").unwrap();
        let (section, notes) = read_set(&crate::runtime::ModSet::resolve(&root.0));
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes.first().is_some_and(|note| note.contains("b")),
            "{notes:?}"
        );
        assert_eq!(section.for_race(3).defence, Some(sf_ai::Defence::Light));
    }
}

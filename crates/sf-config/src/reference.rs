// SPDX-License-Identifier: GPL-3.0-or-later
//! The generated reference (`docs/CONFIG-REFERENCE.md`).
//!
//! One file, written from the registry: every key with its default and its one-line meaning. A copy
//! of the `conf` blocks in it is a valid `tuning.conf` that changes nothing, which is what makes it a
//! starting point rather than a list someone has to transcribe. A test in this crate fails when the
//! checked-in file and [`reference`] disagree, so the two cannot drift.

use crate::keys::SECTIONS;

/// The generated reference document.
pub fn reference() -> String {
    let mut out = String::new();
    out.push_str(
        "# Tuning keys\n\n\
         **Generated** from `crates/sf-config/src/keys.rs`; do not edit by hand. Regenerate with\n\
         `OPENFORCE_WRITE_REFERENCE=1 cargo test -p sf-config the_reference_is_current` (from `Rust\\`).\n\n\
         These are the numbers the game's code used to keep as constants: the camera's easing, the\n\
         weather's rates, the mixer's voice count, the mouse's slop. Every key, its default and what\n\
         it does is below.\n\n\
         ## Where to put a key\n\n\
         | file | who writes it |\n\
         |---|---|\n\
         | `%LOCALAPPDATA%\\OpenForce\\tuning.conf` (`--tuning FILE`, `OPENFORCE_TUNING`) | the player |\n\
         | `<mod folder>\\tuning.conf` | a mod, beside its `sfmod.json` |\n\n\
         Precedence: the default below, then each enabled mod in load order, then the player's file.\n\
         A **presentation** key is free for both. A **rules** key is read by the simulation and may\n\
         only come from a mod, so a replay stays reproducible; the player's file cannot set it.\n\n\
         A line that is wrong (unknown key, unknown section, wrong kind) is a warning in the run log:\n\
         the key keeps its value and the game starts. `#` or `;` starts a comment.\n\
         \n\
         ## The settings file (`openforce.cfg`)\n\
         \n\
         The game's own settings are a second, separate file: the options dialog's\n\
         `Section.Key = value` lines plus the paths the game remembers. It is not a tuning file -\n\
         it takes no key from the sections below - and the original's `config.lua` is never touched.\n\
         \n\
         | file | who writes it |\n\
         |---|---|\n\
         | `<exe folder>\\sf1\\openforce.cfg` (`<exe folder>\\openforce.cfg` in an install of 0.3.0 or earlier that was not moved) | the game's options dialog, the setup programme |\n\
         | `--config FILE`, `OPENFORCE_CONFIG` | a named file; it wins over everything |\n\
         | `%USERPROFILE%\\Documents\\OpenForce\\openforce.cfg` | the older layout: read once, then unused |\n\
         \n\
         The file lives in the OpenForce folder so a copy of the game that carries its folder carries its\n\
         settings. These are the keys that are not options-dialog rows:\n\
         \n\
         - `Game.Install` - the player's SpellForce installation (also found in the registry and the\n\
           Steam libraries).\n\
         - `Game.Gamedata` - the curated game folder the setup programme converted into.\n\
         - `Game.SaveDir` - where the savegames and the saved characters go. A **portable** copy -\n\
           one with a `saves` folder beside the settings file - records that folder here at install time (or\n\
           at the first start) and keeps its saves in it; without the key the usual\n\
           `Documents\\OpenForce\\SAVE` is used. A `--save-dir` flag still wins over the file.\n\
         \n\
         A `tuning.conf` beside the settings file is read like the player's tuning file\n\
         (`%LOCALAPPDATA%\\OpenForce\\tuning.conf`), so a portable copy can carry its tuning too.\n",
    );

    for (section, summary, keys) in SECTIONS {
        out.push_str(&format!(
            "\n## {} — {}\n\n```conf\n",
            section.name(),
            summary
        ));
        for key in keys.iter() {
            out.push_str(&format!("# {}\n", key.meaning));
            out.push_str(&format!("{} = {}\n", key.path(), key.default_text()));
        }
        out.push_str("```\n");
    }

    out
}

/// The fenced `conf` blocks of a reference document, concatenated: the paste-ready file.
pub fn reference_conf(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            inside = inside || line.trim() == "```conf";
            if line.trim() == "```" {
                inside = false;
            }
            continue;
        }
        if inside {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;
    use crate::keys;
    use crate::parse::parse_layer;
    use crate::values::Config;

    /// The reference's own blocks are a valid file, and every line of them sets its default: this is
    /// what makes the document a usable starting point and keeps a default from being edited in one
    /// place only.
    #[test]
    fn the_reference_blocks_are_a_valid_file_of_defaults() {
        let doc = reference();
        let conf = reference_conf(&doc);
        let (settings, problems) = parse_layer(&conf);
        assert!(problems.is_empty(), "problems: {problems:?}");
        assert_eq!(settings.len(), keys::count());
        for setting in &settings {
            assert_eq!(
                setting.value,
                crate::values::value_of_default(setting.key.default),
                "{} does not show its default",
                setting.key.path()
            );
        }
        // Every key is named exactly once.
        let mut named: Vec<String> = settings.iter().map(|s| s.key.path()).collect();
        named.sort();
        let mut all: Vec<String> = keys::all().map(|k| k.path()).collect();
        all.sort();
        assert_eq!(named, all);
    }

    /// The document carries every key's meaning, so the "one-line meaning" promise is testable.
    #[test]
    fn every_key_states_its_meaning_and_scope() {
        let doc = reference();
        for key in keys::all() {
            assert!(
                doc.contains(key.meaning),
                "{}'s meaning is missing",
                key.path()
            );
            assert!(!key.meaning.is_empty());
        }
        assert!(doc.contains("presentation"));
        assert!(doc.contains("rules"));
    }

    /// The checked-in file is what [`reference`] generates.
    #[test]
    fn the_reference_is_current() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/CONFIG-REFERENCE.md"
        );
        let generated = reference();
        if std::env::var_os("OPENFORCE_WRITE_REFERENCE").is_some() {
            std::fs::write(path, &generated).expect("write the reference");
            return;
        }
        let current = std::fs::read_to_string(path).unwrap_or_default();
        // Git may check the file out with the platform's line endings; the content is what counts.
        let current = current.replace("\r\n", "\n");
        assert_eq!(
            current, generated,
            "docs/CONFIG-REFERENCE.md is stale; regenerate it with OPENFORCE_WRITE_REFERENCE=1 cargo test -p sf-config the_reference_is_current"
        );
    }

    /// The default of every key is representable: a config built from defaults reads back its own
    /// values (the no-behaviour-change contract at the registry's level).
    #[test]
    fn the_defaults_round_trip_through_the_file_format() {
        let conf = reference_conf(&reference());
        let (settings, _) = parse_layer(&conf);
        let mut config = Config::defaults();
        for setting in settings {
            assert!(config.set(setting.key, setting.value));
        }
        for key in keys::all() {
            assert_eq!(
                config.get(key).map(|v| v.render()),
                Some(key.default_text()),
                "{}",
                key.path()
            );
        }
    }
}

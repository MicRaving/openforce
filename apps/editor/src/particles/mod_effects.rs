// SPDX-License-Identifier: GPL-3.0-or-later
//! The mod's effect list (EFFECT-01-22): what the mod's own effect scripts add
//! or change beside the game's.
//!
//! A mod shadows an `object/*.lua` file by shipping its own copy (MODS 4), and a copy carries every
//! shipped effect too, so "what the mod defines" is not "what the mod's files name". It is:
//!
//! * a **new** effect: an `EffectSave` name in a mod file that the game's library does not know;
//! * a **changed** effect: a name the game also saves whose tree, loaded with the mod's file,
//!   differs from the tree loaded with the official text of the same file
//!   ([`FxDoc::same_effect`]);
//! * a **changed spell cue**: a `SpellEffect` field of the mod's register file that names another
//!   effect than the official text does (EFFECT-01-02: keyed by record type and spell line).
//!
//! Every read goes through [`crate::staged`], so an effect or a cue that still waits for the one
//! Save is listed as it will be.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use sf_render::effects::EffectLibrary;
use sf_render::Art;

use crate::luadata::{cue as lua_cue, patch, sources as lua_sources};

use super::doc::FxDoc;

/// Whether an effect of the list is new to the game or a changed one of the game's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    New,
    Changed,
}

impl Kind {
    /// The word the list shows.
    pub fn label(self) -> &'static str {
        match self {
            Kind::New => "new",
            Kind::Changed => "changed",
        }
    }
}

/// One effect the mod defines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModEffect {
    pub name: String,
    pub kind: Kind,
    /// The mod file that saves it, relative to the mod folder.
    pub file: String,
    /// The `(spell line, field)` cues that name it now.
    pub uses: Vec<(u32, &'static str)>,
}

/// One spell cue the mod changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CueChange {
    pub line: u32,
    pub field: &'static str,
    /// What the game's text names, when it names anything.
    pub was: Option<String>,
    /// What the mod names.
    pub now: String,
}

/// The mod's side of the effects.
#[derive(Clone, Default)]
pub struct ModEffects {
    pub effects: Vec<ModEffect>,
    pub cues: Vec<CueChange>,
    /// The cue each `(line, field)` names now: the mod's table, else the game's.
    pub effective: BTreeMap<(u32, &'static str), String>,
    /// The library as the mod's files make it; `None` when the mod has no effect script.
    pub library: Option<std::rc::Rc<EffectLibrary>>,
    /// Why the list could not be read.
    pub error: Option<String>,
}

impl ModEffects {
    /// The effect `name` of the list.
    pub fn effect(&self, name: &str) -> Option<&ModEffect> {
        self.effects.iter().find(|effect| effect.name == name)
    }
}

/// The names the file saves with `EffectSave("name")`, in file order, each once.
pub fn saved_names(src: &[u8]) -> Result<Vec<String>, String> {
    let tokens = patch::scan(src)?;
    let mut out: Vec<String> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if !matches!(&token.kind, patch::Kind::Name(name) if name == "EffectSave") {
            continue;
        }
        if !matches!(
            tokens.get(index + 1).map(|t| &t.kind),
            Some(patch::Kind::Open('('))
        ) {
            continue;
        }
        let Some(argument) = tokens.get(index + 2) else {
            continue;
        };
        if let Some(name) = patch::string_value(src, argument) {
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    Ok(out)
}

/// The `.lua` files of the mod's `object` folder as the editor sees them, by their relative path.
fn mod_scripts(mod_dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    for path in crate::staged::read_dir(&mod_dir.join("object")) {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if !name.to_ascii_lowercase().ends_with(".lua") {
            continue;
        }
        if let Some(bytes) = crate::staged::read(&path) {
            out.insert(format!("object/{}", name.to_ascii_lowercase()), bytes);
        }
    }
    out
}

/// The field-by-field cue table of a register file's editable registrations.
fn cue_table(src: &[u8]) -> BTreeMap<(u32, &'static str), String> {
    let mut out = BTreeMap::new();
    for reg in lua_cue::registrations(src).unwrap_or_default() {
        if let (true, Some(field), Some(name)) = (reg.editable, reg.field, reg.name) {
            out.entry((reg.line, field)).or_insert(name);
        }
    }
    out
}

/// Read the mod's effects and cues. `shipped` is the game's own library.
pub fn scan(art: &Art, mod_dir: &Path, lua_root: &Path, shipped: &EffectLibrary) -> ModEffects {
    let mut out = ModEffects::default();
    if mod_dir.as_os_str().is_empty() {
        out.effective = base_cues(lua_root);
        return out;
    }
    let base_cues = base_cues(lua_root);
    let register = crate::staged::read(&mod_dir.join(lua_sources::EFFECT_REGISTER));
    let mod_cues = register.as_deref().map(cue_table);
    out.effective = mod_cues.clone().unwrap_or_else(|| base_cues.clone());
    if let Some(mod_cues) = &mod_cues {
        for ((line, field), now) in mod_cues {
            let was = base_cues.get(&(*line, *field));
            if was != Some(now) {
                out.cues.push(CueChange {
                    line: *line,
                    field,
                    was: was.cloned(),
                    now: now.clone(),
                });
            }
        }
    }

    let scripts = mod_scripts(mod_dir);
    if scripts.is_empty() {
        return out;
    }
    let load = |own: &BTreeMap<String, Vec<u8>>| {
        EffectLibrary::load(&|path: &str| {
            own.get(&path.to_ascii_lowercase())
                .cloned()
                .or_else(|| art.read(path))
        })
    };
    let library = match load(&scripts) {
        Ok(library) => library,
        Err(error) => {
            out.error = Some(format!("the mod's effect scripts do not load: {error}"));
            return out;
        }
    };
    // The same files in the official text: what differs from this is the mod's own change.
    let official: BTreeMap<String, Vec<u8>> = scripts
        .keys()
        .filter_map(|path| {
            std::fs::read(lua_root.join(path))
                .ok()
                .map(|bytes| (path.clone(), bytes))
        })
        .collect();
    let baseline = load(&official).ok();
    let mut seen = BTreeSet::new();
    for (path, bytes) in &scripts {
        for name in saved_names(bytes).unwrap_or_default() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let Some(object) = library.named(&name) else {
                continue;
            };
            let kind = if shipped.named(&name).is_none() {
                Kind::New
            } else {
                let Some(baseline) = &baseline else {
                    continue;
                };
                let theirs = baseline
                    .named(&name)
                    .and_then(|id| FxDoc::from_library(baseline, id, &name));
                let ours = FxDoc::from_library(&library, object, &name);
                match (theirs, ours) {
                    (Some(theirs), Some(ours)) if theirs.same_effect(&ours).is_err() => {
                        Kind::Changed
                    }
                    _ => continue,
                }
            };
            let uses = out
                .effective
                .iter()
                .filter(|(_, used)| **used == name)
                .map(|(key, _)| *key)
                .collect();
            out.effects.push(ModEffect {
                name,
                kind,
                file: path.clone(),
                uses,
            });
        }
    }
    out.effects.sort_by_key(|effect| effect.name.to_lowercase());
    out.library = Some(std::rc::Rc::new(library));
    out
}

/// The game's own cue table, from the official text.
fn base_cues(lua_root: &Path) -> BTreeMap<(u32, &'static str), String> {
    std::fs::read(lua_root.join(lua_sources::EFFECT_REGISTER))
        .map(|bytes| cue_table(&bytes))
        .unwrap_or_default()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn the_saved_names_are_read_in_order_once_and_not_from_comments() {
        let src = b"-- EffectSave(\"InAComment\")\nEffectSave(\"A\")\nEffectSave('B')\n\
                    EffectSave(\"A\")\nEffectSave(name)\n";
        assert_eq!(saved_names(src).unwrap(), ["A", "B"]);
    }

    #[test]
    fn a_register_files_changed_field_is_a_cue_change() {
        let dir = std::env::temp_dir().join(format!("of-modfx-cues-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let lua = dir.join("lua");
        std::fs::create_dir_all(lua.join("object")).unwrap();
        std::fs::write(
            lua.join(lua_sources::EFFECT_REGISTER),
            "SpellEffect{line=18, hit=\"Pain\"}\nSpellEffect{line=2, cast=\"Healing\"}\n",
        )
        .unwrap();
        let table = base_cues(&lua);
        assert_eq!(table.get(&(18, "hit")).map(String::as_str), Some("Pain"));
        let mod_table = cue_table(b"SpellEffect{line=18, hit=\"Ember\", world=\"Ember\"}\n");
        let changed: Vec<_> = mod_table
            .iter()
            .filter(|(key, now)| table.get(key) != Some(now))
            .collect();
        assert_eq!(changed.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A mod copy of the game's own effect text defines and changes nothing; the editor's appended
    /// block is one new effect, and a hand edit of a shipped effect is a changed one.
    #[test]
    fn corpus_only_what_the_mod_adds_or_changes_is_listed() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
        else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let Ok(art) = sf_render::Art::open(&install, &db) else {
            println!("skip: the install's art does not open");
            return;
        };
        let Ok(shipped) = crate::spells::cues::load(&install, &db) else {
            println!("skip: the effect library does not load");
            return;
        };
        let root = lua_sources::root(&install);
        let dir = std::env::temp_dir().join(format!("of-modfx-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let object = dir.join("object");
        std::fs::create_dir_all(&object).unwrap();
        let tests_path = "object/object_effect_tests.lua";
        let register = lua_sources::EFFECT_REGISTER;
        let Ok(tests_text) = std::fs::read(root.join(tests_path)) else {
            println!("skip: no effect text under {}", root.display());
            return;
        };
        std::fs::write(dir.join(tests_path), &tests_text).unwrap();
        std::fs::write(
            dir.join(register),
            std::fs::read(root.join(register)).unwrap(),
        )
        .unwrap();
        let clean = scan(&art, &dir, &root, &shipped);
        assert_eq!(clean.error, None);
        assert_eq!(clean.effects, Vec::new(), "an unchanged copy lists nothing");
        assert_eq!(clean.cues, Vec::new());

        let doc = FxDoc::scratch("ModListProbe", Some("effect_spell_flare"));
        crate::particles::lua::write_and_verify(&art, &dir, &root, &doc, Some(&shipped)).unwrap();
        crate::luadata::cue::write(&dir, &root, 18, "hit", "ModListProbe").unwrap();
        let listed = scan(&art, &dir, &root, &shipped);
        assert_eq!(listed.error, None);
        assert_eq!(listed.effects.len(), 1, "{:?}", listed.effects);
        assert_eq!(listed.effects[0].name, "ModListProbe");
        assert_eq!(listed.effects[0].kind, Kind::New);
        assert_eq!(listed.effects[0].uses, vec![(18, "hit")]);
        assert_eq!(listed.cues.len(), 1, "{:?}", listed.cues);
        assert_eq!(listed.cues[0].line, 18);
        assert_eq!(listed.cues[0].was.as_deref(), Some("DefaultBlack"));
        assert_eq!(listed.cues[0].now, "ModListProbe");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

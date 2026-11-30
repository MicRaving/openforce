// SPDX-License-Identifier: GPL-3.0-or-later
//! "Export for the original SpellForce": the chosen parts are planned together, checked for
//! colliding paths, and only then written. A collision writes nothing.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::dest::{self, Collision, Planned};
use super::folder::{self, MapIndex};
use super::{gamedata, stub, walk, Level, Note};
use crate::manifest::ModManifest;

/// What to export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parts {
    /// The mod's files under the original's paths.
    pub folder: bool,
    /// Inside the folder part: write DDS for KTX2 and WAV for other sounds.
    pub convert: bool,
    /// `data\GameData.cff` with the mod's data edits.
    pub gamedata: bool,
    /// The SFSF plugin stub.
    pub stub: bool,
}

impl Default for Parts {
    fn default() -> Self {
        Parts {
            folder: true,
            convert: true,
            gamedata: false,
            stub: false,
        }
    }
}

impl Parts {
    pub fn any(&self) -> bool {
        self.folder || self.gamedata || self.stub
    }
}

/// One export request.
#[derive(Clone, Debug)]
pub struct Request {
    pub mod_dir: PathBuf,
    /// The folder the author chose.
    pub out: PathBuf,
    /// The game folder: the original database and the original map names.
    pub install: Option<PathBuf>,
    pub parts: Parts,
}

/// What an export did.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// The files written, relative to the export folder. Empty when refused.
    pub written: Vec<String>,
    /// Files of an earlier export of this mod that this one removed.
    pub removed: Vec<String>,
    pub notes: Vec<Note>,
    /// Colliding paths; non-empty means nothing was written.
    pub collisions: Vec<Collision>,
    /// The text report in the export folder.
    pub report: Option<PathBuf>,
}

impl Outcome {
    pub fn refused(&self) -> bool {
        !self.collisions.is_empty()
    }

    /// One line for a status message.
    pub fn summary(&self) -> String {
        if self.refused() {
            return format!(
                "export refused: {} colliding path(s), nothing written",
                self.collisions.len()
            );
        }
        format!(
            "exported {} file(s) for the original: {} error(s), {} warning(s)",
            self.written.len(),
            super::count(&self.notes, Level::Error),
            super::count(&self.notes, Level::Warning)
        )
    }
}

fn report_name(mod_id: &str) -> String {
    format!("openforce-export-{mod_id}.txt")
}

fn report_text(mod_id: &str, written: &[String], notes: &[Note], gamedata: bool) -> String {
    let mut text = format!(
        "OpenForce export of mod \"{mod_id}\" for the original SpellForce 1.66\n\n\
         The formats match what the original's loaders read; docs/MODDING-COMPAT.md says what\n\
         parts have been seen in the original game. Copy the files into your game folder\n\
         yourself, after backing it up.\n\
         Row ids in brackets are those of docs/MODDING-COMPAT.md.\n\n"
    );
    if gamedata {
        text.push_str(gamedata::SHARE_WARNING);
        text.push_str("\n\n");
    }
    text.push_str(&format!("Files ({}):\n", written.len()));
    for rel in written {
        text.push_str(&format!("  {rel}\n"));
    }
    text.push_str(&format!("\nNotes ({}):\n", notes.len()));
    for note in notes {
        text.push_str(&format!("  {}\n", note.line()));
    }
    text
}

/// Run an export. `Err` is a refusal with one reason (a bad folder, a broken mod, no database);
/// colliding paths come back in the outcome.
pub fn export(request: &Request) -> Result<Outcome, String> {
    if !request.parts.any() {
        return Err("choose at least one part to export".to_string());
    }
    let mod_dir = request.mod_dir.as_path();
    dest::check(&request.out, mod_dir, request.install.as_deref())?;
    let manifest = ModManifest::load(mod_dir)?
        .ok_or_else(|| "the mod folder has no sfmod.json: save the project first".to_string())?;
    let files = walk::files(mod_dir)?;
    let mut outcome = Outcome::default();
    let mut planned = Planned::new();

    if request.parts.folder {
        let maps = request
            .install
            .as_deref()
            .map(MapIndex::of_install)
            .unwrap_or_default();
        let plan = folder::plan(
            &files,
            &folder::Context {
                mod_id: &manifest.id,
                entry_scripts: entry_scripts(&manifest),
                maps: &maps,
                convert: request.parts.convert,
            },
        );
        outcome.notes.extend(plan.notes);
        outcome.collisions.extend(plan.collisions);
        for (rel, file) in plan.files {
            planned.insert(rel, file.bytes);
        }
    }

    let mut wrote_gamedata = false;
    if request.parts.gamedata {
        let overlays = gamedata::overlays(&files)?;
        let (data, notes) = if overlays.is_empty() {
            gamedata::build(&[], &manifest.id, overlays)?
        } else {
            let install = request.install.as_deref().ok_or_else(|| {
                "the GameData.cff part needs the game folder: it merges your own database"
                    .to_string()
            })?;
            gamedata::build(&gamedata::read_base(install)?, &manifest.id, overlays)?
        };
        outcome.notes.extend(notes);
        if !manifest.depends.is_empty() && data.is_some() {
            outcome.notes.push(Note::new(
                Level::Warning,
                "D4",
                gamedata::DESTINATION,
                "only this mod's data edits are in it, not those of the mods it depends on",
            ));
        }
        if let Some(data) = data {
            wrote_gamedata = true;
            let taken = planned
                .keys()
                .find(|k| k.eq_ignore_ascii_case(gamedata::DESTINATION))
                .cloned();
            match taken {
                Some(path) => outcome.collisions.push(Collision {
                    path,
                    why: "the mod ships this file itself and the GameData.cff part writes it"
                        .to_string(),
                }),
                None => {
                    planned.insert(gamedata::DESTINATION.to_string(), data.bytes);
                }
            }
        }
    }

    if request.parts.stub {
        let mut registrations = stub::Registrations::default();
        for file in files.iter().filter(|f| walk::extension(&f.rel) == "lua") {
            stub::scan_script(&file.rel, &walk::read(file)?, &mut registrations);
        }
        let (buildings, notes) = stub::buildings_of(&files, &manifest.id);
        outcome.notes.extend(notes);
        let version = manifest.version.to_string();
        let result = stub::generate(
            &stub::ModInfo {
                id: &manifest.id,
                version: &version,
                author: &manifest.author,
            },
            &registrations,
            &buildings,
        );
        outcome.notes.extend(result.notes);
        if let Some(source) = result.source {
            planned.insert(
                format!("sfsf_stub/{}.cpp", manifest.id),
                source.into_bytes(),
            );
        }
    }

    outcome
        .collisions
        .extend(dest::collisions(&request.out, &manifest.id, &planned)?);
    outcome.notes.sort_by_key(|n| n.level);
    if outcome.refused() {
        return Ok(outcome);
    }
    if planned.is_empty() {
        return Ok(outcome);
    }
    let written: Vec<String> = planned.keys().cloned().collect();
    let report = report_name(&manifest.id);
    planned.insert(
        report.clone(),
        report_text(&manifest.id, &written, &outcome.notes, wrote_gamedata).into_bytes(),
    );
    outcome.removed = dest::write(&request.out, &manifest.id, &planned)?;
    outcome.written = written;
    outcome.report = Some(Path::new(&request.out).join(report));
    Ok(outcome)
}

/// The mod's own entry scripts (`scripts` and `addons` of the manifest), lower case.
pub fn entry_scripts(manifest: &ModManifest) -> BTreeSet<String> {
    manifest
        .scripts
        .iter()
        .map(|s| s.script.to_ascii_lowercase())
        .chain(
            manifest
                .addons
                .iter()
                .map(|a| a.script.to_ascii_lowercase()),
        )
        .collect()
}

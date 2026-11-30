// SPDX-License-Identifier: GPL-3.0-or-later
//! The tuning layer a mod contributes (round 47, `docs/MODS.md` 6).
//!
//! A mod may carry `tuning.conf` beside its `sfmod.json`. The file uses the format of
//! [`sf_config`] (the same `section.key = value` lines the player's file has), and it is read in the
//! mod's load order: a later mod's value beats an earlier one's, exactly like the `data/*.json`
//! overlays of [`crate::textoverlay`].
//!
//! This module only **collects** the layers: it does not parse or validate them. Parsing belongs to
//! [`sf_config`], so one place decides what a line means, and an unknown key or a wrong value is the
//! one warning that place emits. A file that is too large or unreadable is left out with a note
//! (a mod with a broken tuning file still loads its data and scripts).

use crate::loadorder::LoadPlan;
use crate::modfiles::ModFiles;
use sf_config::Layer;

/// The file name inside a mod folder.
pub const TUNING_FILE: &str = sf_config::FILE_NAME;

/// The largest `tuning.conf` this loader reads. Real files are a few hundred bytes; the bound keeps
/// a corrupt or hostile path from driving an allocation (`AGENTS.md`, rule "No panics on input").
pub const TUNING_MAX_BYTES: u64 = 256 * 1024;

/// The layers, in load order, and what was skipped.
#[derive(Clone, Debug, Default)]
pub struct TuningLayers {
    /// Each mod's layer, the first-loaded first.
    pub layers: Vec<Layer>,
    /// Notes for the run log (a file that was too large or could not be read).
    pub notes: Vec<String>,
}

impl TuningLayers {
    /// Whether no mod carries a tuning file.
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// The ids of the mods that carry one, in load order.
    pub fn mod_ids(&self) -> Vec<&str> {
        self.layers
            .iter()
            .filter_map(|layer| match &layer.origin {
                sf_config::Origin::Mod { id, .. } => Some(id.as_str()),
                sf_config::Origin::User(_) => None,
            })
            .collect()
    }
}

/// Read every planned mod's `tuning.conf`.
pub fn layers(plan: &LoadPlan) -> TuningLayers {
    let mut out = TuningLayers::default();
    for planned in &plan.mods {
        // The folder's or the package's file, read the same way for both (`crate::modfiles`).
        let read = ModFiles::open(&planned.directory)
            .and_then(|files| files.read_limited(TUNING_FILE, TUNING_MAX_BYTES));
        let bytes = match read {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(e) => {
                out.notes
                    .push(format!("mod \"{}\": {e} (ignored)", planned.id));
                continue;
            }
        };
        let text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => {
                out.notes.push(format!(
                    "mod \"{}\": {TUNING_FILE} is not UTF-8 (ignored)",
                    planned.id
                ));
                continue;
            }
        };
        out.layers
            .push(Layer::of_mod(&planned.id, &planned.directory, text));
    }
    out
}

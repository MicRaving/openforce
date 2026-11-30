// SPDX-License-Identifier: GPL-3.0-or-later
//! The cutscene cue on the presentation side: which trigger asked for a cutscene, and the file
//! that trigger named.
//!
//! The **mapping** is not here. It belongs to the game, and it lives in
//! `sf_script::cutscene_cue`, which is the layer that knows the campaign table and the script
//! conditions. This module is the renderer's half of the seam: it takes a *resolved* cue - the
//! trigger's own identifier and the path the engine opens - and carries it into the
//! presentation, so a run report can say **which cutscene** was shown and **what asked for
//! it** rather than only how many frames were drawn.
//!
//! The path is the engine's own form, `videos\intro2`, so the cue is the same string the
//! shipped binary opens and the same one a report should print.

use crate::error::{err, ErrorKind, R};

/// A cutscene the presentation side was asked to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutsceneCue {
    trigger: String,
    relative_path: String,
    stem: String,
}

impl CutsceneCue {
    /// A cue from the trigger's own identifier and the path that trigger named.
    ///
    /// Both are required: a cue with no trigger cannot be reported against, and a cue with no
    /// file name is not a cue. An empty one is refused by name rather than carried as a
    /// half-built cue.
    pub fn new(trigger: impl Into<String>, relative_path: impl Into<String>) -> R<Self> {
        let trigger = trigger.into();
        let relative_path = relative_path.into();
        if trigger.trim().is_empty() {
            return Err(err(
                ErrorKind::Schema,
                "a cutscene cue needs the trigger that asked for it",
            ));
        }
        let stem = file_stem(&relative_path);
        if stem.is_empty() {
            return Err(err(
                ErrorKind::Schema,
                format!("a cutscene cue needs a file name: {relative_path}"),
            ));
        }
        if !stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(err(
                ErrorKind::Schema,
                format!("a cutscene cue needs a file name, not a sentence: {relative_path}"),
            ));
        }
        Ok(Self {
            trigger,
            relative_path,
            stem,
        })
    }

    /// The trigger's own identifier (`campaign:1:intro`, `credits`, `prelude`).
    pub fn trigger(&self) -> &str {
        &self.trigger
    }

    /// The path the engine opens, relative to the data root (`videos\intro2`).
    pub fn relative_path(&self) -> &str {
        &self.relative_path
    }

    /// The file's stem (`intro2`).
    pub fn stem(&self) -> &str {
        &self.stem
    }

    /// One line for a report: the trigger, then the file.
    pub fn line(&self) -> String {
        format!("{} -> {}", self.trigger, self.relative_path)
    }
}

/// The stem of a path: the file name without its directory and without a `.bik` extension.
///
/// The engine's paths use a backslash; a slash is accepted too, because a caller that read
/// the path out of a listing sees whichever separator the filesystem used.
fn file_stem(path: &str) -> String {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path).trim();
    match name.rsplit_once('.') {
        Some((stem, extension)) if extension.eq_ignore_ascii_case("bik") => stem.to_string(),
        _ => name.to_string(),
    }
}

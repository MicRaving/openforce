// SPDX-License-Identifier: GPL-3.0-or-later
//! The layers, their precedence and the determinism rule.
//!
//! A run resolves: **registry default ← each enabled mod in load order ← the user file**. A later
//! layer beats an earlier one, and the user file beats a mod for the keys the user file may set
//! (`docs/MODS.md` 6.1). Where a key comes from does not matter to a consumer: it reads a
//! [`crate::Config`], which always holds a value for every key.
//!
//! # The determinism rule, enforced here
//!
//! A [`crate::Scope::Rules`] key is a value the simulation reads. It may come from a **mod** and
//! from nothing else: a replay or save names its mods, so the rules stay the same when the same
//! replay is played again, while a player's local file cannot change them between two runs of it.
//! A user-file attempt is reported as a [`Diagnostic`] and skipped; it is not a hard error, because
//! the user file is hand-edited and the run should still start.

use crate::keys::{Key, Scope};
use crate::parse::parse_layer_in;
use crate::values::{Config, Value};
use std::path::{Path, PathBuf};

/// Where one layer comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The player's file (`%LOCALAPPDATA%\OpenForce\tuning.conf`, `--tuning` or `OPENFORCE_TUNING`).
    User(PathBuf),
    /// One enabled mod's `tuning.conf`, with the mod's id.
    Mod {
        /// The mod's id, as `mods.json` names it.
        id: String,
        /// The mod's folder.
        path: PathBuf,
    },
}

impl Origin {
    /// A short source label for a warning.
    pub fn label(&self) -> String {
        match self {
            Origin::User(path) => path.display().to_string(),
            Origin::Mod { id, path } => format!("mod \"{id}\" ({})", path.display()),
        }
    }

    /// Whether this is the player's own file (the one that may not set rules).
    pub fn is_user(&self) -> bool {
        matches!(self, Origin::User(_))
    }
}

/// One layer: its origin and its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layer {
    /// Who wrote it.
    pub origin: Origin,
    /// What it says.
    pub text: String,
}

impl Layer {
    /// A mod layer.
    pub fn of_mod(id: &str, directory: &Path, text: String) -> Layer {
        Layer {
            origin: Origin::Mod {
                id: id.to_string(),
                path: directory.to_path_buf(),
            },
            text,
        }
    }

    /// The player's layer.
    pub fn of_user(path: &Path, text: String) -> Layer {
        Layer {
            origin: Origin::User(path.to_path_buf()),
            text,
        }
    }
}

/// One value a layer actually set (for a report, never for behaviour).
#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    /// The key.
    pub key: Key,
    /// What it was set to.
    pub value: Value,
    /// Which layer set it.
    pub origin: Origin,
}

/// A warning: a line, a key or a scope rule that did nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// The file (or the mod) the warning is about.
    pub source: String,
    /// The 1-based line, or `0` for a whole-layer note.
    pub line: usize,
    /// What happened, in one sentence.
    pub message: String,
}

impl Diagnostic {
    fn at(origin: &Origin, line: usize, message: String) -> Diagnostic {
        Diagnostic {
            source: origin.label(),
            line,
            message,
        }
    }

    /// `file:line: message`, the shape a log line takes.
    pub fn render(&self) -> String {
        if self.line == 0 {
            format!("{}: {}", self.source, self.message)
        } else {
            format!("{}:{}: {}", self.source, self.line, self.message)
        }
    }
}

/// The outcome: the values, what was applied, and what was refused.
#[derive(Clone, Debug)]
pub struct Resolution {
    /// The values every consumer reads.
    pub config: Config,
    /// Warnings, in layer then line order.
    pub diagnostics: Vec<Diagnostic>,
    /// The values that were actually set, in layer then line order.
    pub applied: Vec<Applied>,
}

impl Resolution {
    /// The number of values the layers set (the rest are defaults).
    pub fn applied_count(&self) -> usize {
        self.applied.len()
    }

    /// The applied values as a report body (`key = value (source)`), one per line.
    pub fn applied_report(&self) -> String {
        self.applied
            .iter()
            .map(|a| {
                format!(
                    "{} = {} ({})",
                    a.key.path(),
                    a.value.render(),
                    a.origin.label()
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Resolve the layers in the order they are given (the caller puts the user file last).
pub fn resolve(layers: &[Layer]) -> Resolution {
    resolve_in(layers, crate::keys::KEY_SLICES)
}

/// [`resolve`] against any key slices (a test's small registry, the real one).
pub fn resolve_in(layers: &[Layer], sections: &[&[Key]]) -> Resolution {
    let mut config = Config::defaults();
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut applied: Vec<Applied> = Vec::new();

    for layer in layers {
        let (settings, problems) = parse_layer_in(&layer.text, sections);
        for problem in problems {
            diagnostics.push(Diagnostic::at(&layer.origin, problem.line, problem.message));
        }
        for setting in settings {
            if layer.origin.is_user() && setting.key.scope == Scope::Rules {
                diagnostics.push(Diagnostic::at(
                    &layer.origin,
                    setting.line,
                    format!(
                        "\"{}\" is a game rule; only a mod may set it (ignored)",
                        setting.key.path()
                    ),
                ));
                continue;
            }
            if config.set(setting.key, setting.value.clone()) {
                applied.push(Applied {
                    key: setting.key,
                    value: setting.value,
                    origin: layer.origin.clone(),
                });
            } else {
                diagnostics.push(Diagnostic::at(
                    &layer.origin,
                    setting.line,
                    format!(
                        "\"{}\" was refused: wrong kind or length",
                        setting.key.path()
                    ),
                ));
            }
        }
    }

    Resolution {
        config,
        diagnostics,
        applied,
    }
}

/// The rule in one line, carried on reports.
pub const RESOLVE_RULE: &str =
    "registry default <- each enabled mod in load order <- the user file; a Rules key may only come from a mod";

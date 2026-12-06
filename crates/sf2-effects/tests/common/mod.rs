// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared corpus plumbing: the install mount and the per-format tally the tests report with.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The Gold install, when `SPELLFORCE2_INSTALL` names one.
pub fn install() -> Option<PathBuf> {
    from_env("SPELLFORCE2_INSTALL")
}

/// The Faith in Destiny install (loose files), when `SPELLFORCE2_FID_INSTALL` names one.
pub fn fid_install() -> Option<PathBuf> {
    from_env("SPELLFORCE2_FID_INSTALL")
}

/// The Demons of the Past install (loose files), when `SPELLFORCE2_DOTP_INSTALL` names one.
pub fn dotp_install() -> Option<PathBuf> {
    from_env("SPELLFORCE2_DOTP_INSTALL")
}

fn from_env(name: &str) -> Option<PathBuf> {
    let raw = std::env::var(name).ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

/// Mount the PAKs of an install (`base/pak`, `addon1/pak`, `addon2/pak`, `pak`) and its loose tree,
/// which the engine searches first (`SF2-PAK-MOUNT`).
pub fn mount(install: &Path) -> sf2_pak::Mount {
    let mut mount = sf2_pak::Mount::new();
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
        let path = install.join(dir);
        if path.is_dir() {
            mount
                .mount_dir(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
    mount.mount_loose(install);
    mount
}

/// A per-format tally.
#[derive(Default)]
pub struct Tally {
    pub files: usize,
    pub closed: usize,
    pub failed: BTreeMap<String, usize>,
    pub examples: Vec<String>,
    pub notes: BTreeMap<String, usize>,
}

impl Tally {
    pub fn ok(&mut self) {
        self.files += 1;
        self.closed += 1;
    }

    pub fn fail(&mut self, reason: String, example: String) {
        self.files += 1;
        *self.failed.entry(reason).or_default() += 1;
        if self.examples.len() < 12 {
            self.examples.push(example);
        }
    }

    pub fn note(&mut self, what: String) {
        *self.notes.entry(what).or_default() += 1;
    }

    pub fn report(&self, name: &str) {
        println!(
            "\n{name}: {} files, {} closed, {} failed",
            self.files,
            self.closed,
            self.files - self.closed
        );
        for (reason, count) in &self.failed {
            println!("   failed {count:>5}  {reason}");
        }
        for example in &self.examples {
            println!("      e.g. {example}");
        }
        for (note, count) in &self.notes {
            println!("   note   {count:>5}  {note}");
        }
    }
}

/// Every file under `root` whose extension matches, as `(path, lower-case relative name)`.
pub fn files_with(root: &Path, extension: &str) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    walk(root, extension, root, &mut out);
    out.sort();
    out
}

fn walk(dir: &Path, extension: &str, root: &Path, out: &mut Vec<(PathBuf, String)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, extension, root, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(extension))
        {
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            out.push((path, relative));
        }
    }
}

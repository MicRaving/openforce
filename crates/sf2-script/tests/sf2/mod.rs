// SPDX-License-Identifier: GPL-3.0-or-later
//! One SpellForce 2 install as a read-only file tree, for this crate's corpus tests.
//!
//! An install is what the engine sees: every loose file under the root **first**, then its
//! `*.pak` archives under `<root>\<addon>\pak` (later archives overriding earlier ones by name).
//! That order is the engine's own (`SF2-PAK-MOUNT`, `src: 0x0044AEE0 [decomp]`: it opens the real
//! file and falls back to the pak system only when that open fails), and `sf2-pak` is the one
//! reader that implements it (`Mount::mount_loose` + `Mount::read`), so this module only adds the
//! Windows path spelling below and a name listing for discovery.
//!
//! A script reaches a file by a case-insensitive Windows path (`base\script\gds\GdsBase.lua`),
//! so a lookup lower-cases the separator-normalised path and drops a component's trailing
//! spaces and dots — which is what the Windows file API does: Faith in Destiny's
//! `P504_The_Wasteland_Of_Sorrows_ScriptList.lua` names `"Patrols_WS.lua "` with a trailing
//! space and the original engine's `dofile` opens it (measured 2026-11-24).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sf2_pak::{Archive, Mount, Source};

/// The spelling a script uses, as a lookup key: backslashes, lower case, no trailing spaces or
/// dots in a component (the Windows path rule).
pub fn normalise(path: &str) -> String {
    let mut s = path.replace('/', "\\");
    while let Some(rest) = s.strip_prefix(".\\") {
        s = rest.to_string();
    }
    s.split('\\')
        .map(|part| part.trim_end_matches([' ', '.']))
        .collect::<Vec<_>>()
        .join("\\")
        .to_ascii_lowercase()
}

/// A precompiled chunk: every Lua version signs one with `\x1bLua` followed by its format
/// letter (`LuaP` is 5.0's). The 5.0 entry point loads it (`sf_lua::load50`).
pub fn is_bytecode(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x1bLua")
}

/// One install: `sf2-pak`'s mount (loose files first, then the archives in name order), plus the
/// loose names for discovery.
pub struct Layer {
    mount: Mount,
    loose: BTreeMap<String, PathBuf>,
}

impl Layer {
    /// Mount `root`: every `*.pak` under `<root>\<dir>\pak` and `<root>\pak` (ascending, so a
    /// later archive overrides an earlier one) on top of the install's loose tree.
    pub fn open(root: &Path) -> Layer {
        let mut pak_paths: Vec<PathBuf> = Vec::new();
        let mut subdirs: Vec<PathBuf> = vec![root.to_path_buf()];
        if let Ok(entries) = std::fs::read_dir(root) {
            for entry in entries.flatten() {
                if entry.path().is_dir() {
                    subdirs.push(entry.path());
                }
            }
        }
        for dir in subdirs {
            let paks = dir.join("pak");
            let Ok(files) = std::fs::read_dir(&paks) else {
                continue;
            };
            for f in files.flatten() {
                let path = f.path();
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("pak"))
                {
                    pak_paths.push(path);
                }
            }
        }
        pak_paths.sort();
        let mut mount = Mount::new();
        for path in pak_paths {
            if let Ok(archive) = Archive::open(path) {
                mount.mount(archive);
            }
        }
        // The engine's order: a real file wins over every archive (`SF2-PAK-MOUNT`).
        mount.mount_loose(root);
        let mut loose = BTreeMap::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(rel) = path.strip_prefix(root) {
                    loose.insert(normalise(&rel.to_string_lossy()), path);
                }
            }
        }
        Layer { mount, loose }
    }

    /// The bytes of `path`, as the engine opens it: the loose file first, then the archives.
    pub fn get(&mut self, path: &str) -> Option<Vec<u8>> {
        self.mount.read(&normalise(path)).ok()
    }

    /// Where `path` resolves: `"loose"`, `"pak"`, or `"missing"` (`SF2-PAK-MOUNT`).
    pub fn source(&self, path: &str) -> &'static str {
        match self.mount.source(&normalise(path)) {
            Some(Source::Loose(_)) => "loose",
            Some(Source::Pak(_, _)) => "pak",
            None => "missing",
        }
    }

    /// Every path the layer can reach, once, in sorted order: the archives' names and the loose
    /// tree's.
    pub fn names(&self) -> Vec<String> {
        let mut all: BTreeSet<String> = self.loose.keys().cloned().collect();
        all.extend(self.mount.keys().into_iter().map(str::to_string));
        all.into_iter().collect()
    }
}

/// The three installs. `SPELLFORCE2_INSTALL` names the Gold root; `SPELLFORCE2_FID` and
/// `SPELLFORCE2_DOTP` override the sibling paths.
pub struct Installs {
    pub gold: PathBuf,
    pub fid: Option<PathBuf>,
    pub dotp: Option<PathBuf>,
}

impl Installs {
    pub fn from_env() -> Option<Installs> {
        let gold = std::env::var_os("SPELLFORCE2_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())?;
        let sibling = |env: &str| -> Option<PathBuf> {
            std::env::var_os(env)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
        };
        let fid = sibling("SPELLFORCE2_FID");
        let dotp = sibling("SPELLFORCE2_DOTP");
        let parent = gold.parent().map(Path::to_path_buf);
        Some(Installs {
            fid: fid
                .or_else(|| {
                    parent
                        .as_deref()
                        .map(|p| p.join("Spellforce 2 - Faith in Destiny"))
                })
                .filter(|p| p.is_dir()),
            dotp: dotp
                .or_else(|| {
                    parent
                        .as_deref()
                        .map(|p| p.join("SpellForce 2 - Demons of the Past"))
                })
                .filter(|p| p.is_dir()),
            gold,
        })
    }
}

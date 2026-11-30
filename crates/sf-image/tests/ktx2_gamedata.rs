// SPDX-License-Identifier: GPL-3.0-or-later
//! Every converted KTX2 in the game folder (`textures` and `textures_hd`) parses and yields a
//! full level chain. The folder is `OPENFORCE_GAMEDATA`, else the shard that holds a conversion
//! (`SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS`, loose `textures` / `textures_hd` folders); the
//! player's per-user cache is never read, and the test skips when neither names a folder (owner
//! row 2026-11-25: a test routine works in its shard).
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use sf_image::ktx2::{full_level_count, Ktx2Image};
use std::path::{Path, PathBuf};

/// The curated folder this test may read: `OPENFORCE_GAMEDATA`, else a shard with a conversion.
fn gamedata() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("OPENFORCE_GAMEDATA").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p)).filter(|p| holds(p));
    }
    for var in ["SPELLFORCE_INSTALL", "SPELLFORCE_CORPUS"] {
        let Some(root) = std::env::var_os(var)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            continue;
        };
        for candidate in [root.clone(), root.join("gamedata")] {
            if holds(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Whether `dir` holds a converted texture tier (loose; a `.ofpak` is not walked here).
fn holds(dir: &Path) -> bool {
    dir.join("textures").is_dir() || dir.join("textures_hd").is_dir()
}

#[test]
#[ignore = "heavy: walks every converted KTX2 file, about 2 min"]
fn every_converted_ktx2_parses_with_levels() {
    let Some(root) = gamedata() else {
        eprintln!(
            "skipped: no curated game folder with converted textures (name one with \
             OPENFORCE_GAMEDATA, or put a conversion in the shard of SPELLFORCE_INSTALL / \
             SPELLFORCE_CORPUS)"
        );
        return;
    };
    let mut checked = 0usize;
    let mut bad = Vec::new();
    for sub in ["textures", "textures_hd"] {
        let Ok(entries) = std::fs::read_dir(root.join(sub)) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("ktx2") {
                continue;
            }
            checked += 1;
            let name = format!("{sub}/{}", path.file_name().unwrap().to_string_lossy());
            let bytes = match std::fs::read(&path) {
                Ok(b) => b,
                Err(e) => {
                    bad.push(format!("{name}: read {e}"));
                    continue;
                }
            };
            match Ktx2Image::parse(&bytes) {
                Err(e) => bad.push(format!("{name}: {e}")),
                Ok(image) => {
                    let blocks = image.clone().into_block_image();
                    if image.levels.is_empty() || blocks.levels.is_empty() {
                        bad.push(format!("{name}: zero levels"));
                    } else if image.levels.len() as u32
                        > full_level_count(image.width, image.height)
                    {
                        bad.push(format!("{name}: more levels than the size allows"));
                    }
                }
            }
        }
    }
    eprintln!("ktx2 gamedata: {checked} files checked, {} bad", bad.len());
    assert!(bad.is_empty(), "{} failing:\n{}", bad.len(), bad.join("\n"));
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! `cargo xtask scenarios --packed`: a scratch install in the layout the setup writes - the
//! `.ofpak` archives only (`base.ofpak`, `videos.ofpak`, `textures.ofpak`, `map.ofpak`) beside
//! `data/`, `script/` and the exes, with no `pak/` and no loose converted folder.
//!
//! The scenario suite normally plays with `SPELLFORCE_CORPUS` set, so every read takes the
//! unpacked dev tree - and a packed install's own paths (the base pack, `videos.ofpak`, the
//! converted folder's packs) are never exercised. This module builds a real one with the real
//! setup (`openforce-setup --run --original <dev install> --location target/packed-install`),
//! cached under `target/` and rebuilt only when its inputs change: the setup programme, the
//! original's PAK archives, `GameData.cff` and the cutscene converted for the run.
//!
//! The first build is the only slow one (the PAK entries packed, the textures converted, one
//! cutscene encoded: about ten minutes on the owner's machine); a cached run starts in seconds.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

/// Where the scratch install lives under `target/`.
pub const INSTALL_DIR: &str = "packed-install";
/// The stamp recording the inputs the install was built from.
pub const STAMP: &str = "packed-install.stamp";
/// The cutscene the install-path scenarios need (the campaign intro, `new_game`'s Video state).
pub const CUTSCENE: &str = "intro";

fn target_dir(rust_root: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| rust_root.join("target"))
}

/// The dev install the scratch is built from: `SPELLFORCE_INSTALL`, else the sibling
/// `game_data/gamefiles_shard`.
fn original_install(rust_root: &Path) -> Option<PathBuf> {
    let have = std::env::var_os("SPELLFORCE_INSTALL")
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    have.or_else(|| {
        let tree = rust_root.parent()?;
        Some(tree.join("game_data").join("gamefiles_shard")).filter(|p| p.is_dir())
    })
}

fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// A cheap description of everything the scratch install depends on: the setup programme, the
/// original's PAK archives (name, size, write time), `GameData.cff` and the converted cutscene.
/// A change in any of them rebuilds; the install's own incremental stages then redo only the
/// work that input made stale.
fn signature(original: &Path, setup: &Path) -> String {
    let stamp_of = |path: &Path| -> String {
        match std::fs::metadata(path) {
            Ok(meta) => {
                let secs = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                format!("{}:{}", meta.len(), secs)
            }
            Err(_) => "absent".to_string(),
        }
    };
    let mut out = format!("layout:packed-1\nsetup:{}\n", stamp_of(setup));
    let mut paks: Vec<PathBuf> = std::fs::read_dir(original.join("pak"))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
                .collect()
        })
        .unwrap_or_default();
    paks.sort();
    for pak in paks {
        out.push_str(&format!(
            "pak:{}:{}\n",
            pak.file_name().unwrap_or_default().to_string_lossy(),
            stamp_of(&pak)
        ));
    }
    out.push_str(&format!(
        "cff:{}\n",
        stamp_of(&original.join("data").join("GameData.cff"))
    ));
    out.push_str(&format!(
        "cutscene:{}\n",
        stamp_of(&original.join("videos").join(format!("{CUTSCENE}.bik")))
    ));
    out
}

/// The scratch install, built when its inputs changed. `Err` is a stated failure (the setup did
/// not build, or exited non-zero) - never a silent skip: this mode exists to play the install
/// path, so no install means no pass.
pub fn ensure(rust_root: &Path) -> Result<PathBuf, String> {
    let original = original_install(rust_root).ok_or_else(|| {
        "no dev install (SPELLFORCE_INSTALL or game_data/gamefiles_shard)".to_string()
    })?;
    let target = target_dir(rust_root);
    let install = target.join(INSTALL_DIR);
    let setup = target.join("release").join(exe_name("openforce-setup"));
    println!("[packed] building the setup programme ...");
    let built = Command::new("cargo")
        .args(["build", "--release", "-p", "openforce-setup"])
        .current_dir(rust_root)
        .status()
        .map_err(|e| format!("cannot run cargo: {e}"))?;
    if !built.success() {
        return Err("cannot build openforce-setup".to_string());
    }
    let wanted = signature(&original, &setup);
    let stamp_path = target.join(STAMP);
    let cached = install.join(sf_assets::gamedata::BASE_PACK).is_file()
        && install.join(sf_assets::gamedata::VIDEOS_PACK).is_file()
        && std::fs::read_to_string(&stamp_path).is_ok_and(|have| have == wanted);
    if cached {
        println!(
            "[packed] install kept: {} (its inputs are unchanged)",
            install.display()
        );
        return Ok(install);
    }
    println!(
        "[packed] building the install in {} from {} (first time: about ten minutes; the \
         cutscene is the long stage)",
        install.display(),
        original.display()
    );
    let status = Command::new(&setup)
        .arg("--run")
        .arg("--original")
        .arg(&original)
        .arg("--location")
        .arg(&install)
        .args([
            "--no-upscale",
            "--no-models",
            "--no-faces",
            "--no-audio",
            "--no-settings",
            "--cutscene",
            CUTSCENE,
        ])
        .current_dir(rust_root)
        .status()
        .map_err(|e| format!("cannot run {}: {e}", setup.display()))?;
    if !status.success() {
        return Err(format!(
            "the setup did not finish the scratch install ({status}); its log is above"
        ));
    }
    if !install.join(sf_assets::gamedata::BASE_PACK).is_file() {
        return Err(format!(
            "the setup finished but {} holds no {}",
            install.display(),
            sf_assets::gamedata::BASE_PACK
        ));
    }
    std::fs::write(&stamp_path, wanted)
        .map_err(|e| format!("cannot write {}: {e}", stamp_path.display()))?;
    Ok(install)
}

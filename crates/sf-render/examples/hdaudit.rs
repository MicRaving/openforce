// SPDX-License-Identifier: GPL-3.0-or-later
//! Which install textures draw their HD copy and which do not (lane hdload30's audit).
//!
//! `hdaudit` walks every texture file the install ships (`SPELLFORCE_CORPUS/texture`), asks the
//! renderer's lookup (`Art::texture`) with HD on, and reports every stem an HD copy exists for
//! (whether in `textures_hd` or as a `_l<N>` level) that the lookup did not take, with the sizes.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::Art;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set")))
}

fn main() {
    let install = env_path("SPELLFORCE_INSTALL");
    let corpus = env_path("SPELLFORCE_CORPUS");
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).expect("cff");
    let art = Art::open(&install, &db).expect("art");
    let dir = sf_assets::GamedataDir::at(env_path("OPENFORCE_GAMEDATA"));
    art.set_curated_textures(Some(dir.clone()));
    art.set_hd_textures(true);
    art.set_streaming(false);
    // The HD stems, read straight from the pack through the same sources the game uses.
    let sources = dir.sources();
    let hd: BTreeSet<String> =
        sf_assets::curated_textures::stems_in_sources(&sources, "textures_hd")
            .into_iter()
            .collect();
    let converted: BTreeSet<String> =
        sf_assets::curated_textures::stems_in_sources(&sources, "textures")
            .into_iter()
            .collect();
    println!("hd stems {} converted stems {}", hd.len(), converted.len());
    // Every texture the install ships, by stem.
    let mut stems: BTreeSet<String> = BTreeSet::new();
    for entry in std::fs::read_dir(corpus.join("texture")).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if let Some((stem, _)) = name.rsplit_once('.') {
            if !stem.is_empty() {
                stems.insert(stem.to_string());
            }
        }
    }
    println!("install texture stems {}", stems.len());
    // Map: HD stem -> (width, height) from the KTX2 header, no inflate.
    let mut hd_shape: HashMap<String, (u32, u32)> = HashMap::new();
    for stem in &hd {
        let path = dir.hd_texture(stem);
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok((_, w, h, _)) = sf_image::probe_ktx2_shape_alpha(&bytes) {
                hd_shape.insert(stem.clone(), (w, h));
            }
        }
    }
    let mut wrong: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut ok = 0usize;
    let mut no_hd = 0usize;
    for stem in &stems {
        // Does an HD copy exist for this stem or any of its levels?
        let has = hd.contains(stem) || (1..=12).any(|l| hd.contains(&format!("{stem}_l{l}")));
        if !has {
            no_hd += 1;
            continue;
        }
        match art.texture(stem) {
            Some(data) => {
                let chosen = data.name.to_ascii_lowercase();
                let chosen_stem = chosen.rsplit_once('.').map_or(chosen.as_str(), |(s, _)| s);
                let from_hd = chosen_stem == stem || hd.contains(chosen_stem);
                if !from_hd {
                    let want = hd_shape
                        .get(stem)
                        .map(|(w, h)| format!("{w}x{h}"))
                        .unwrap_or_else(|| {
                            (1..=12)
                                .rev()
                                .find_map(|l| hd_shape.get(&format!("{stem}_l{l}")))
                                .map(|(w, h)| format!("{w}x{h} (a level)"))
                                .unwrap_or_else(|| "-".into())
                        });
                    wrong.push(format!(
                        "{stem:<52} chose {:<44} {w}x{h} (HD copy {want})",
                        data.name,
                        w = data.width,
                        h = data.height
                    ));
                } else if let Some((w, h)) = hd_shape.get(chosen_stem) {
                    if data.width != *w || data.height != *h {
                        wrong.push(format!(
                            "{stem:<52} chose {:<44} {}x{} (HD copy {w}x{h})",
                            data.name, data.width, data.height
                        ));
                    } else {
                        ok += 1;
                    }
                } else {
                    ok += 1;
                }
            }
            None => missing.push(stem.clone()),
        }
    }
    println!(
        "ok {ok}, HD copy not taken {n}, not resolved {m}, no HD copy {no_hd}",
        n = wrong.len(),
        m = missing.len()
    );
    for line in &wrong {
        println!("NOT-HD  {line}");
    }
    for line in &missing {
        println!("MISSING {line}");
    }
    // The CPU-texel lookup (`Art::decoded_texture`, ASSETS-02-R28): an HD copy the GPU path takes
    // must be the size this lookup decodes too, or the effect atlas / sky / water / minimap draws
    // the shipped picture while the world draws the HD one.
    let mut wrong = Vec::new();
    let mut missing = Vec::new();
    let (mut ok, mut no_hd) = (0usize, 0usize);
    for stem in &stems {
        let has = hd.contains(stem) || (1..=12).any(|l| hd.contains(&format!("{stem}_l{l}")));
        if !has {
            no_hd += 1;
            continue;
        }
        match art.decoded_texture(stem) {
            Some(data) => {
                // The lookup reads the stem's own HD copy; a ground the folder holds only as a
                // chart level would legitimately decode the shipped file, so only a stem with an
                // own copy is compared.
                match hd_shape.get(stem).copied() {
                    Some((w, h)) if data.width != w || data.height != h => wrong.push(format!(
                        "{stem:<52} decoded {}x{} (HD copy {w}x{h})",
                        data.width, data.height
                    )),
                    _ => ok += 1,
                }
            }
            None => missing.push(stem.clone()),
        }
    }
    println!(
        "decoded: ok {ok}, a shipped size under an HD copy {n}, not resolved {m}, no HD copy {no_hd}",
        n = wrong.len(),
        m = missing.len()
    );
    for line in &wrong {
        println!("NOT-HD  {line}");
    }
    for line in &missing {
        println!("MISSING {line}");
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The weather orchestrator's climate classifier on the real maps (RENDER-03-09, ours):
//! prints what each map's own ground palette allows, so the review reads the shares the
//! thresholds decide with. Skips without the corpus.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use sf_render::{build_live_scene_with, world_from_map_file, Art, LiveArt};
use std::path::{Path, PathBuf};

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn print_map(root: &Path, dir: &str, label: &str) {
    let path = root.join("map/campaign").join(dir);
    if !path.is_file() {
        eprintln!("{label}: not shipped in this corpus");
        return;
    }
    let Ok(world) = world_from_map_file(&path) else {
        eprintln!("{label}: the map did not load");
        return;
    };
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        eprintln!("{label}: skipped, no install");
        return;
    };
    let Ok(doc) = sf_map::MapDocument::load(&path) else {
        eprintln!("{label}: the map did not parse");
        return;
    };
    let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
        eprintln!("{label}: the game data did not load");
        return;
    };
    let Ok(art) = Art::open(&install, &db) else {
        eprintln!("{label}: the art did not open");
        return;
    };
    let live_art = LiveArt::from_map(&art, &doc);
    let Ok(live) = build_live_scene_with(&world, None, Some(&live_art)) else {
        eprintln!("{label}: the scene did not build");
        return;
    };
    let note = live
        .scene
        .notes
        .iter()
        .find(|note| note.contains("climate"))
        .map(String::as_str)
        .unwrap_or("");
    let roulette = doc
        .views
        .byte_list
        .as_ref()
        .map(|slots| {
            format!(
                "{} slots {:?} (sum {})",
                slots.count(),
                slots.values,
                slots.total()
            )
        })
        .unwrap_or_else(|| "no byte list".to_string());
    eprintln!("{label}: {note}; the weather roulette: {roulette}");
}

#[test]
fn the_maps_read_their_climates() {
    let Some(root) = corpus() else {
        eprintln!("skipped: no corpus");
        return;
    };
    print_map(&root, "000_Greyfell.map", "Greyfell");
    print_map(&root, "001_liannon.map", "Liannon");
    print_map(&root, "006_icegate_marsh.map", "Icegate Marsh");
    print_map(&root, "019_the_rift.map", "The Rift");
    print_map(&root, "005_wildland_pass.map", "Wildland Pass");
}

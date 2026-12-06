// SPDX-License-Identifier: GPL-3.0-or-later
//! What the built scene's textures are, by class, with HD on and off (lane hdload30's table).
//!
//! `scenetex [map]` with `SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS` set and `OPENFORCE_GAMEDATA`
//! naming the converted game folder. Builds the live scene of a map and prints, per class, the
//! count and the total texels/bytes of the textures the scene holds, plus the largest ones.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::footprint::FootprintCatalog;
use sf_game::{JobTable, MapGrid, World};
use sf_render::{build_live_scene_with, Art, LiveArt};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set")))
}

/// The class of a texture stem as the HD packs group them.
fn class_of(stem: &str) -> &'static str {
    let s = stem.to_ascii_lowercase();
    for (prefix, class) in [
        ("landscape_island", "ground"),
        ("landscape_", "landscape_other"),
        ("building_", "building"),
        ("figure_", "figure"),
        ("equipment_", "equipment"),
        ("armor_", "equipment"),
        ("hero_", "equipment"),
        ("worlditem_", "worlditem"),
        ("nature_", "nature"),
        ("effect_", "effect"),
        ("ui_", "ui"),
        ("font_", "font"),
        ("wm_", "water"),
        ("sky_", "sky"),
        ("editor_", "editor"),
        ("dloot_", "dloot"),
    ] {
        if s.starts_with(prefix) {
            return class;
        }
    }
    "other"
}

fn main() {
    let install = env_path("SPELLFORCE_INSTALL");
    let corpus = env_path("SPELLFORCE_CORPUS");
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).expect("cff");
    let map_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| corpus.join("map/campaign/000_Greyfell.map"));
    let hd = std::env::var("HD").map_or(true, |v| v != "0");
    let art = Art::open(&install, &db).expect("art");
    if let Some(dir) = std::env::var_os("OPENFORCE_GAMEDATA") {
        art.set_curated_textures(Some(sf_assets::GamedataDir::at(dir)));
    }
    art.set_hd_textures(hd);
    art.set_streaming(false);
    let doc = sf_map::MapDocument::load(&map_path).expect("map");
    let footprints = FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).expect("grid");
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    world.tick = 1296;
    let units = sf_game::units::UnitCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    let live_art = LiveArt::from_map(&art, &doc);
    let live = build_live_scene_with(&world, None, Some(&live_art)).expect("scene");
    let mut per_class: BTreeMap<&'static str, (usize, u64, u64, u32, u32)> = BTreeMap::new();
    let mut rows: Vec<(String, u32, u32, String)> = Vec::new();
    for t in &live.scene.textures {
        let class = class_of(&t.name);
        let form = match &t.pixels {
            sf_render::TexturePixels::Blocks(b) => b.format.label().to_string(),
            sf_render::TexturePixels::Rgba8(_) => "RGBA8".to_string(),
        };
        let bytes = match &t.pixels {
            sf_render::TexturePixels::Blocks(b) => b.bytes() as u64,
            sf_render::TexturePixels::Rgba8(px) => px.len() as u64,
        };
        let entry = per_class.entry(class).or_default();
        entry.0 += 1;
        entry.1 += u64::from(t.width) * u64::from(t.height);
        entry.2 += bytes;
        entry.3 = entry.3.max(t.width);
        entry.4 = entry.4.max(t.height);
        rows.push((t.name.clone(), t.width, t.height, form));
    }
    // The ground layers the terrain holds.
    let mut ground = (0usize, 0u64, 0u32);
    if let Some(surface) = live.scene.terrain_surface.as_ref() {
        for l in surface.layers.iter().chain(surface.detail_layers.iter()) {
            if !l.pixels_released() {
                ground.0 += 1;
                ground.1 += l.bytes() as u64;
                ground.2 = ground.2.max(l.width);
            }
        }
    }
    println!("map {}", map_path.display());
    println!("hd {}", if hd { "on" } else { "off" });
    println!(
        "{:<16} {:>6} {:>14} {:>12} {:>8}",
        "class", "files", "Mtexel", "MiB", "max side"
    );
    for (class, (n, texels, bytes, w, h)) in &per_class {
        println!(
            "{class:<16} {n:>6} {:>14.2} {:>12.1} {:>8}",
            *texels as f64 / 1e6,
            *bytes as f64 / 1048576.0,
            w.max(h)
        );
    }
    println!(
        "ground layers (kept) {n} {mib:.1} MiB max side {side}",
        n = ground.0,
        mib = ground.1 as f64 / 1048576.0,
        side = ground.2
    );
    if let Ok(path) = std::env::var("SCENETEX_OUT") {
        let mut text = String::from("class\tname\twidth\theight\tform\n");
        for (name, w, h, form) in &rows {
            text.push_str(&format!("{}\t{name}\t{w}\t{h}\t{form}\n", class_of(name)));
        }
        if let Some(surface) = live.scene.terrain_surface.as_ref() {
            for l in surface.layers.iter().chain(surface.detail_layers.iter()) {
                text.push_str(&format!(
                    "ground_layer\t{}\t{}\t{}\t{}\n",
                    l.name,
                    l.width,
                    l.height,
                    if l.pixels_released() {
                        "released"
                    } else {
                        "held"
                    }
                ));
            }
        }
        let _ = std::fs::write(path, text);
    }
    rows.sort_by_key(|(_, w, h, _)| std::cmp::Reverse(u64::from(*w) * u64::from(*h)));
    println!("--- largest 25 ---");
    for (name, w, h, form) in rows.iter().take(25) {
        println!("{name:<52} {w}x{h} {form}");
    }
    // The 2048 and up ones with the file the load chose.
    let big: Vec<_> = rows.iter().filter(|(_, w, _, _)| *w > 1024).collect();
    println!("--- above 1024 px: {} ---", big.len());
    for (name, w, h, form) in big.iter().take(40) {
        println!("{name:<52} {w}x{h} {form}");
    }
}

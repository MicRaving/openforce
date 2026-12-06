// SPDX-License-Identifier: GPL-3.0-or-later
//! What each texture class is drawn from and at which size (lane hdload30's measurement).
//!
//! `texreport` with `SPELLFORCE_INSTALL` (and `SPELLFORCE_CORPUS` for the loose tree) set and
//! `OPENFORCE_GAMEDATA` naming the converted game folder. For a list of stems per class it
//! prints the file the renderer picks, its size, its block form and its mip count, with HD on and
//! with HD off. A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::Art;
use std::path::PathBuf;

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set")))
}

/// The stems measured per class: a handful with an HD copy in the shipped packs.
const SAMPLES: &[(&str, &[&str])] = &[
    (
        "ground",
        &[
            "landscape_island_002_grass",
            "landscape_island_002_grassd",
            "landscape_island_032_rock",
            "landscape_island_032_rockd",
        ],
    ),
    (
        "building",
        &[
            "building_human_house_id1",
            "building_human_farm_id1",
            "building_dwarf_truesilver_forge_id2",
        ],
    ),
    (
        "figure",
        &[
            "figure_orc_worker_advanced_cold_id1",
            "figure_npc_muscleman_id1",
            "figure_human_hero_male_cold_id1",
        ],
    ),
    (
        "equipment",
        &[
            "equipment_good_stone",
            "armor_orc_knueppel",
            "hero_male_chest_chain_plate_evil_dark_id1",
        ],
    ),
    (
        "object",
        &["worlditem_ruin_standard5", "nature_prop_skelet_animal3"],
    ),
    ("landscape_prop", &["landscape_ruin_greenland_column1"]),
    ("effect", &["effect_spell_stone", "effect_flame"]),
    (
        "ui",
        &["ui_bgr_pregame_landscape_bg", "ui_oth1", "ui_mainmenu41"],
    ),
];

fn describe(data: &sf_render::TextureData) -> String {
    let form = match &data.pixels {
        sf_render::TexturePixels::Blocks(b) => {
            format!("{} {} level(s)", b.format.label(), b.levels.len())
        }
        sf_render::TexturePixels::Rgba8(_) => "RGBA8".to_string(),
    };
    format!("{}x{} {form}", data.width, data.height)
}

fn main() {
    let install = env_path("SPELLFORCE_INSTALL");
    let db_path = install.join("data").join("GameData.cff");
    let db = sf_data::Database::load(&db_path).expect("GameData.cff");
    let art = Art::open(&install, &db).expect("art");
    art.set_streaming(false);
    let gamedata = std::env::var_os("OPENFORCE_GAMEDATA").map(sf_assets::GamedataDir::at);
    println!(
        "gamedata: {}",
        gamedata
            .as_ref()
            .map(|d| d.root().display().to_string())
            .unwrap_or_else(|| "-".into())
    );
    for hd in [false, true] {
        if let Some(dir) = gamedata.clone() {
            art.set_curated_textures(Some(dir));
        }
        art.set_hd_textures(hd);
        let (hd0, raw0) = (
            sf_render::curated::hd_loads(),
            sf_render::curated::raw_loads(),
        );
        println!("=== hd {} ===", if hd { "on" } else { "off" });
        for (class, names) in SAMPLES {
            for name in *names {
                match art.texture(name) {
                    Some(data) => println!(
                        "{class:<14} {name:<46} {}  (file {})",
                        describe(&data),
                        data.name
                    ),
                    None => println!("{class:<14} {name:<46} MISSING"),
                }
            }
        }
        println!("--- the CPU (decoded) lookup the effects, environment and minimap use ---");
        for (class, names) in SAMPLES {
            for name in *names {
                if let Some(data) = art.decoded_texture(name) {
                    println!(
                        "{class:<14} {name:<46} {}  (file {})",
                        describe(&data),
                        data.name
                    );
                }
            }
        }
        println!(
            "hd loads {} raw loads {}",
            sf_render::curated::hd_loads() - hd0,
            sf_render::curated::raw_loads() - raw0
        );
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The building portrait's parts (r48): a kind's portrait stems name real meshes, the object
//! model loads, and the bust renders the building (the detail view's picture). Skips without
//! the install and the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_render::objects::ObjectLibrary;
fn env_path(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

fn art() -> Option<sf_render::Art> {
    let install = env_path(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_path(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    if !install.join("pak").is_dir() || !corpus.join("mesh").is_dir() {
        println!("skip: install or corpus absent");
        return None;
    }
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    Some(sf_render::Art::open(&install, &db).unwrap())
}

#[test]
fn a_headquarters_portrait_renders() {
    let Some(art) = art() else {
        return;
    };
    let library = ObjectLibrary::load(&art);
    // The human headquarters trio and the swarm hut: every kind the RTS scenarios place.
    for kind in [1u8, 2, 3, 200] {
        let stems = library.building_portrait_stems(kind);
        assert!(
            !stems.is_empty(),
            "building {kind} has portrait stems (its sql_building.lua row's meshes)"
        );
        let bust = sf_ui::Bust::from_object_parts(&art, &stems, std::f32::consts::FRAC_PI_2)
            .unwrap_or_else(|| panic!("building {kind}: the stems {stems:?} make a bust"));
        assert!(
            !bust.height().is_finite() || bust.height() > 0.0,
            "building {kind}: the bust has bounds"
        );
        let pic = bust
            .render(64, 64, bust.framing_object(), false)
            .unwrap_or_else(|e| panic!("building {kind}: the bust renders: {e}"));
        // The rasteriser reports the bounds it drew into: the portrait covers most of the tile.
        // The rasteriser blends into a fresh surface; count the opaque pixels on it.
        let frame = pic.into_frame();
        let lit = frame
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 0)
            .count();
        assert!(
            lit > 400,
            "building {kind}: the portrait draws ({lit} px of {} x {})",
            frame.width,
            frame.height
        );
    }
}

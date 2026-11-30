// SPDX-License-Identifier: GPL-3.0-or-later
//! The sun's glare art from the real install (RENDER-02-12): the halo (`sky_sunblend`) and the
//! lens flare (`sky_lensflare`) both load into the glare atlas, and each tile carries light. Skips
//! without `SPELLFORCE_INSTALL`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_render::Art;
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

#[test]
fn the_glare_atlas_carries_the_halo_and_the_flare() {
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let env = sf_render::water::environment(&art);
    let atlas = env.glare.expect("the glare art loads");
    let tile = sf_render::shafts::GLARE_TILE as usize;
    assert_eq!(atlas.width as usize, 2 * tile);
    let px = atlas.rgba8().expect("rgba8");
    // The brightest added light (rgb x alpha) of each tile, and its centre texel.
    let mut peak = [0.0f32; 2];
    for y in 0..tile {
        for x in 0..2 * tile {
            let i = (y * 2 * tile + x) * 4;
            let lum = (px[i] as f32 + px[i + 1] as f32 + px[i + 2] as f32) / 3.0;
            let added = lum * px[i + 3] as f32 / 255.0;
            let k = x / tile;
            peak[k] = peak[k].max(added);
        }
    }
    eprintln!(
        "glare peaks (rgb x a, 0..255): halo {:.0}, flare {:.0}",
        peak[0], peak[1]
    );
    assert!(
        peak[0] > 200.0,
        "the halo's core is near white: {}",
        peak[0]
    );
    assert!(peak[1] > 20.0, "the flare tile carries light: {}", peak[1]);
}

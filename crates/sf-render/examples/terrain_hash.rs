// SPDX-License-Identifier: GPL-3.0-or-later
//! Prints a hash of Greyfell's terrain surface arrays (PERF-01-LOAD-61: the parallel ground
//! decode must leave them byte-identical; run once with `OPENFORCE_NO_GROUND_AHEAD=1`, once
//! without, and compare). The layers are hashed as their picture - the RGBA8 texels, or the
//! blocks' decode (PERF-01-GPU-61) - so the hash answers the same question in both forms.
//! Needs SPELLFORCE_INSTALL and SPELLFORCE_CORPUS.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_render::{build_live_scene_with, world_from_map_file, Art, LiveArt};

fn fnv(hash: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *hash = (*hash ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
}

fn main() {
    let install =
        std::path::PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("install"));
    let corpus = std::path::PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").expect("corpus"));
    let map = corpus.join("map/campaign/000_Greyfell.map");
    let world = world_from_map_file(&map).unwrap();
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    art.set_streaming(true);
    let live_art = LiveArt::from_map(&art, &doc);
    let started = std::time::Instant::now();
    let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    let s = live.scene.terrain_surface.as_ref().unwrap();
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    fnv(&mut h, &(s.layers.len() as u64).to_le_bytes());
    for l in s.layers.iter().chain(s.detail_layers.iter()) {
        fnv(&mut h, l.name.as_bytes());
        fnv(&mut h, &l.width.to_le_bytes());
        fnv(&mut h, &l.height.to_le_bytes());
        if let Ok(px) = l.texels() {
            fnv(&mut h, &px);
        }
    }
    for c in &s.cell_layers {
        fnv(&mut h, c);
    }
    for c in &s.cell_weights {
        fnv(&mut h, c);
    }
    fnv(&mut h, &s.contact);
    for v in &s.heights {
        fnv(&mut h, &v.to_le_bytes());
    }
    let as_blocks = s
        .layers
        .iter()
        .chain(s.detail_layers.iter())
        .filter(|l| l.rgba8().is_none())
        .count();
    let layer_bytes: usize = s
        .layers
        .iter()
        .chain(s.detail_layers.iter())
        .map(|l| l.bytes())
        .sum();
    println!(
        "terrain hash {h:016x} ({} layers, {} as BC7, side {}x{}, layer bytes {:.1} MiB, scene \
         build {:.0} ms)",
        s.layers.len(),
        as_blocks,
        s.layers.first().map_or(0, |l| l.width),
        s.layers.first().map_or(0, |l| l.height),
        layer_bytes as f64 / 1_048_576.0,
        started.elapsed().as_secs_f64() * 1000.0
    );
}

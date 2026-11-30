// SPDX-License-Identifier: GPL-3.0-or-later
//! O5-35 (RENDER-01-04b): the lake kinds of the shipped maps. Every chunk-`0x28` source's param
//! byte is counted per map, and every map that has a lava source (param 2) must come out of
//! `water::lakes` with a lava lake: the body the engine's lake build (0x0088D880) picks from the
//! byte. Skips without the install.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use sf_render::water::{lakes, LakeKind};
use sf_render::world_from_map_file;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn maps(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            maps(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("map"))
        {
            out.push(path);
        }
    }
}

/// The corpus (166 maps, 2026-11-22): sources by param byte `{0: 843, 1: 125, 2: 281, 3: 55}`,
/// no other value; every map with a lava source builds lava lakes (Leafshade 1, The Rift 5,
/// Mulandir 13, ...). About 6 s.
#[test]
fn every_lava_source_of_the_shipped_maps_builds_a_lava_lake() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        eprintln!("lake kinds: SPELLFORCE_INSTALL unset; skipped");
        return;
    };
    let mut files = Vec::new();
    maps(&install.join("map"), &mut files);
    files.sort();
    let mut params: BTreeMap<u8, usize> = BTreeMap::new();
    let mut lava_maps = Vec::new();
    for path in &files {
        let Ok(doc) = sf_map::MapDocument::load(path) else {
            continue;
        };
        for seed in &doc.views.region_seeds {
            *params.entry(seed.b0).or_insert(0) += 1;
        }
        if doc.views.region_seeds.iter().any(|s| s.b0 == 2) {
            lava_maps.push((path.clone(), doc.views.region_seeds.clone()));
        }
    }
    eprintln!(
        "lake kinds: {} maps, sources by param byte {params:?}",
        files.len()
    );
    assert!(!lava_maps.is_empty(), "the campaign has lava lakes");
    assert!(
        params.keys().all(|&p| LakeKind::from_param(p).is_some()),
        "a param byte outside the engine's four bodies: {params:?}"
    );
    for (path, seeds) in &lava_maps {
        let world = world_from_map_file(path).expect("the lava map loads");
        let built = lakes(&world, seeds);
        let lava = built.iter().filter(|l| l.kind == LakeKind::Lava).count();
        let water = built.iter().filter(|l| l.kind == LakeKind::Water).count();
        // The largest lava lake's middle cell: where a capture looks.
        let at = built
            .iter()
            .filter(|l| l.kind == LakeKind::Lava)
            .max_by_key(|l| l.cells.len())
            .and_then(|l| l.cells.iter().nth(l.cells.len() / 2))
            .map(|c| (c.x, c.y));
        eprintln!(
            "  {}: {lava} lava lake(s), {water} water lake(s), largest lava at {at:?}",
            path.file_name().unwrap().to_string_lossy()
        );
        assert!(
            lava > 0,
            "{}: a param-2 source must build a lava lake",
            path.display()
        );
    }
}

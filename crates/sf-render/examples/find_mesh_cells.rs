// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a mesh stands: `find_mesh_cells <name-fragment>` lists, for every map of the corpus, the
//! placed objects and buildings whose mesh name contains the fragment, with their cells. A tool,
//! not a gate (`SPELLFORCE_INSTALL`, `SPELLFORCE_CORPUS`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_render::objects::{map_placements, ObjectLibrary};
use sf_render::Art;
use std::path::PathBuf;

fn collect(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for e in read.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else if p.extension().and_then(|x| x.to_str()) == Some("map") {
            out.push(p);
        }
    }
}

fn main() {
    let fragment = std::env::args().nth(1).unwrap_or_default();
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let library = ObjectLibrary::load(&art);
    let mut maps = Vec::new();
    collect(&corpus.join("map"), &mut maps);
    maps.sort();
    for map in maps {
        let Ok(doc) = sf_map::MapDocument::load(&map) else {
            continue;
        };
        let mut hits = Vec::new();
        for p in map_placements(&doc) {
            if library
                .art_of(p.kind)
                .is_some_and(|o| o.meshes.iter().any(|m| m.contains(&fragment)))
            {
                hits.push(format!("({}, {})", p.cell.x, p.cell.y));
            }
        }
        if !hits.is_empty() {
            let shown: Vec<_> = hits.iter().take(6).cloned().collect();
            println!("{}: {} - {}", map.display(), hits.len(), shown.join(" "));
        }
    }
}

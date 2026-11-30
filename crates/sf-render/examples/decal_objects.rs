// SPDX-License-Identifier: GPL-3.0-or-later
//! Research probe (decal-r45): list the map objects of a `.map` whose type draws a ground decal,
//! with their cells, so a scenario can pin a camera on them.
//!
//!     cargo run -p sf-render --example decal_objects -- <install> <corpus> <map-rel-path> [filter]
//!
//! `filter` keeps only the rows whose decal mesh name contains it (`portal`, `monument`, `rock`,
//! ...). The mesh lists come from the install's own object library (`script/sql_object.lua`).
#![allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)]

use sf_game::objects::MapObjectTable;
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(install), Some(corpus), Some(map)) = (args.next(), args.next(), args.next()) else {
        eprintln!("usage: decal_objects <install> <corpus> <map> [filter]");
        return;
    };
    let filter = args.next().unwrap_or_default().to_ascii_lowercase();
    let install = PathBuf::from(install);
    let path = PathBuf::from(&corpus).join(&map);
    let Ok(bytes) = std::fs::read(&path) else {
        eprintln!("no map {path:?}");
        return;
    };
    let Ok(doc) = sf_map::MapDocument::parse(&bytes) else {
        eprintln!("unparseable map");
        return;
    };
    let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
        eprintln!("no database");
        return;
    };
    let Ok(art) = sf_render::art::Art::open(&install, &db) else {
        eprintln!("no art");
        return;
    };
    let library = sf_render::objects::ObjectLibrary::load(&art);
    let table = MapObjectTable::from_map(&doc);
    println!("{} objects", table.len());
    for o in table.iter() {
        let Some(a) = library.art_of(sf_render::objects::PlacedKind::Object(o.kind)) else {
            continue;
        };
        let decals: Vec<&String> = a.meshes.iter().filter(|m| m.contains("decal")).collect();
        if decals.is_empty() {
            continue;
        }
        let label = decals
            .iter()
            .map(|d| d.as_str())
            .collect::<Vec<_>>()
            .join(",");
        if !filter.is_empty() && !label.to_ascii_lowercase().contains(&filter) {
            continue;
        }
        println!(
            "kind {:#06x} at {},{} angle {} decal {label} meshes {:?}",
            o.kind, o.cell.x, o.cell.y, o.angle, a.meshes
        );
    }
}

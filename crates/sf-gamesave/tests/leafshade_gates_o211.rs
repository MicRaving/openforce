// SPDX-License-Identifier: GPL-3.0-or-later
//! O2-11 round 2: every gate-like object of a campaign map (scripted or not): the object table's
//! group name decides what is a gate. Prints to stdout; run with `--nocapture`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::PathBuf;

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

#[test]
fn list_gate_like_objects() {
    let install = env_or(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_or(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let cff = install.join("data").join("GameData.cff");
    let Ok(map_name) = std::env::var("O211_MAPFILE") else {
        return;
    };
    if !cff.is_file() || !corpus.is_dir() {
        return;
    }
    let db = sf_data::Database::load(&cff).unwrap();
    let mut names: BTreeMap<u16, (String, u16)> = BTreeMap::new();
    for r in db.table(2050).unwrap().iter() {
        names.insert(
            r.u16("ObjectID").unwrap(),
            (
                r.string("Group").unwrap_or_default(),
                r.u16("StringID").unwrap_or(0),
            ),
        );
    }
    let doc =
        sf_map::MapDocument::load(&corpus.join("map").join("Campaign").join(&map_name)).unwrap();
    let words = ["scripbare", "tore", "gate", "door", "portc"];
    let mut by_kind: BTreeMap<u16, Vec<String>> = BTreeMap::new();
    for o in &doc.views.world_objects {
        let (g, _) = names.get(&o.object_type).cloned().unwrap_or_default();
        let lower = g.to_lowercase();
        if words.iter().any(|w| lower.contains(w)) {
            by_kind.entry(o.object_type).or_default().push(format!(
                "({},{}) script {}",
                o.id_low,
                o.id_high,
                o.v17.map_or(0, |v| v & 0xFFFF)
            ));
        }
    }
    for (k, cells) in &by_kind {
        let (g, s) = names.get(k).cloned().unwrap_or_default();
        println!("KIND {k} '{g}' str {s}: {} objects", cells.len());
        for c in cells.iter().take(40) {
            println!("   {c}");
        }
    }
    println!("PORTALS:");
    for p in &doc.views.portals {
        println!(
            "  portal at ({},{}) prop {}",
            p.cell.x(),
            p.cell.y(),
            p.prop
        );
    }
    println!("(all names of the stonegate family)");
    for (k, (g, _)) in &names {
        let l = g.to_lowercase();
        if words.iter().any(|w| l.contains(w)) {
            println!("  catalogue {k}: {}", g.trim());
        }
    }
}

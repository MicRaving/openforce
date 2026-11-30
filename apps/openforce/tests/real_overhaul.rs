// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads a real overhaul's `GameData.cff` against the install's and reports what it changes
//! (MOD-02-35). Heavy and local: `OVERHAUL_GAME` names the unpacked overhaul's game folder
//! (the folder that holds `data\GameData.cff`), `SPELLFORCE_INSTALL` the install. Nothing of
//! either is committed; the test prints the findings.
//!
//! `cargo test -p openforce --test real_overhaul -- --ignored --nocapture`

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::PathBuf;

fn paths() -> Option<(PathBuf, PathBuf)> {
    let game = PathBuf::from(std::env::var_os("OVERHAUL_GAME")?);
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL")?);
    let theirs = game.join("data").join("GameData.cff");
    let ours = install.join("data").join("GameData.cff");
    (theirs.is_file() && ours.is_file()).then_some((theirs, ours))
}

#[test]
#[ignore = "heavy: reads two 100 MB databases; needs OVERHAUL_GAME"]
fn what_the_overhauls_database_changes() {
    let Some((theirs, ours)) = paths() else {
        println!("skip: OVERHAUL_GAME / SPELLFORCE_INSTALL not set");
        return;
    };
    let report = sf_mod::variant::inspect_database(&theirs);
    for line in report.lines() {
        println!("overhaul: {line}");
    }
    let base = sf_data::Database::load(&ours).unwrap();
    let over = sf_data::Database::load(&theirs).unwrap();
    println!(
        "header x/y: install {}/{} overhaul {}/{}",
        base.header_x, base.header_y, over.header_x, over.header_y
    );
    println!(
        "chunk order equal: {}",
        base.chunk_order == over.chunk_order
    );
    let mut rows: BTreeMap<u16, (usize, usize, String, u16, u16)> = BTreeMap::new();
    for t in &base.tables {
        rows.entry(t.id)
            .or_insert((t.len(), 0, t.name.clone(), t.chunk_version, 0))
            .0 = t.len();
    }
    for t in &over.tables {
        let e = rows
            .entry(t.id)
            .or_insert((0, 0, t.name.clone(), 0, t.chunk_version));
        e.1 = t.len();
        e.4 = t.chunk_version;
    }
    for (id, (a, b, name, va, vb)) in &rows {
        if a != b || va != vb {
            println!("table {id} {name}: install {a} rows (v{va}) -> overhaul {b} rows (v{vb})");
        }
    }
    let undecoded_base: Vec<u16> = base.undecoded.iter().map(|u| u.id).collect();
    let undecoded_over: Vec<u16> = over.undecoded.iter().map(|u| u.id).collect();
    println!("undecoded chunks: install {undecoded_base:?} overhaul {undecoded_over:?}");
    for u in &over.undecoded {
        let same = base
            .undecoded
            .iter()
            .find(|b| b.id == u.id)
            .is_some_and(|b| b.payload == u.payload);
        if !same {
            println!(
                "undecoded chunk {} differs ({} bytes)",
                u.id,
                u.payload.len()
            );
        }
    }
    // The portal and platform tables: which maps the overhaul reaches that the install's do not.
    let a = sf_game::CampaignTables::from_database(&base);
    let b = sf_game::CampaignTables::from_database(&over);
    for (id, file) in b.platforms() {
        if a.map_file(id) != Some(file) {
            println!(
                "platform {id}: install {:?} -> overhaul {file:?}",
                a.map_file(id)
            );
        }
    }
    let ap: Vec<_> = a.portals().collect();
    let bp: Vec<_> = b.portals().collect();
    println!("portals: install {} overhaul {}", ap.len(), bp.len());
    for (id, t) in &bp {
        if !ap.iter().any(|(i, x)| i == id && x == t) {
            println!(
                "portal {id} -> platform {} ({}, {}) differs / is new",
                t.platform, t.x, t.y
            );
        }
    }
}

#[test]
#[ignore = "heavy: loads every map of the overhaul; needs OVERHAUL_GAME"]
fn every_map_of_the_overhaul_loads() {
    let Some(game) = std::env::var_os("OVERHAUL_GAME").map(PathBuf::from) else {
        println!("skip: OVERHAUL_GAME not set");
        return;
    };
    let mut stack = vec![game.join("map")];
    let (mut ok, mut bad) = (0usize, 0usize);
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("map"))
            {
                match sf_map::MapDocument::load(&path) {
                    Ok(_) => ok += 1,
                    Err(e) => {
                        bad += 1;
                        println!("map does not load: {}: {e}", path.display());
                    }
                }
            }
        }
    }
    println!("maps: {ok} load, {bad} do not");
}

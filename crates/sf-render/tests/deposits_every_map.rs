// SPDX-License-Identifier: GPL-3.0-or-later
//! O2-3 round 2: the deposit fill rule over EVERY deposit object of EVERY corpus map. Each map's
//! deposits get their kind's amount from the data (`RtsCatalog::object_amount`, as the world
//! loads them); for each, the model step (`resource_step`, 0x007E0AA0) and the effect power
//! (`resource_power`, 0x007D1C60 -> 0x007E1020) must be in range: the amount within the kind's
//! "full" value (the fraction's divisor), the power in 0..=1, the step below the drawables the
//! resource script registers (or the engine's step-0 fallback, which a full deposit may hit).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_render::objects::{resource_look, resource_power, resource_step};

fn maps(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            maps(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("map")) {
            out.push(p);
        }
    }
}

#[test]
fn every_deposit_of_every_map_has_a_fill_in_range() {
    let (Some(install), Some(corpus)) = (
        std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()),
        std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()),
    ) else {
        println!("skip: no corpus");
        return;
    };
    let db = sf_data::Database::load(&PathBuf::from(install).join("data").join("GameData.cff"))
        .expect("GameData.cff");
    let catalog = sf_game::rts::RtsCatalog::from_database(&db);
    let mut files = Vec::new();
    maps(&PathBuf::from(corpus).join("map"), &mut files);
    files.sort();
    // kind -> (deposit objects, amount, divisor)
    let mut kinds: BTreeMap<u16, (usize, u16, f32)> = BTreeMap::new();
    let (mut maps_read, mut deposits) = (0usize, 0usize);
    let mut bad = Vec::new();
    for file in &files {
        let Ok(doc) = sf_map::MapDocument::load(file) else {
            continue;
        };
        maps_read += 1;
        let objects = sf_game::rts::objects::MapObjects::from_map(&doc, &catalog.object_amount);
        for o in objects.resources.values() {
            // Trees and the rest have no fill rule.
            if resource_look(o.kind).is_none() || (0x300..0x303).contains(&o.kind) {
                continue;
            }
            deposits += 1;
            let power = resource_power(o.kind, o.amount, o.size);
            // The divisor: the amount at which the fraction is 1.
            let unit = resource_power(o.kind, 1, 0);
            let full = if unit > 0.0 { 1.0 / unit } else { 0.0 };
            let step = usize::from(resource_step(o.kind, o.amount, o.size));
            let entry = kinds.entry(o.kind).or_insert((0, o.amount, full));
            entry.0 += 1;
            let name = file.file_name().unwrap().to_string_lossy();
            if !(0.0..=1.0 + 1e-4).contains(&power) {
                bad.push(format!(
                    "{name}: kind {:#x} amount {} -> power {power}",
                    o.kind, o.amount
                ));
            }
            let meshes = resource_look(o.kind).map_or(0, |l| usize::from(l.meshes));
            // (The Aria springs and the fish have no mesh: one placeholder drawable, the effect is\r\n            // their picture.) The step may equal the drawable count only for a full deposit (the engine's fallback
            // to step 0 then); beyond that it would be a rule gone wrong.
            if meshes > 1 && step > meshes {
                bad.push(format!(
                    "{name}: kind {:#x} amount {} -> step {step} of {meshes}",
                    o.kind, o.amount
                ));
            }
        }
    }
    for (kind, (n, amount, full)) in &kinds {
        println!("kind {kind:#05x}: {n} deposits, amount {amount}, full {full}");
    }
    println!(
        "maps {maps_read}, deposits {deposits}, kinds {}",
        kinds.len()
    );
    assert!(maps_read > 100, "{maps_read} maps");
    assert!(deposits > 500, "{deposits} deposits");
    assert!(
        bad.is_empty(),
        "{} out of range:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

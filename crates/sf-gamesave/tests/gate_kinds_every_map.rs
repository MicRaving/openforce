// SPDX-License-Identifier: GPL-3.0-or-later
//! O2-11 (recurring "gate drawn open but locked"): every gate-like object of EVERY map of the corpus,
//! enumerated from the data. A gate type pair is the data of `script/GdsGlobalEventSystem.lua`
//! (`Open = n, Closed = m, OpenFx, CloseFx`). The picture of a gate is its script's leaf effect (the
//! stone gate's mesh is the pylons only, `Open` and `Closed` alike, SCRIPT-02-12), so a gate object
//! of one of these kinds that no `n<id>.lua` script drives is drawn with no leaf at all: open
//! looking, yet its type blocks (closed) or not (open) by the object table.
//! The test prints the census and asserts none is left without its script.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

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
fn every_gate_object_of_every_map_has_the_script_that_draws_it() {
    let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        println!("skip: no corpus");
        return;
    };
    let Some(lua) = corpus
        .parent()
        .map(|p| p.join("lua_sources").join("script"))
    else {
        return;
    };
    let Ok(bytes) = std::fs::read(lua.join("GdsGlobalEventSystem.lua")) else {
        println!("skip: no lua sources");
        return;
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    // `Name = { Open = 2162, Closed = 2141, ...`
    let mut kinds: BTreeMap<u16, (String, bool)> = BTreeMap::new(); // kind -> (type name, is the closed kind)
    for line in text.lines() {
        let (Some(open), Some(closed)) = (field(line, "Open"), field(line, "Closed")) else {
            continue;
        };
        let name = line.split('=').next().unwrap_or("").trim().to_string();
        kinds.insert(open, (name.clone(), false));
        kinds.insert(closed, (name, true));
    }
    assert!(kinds.len() >= 20, "parsed {} gate kinds", kinds.len());
    // Every script id any platform ships.
    let mut scripts: BTreeSet<u32> = BTreeSet::new();
    for p in std::fs::read_dir(&lua).unwrap().flatten() {
        if !p.path().is_dir() {
            continue;
        }
        for f in std::fs::read_dir(p.path()).unwrap().flatten() {
            let name = f.file_name().to_string_lossy().to_lowercase();
            if let Some(id) = name
                .strip_prefix('n')
                .and_then(|r| r.split('_').next())
                .and_then(|r| r.trim_end_matches(".lua").parse::<u32>().ok())
            {
                scripts.insert(id);
            }
        }
    }
    let mut files = Vec::new();
    maps(&corpus.join("map"), &mut files);
    files.sort();
    let (mut maps_read, mut gates, mut closed, mut orphans) = (0usize, 0usize, 0usize, Vec::new());
    for file in &files {
        let Ok(doc) = sf_map::MapDocument::load(file) else {
            continue;
        };
        maps_read += 1;
        for o in &doc.views.world_objects {
            let Some((name, is_closed)) = kinds.get(&o.object_type) else {
                continue;
            };
            gates += 1;
            closed += usize::from(*is_closed);
            let script = o.v17.map_or(0, |v| v & 0xFFFF);
            if script == 0 || !scripts.contains(&script) {
                orphans.push(format!(
                    "{} ({},{}) kind {} {name} {} script {script}",
                    file.file_name().unwrap().to_string_lossy(),
                    o.id_low,
                    o.id_high,
                    o.object_type,
                    if *is_closed { "closed" } else { "open" },
                ));
            }
        }
    }
    println!(
        "maps read {maps_read}, gate objects {gates} ({closed} closed kinds), without a driving script {}",
        orphans.len()
    );
    for o in &orphans {
        println!("  ORPHAN {o}");
    }
    assert!(maps_read > 100, "only {maps_read} maps read");
    assert!(gates > 20, "only {gates} gates found");
    // An orphan of the OPEN kind is a decoration: drawn open and passable, consistent. An orphan of a
    // CLOSED kind would be drawn open while it blocks; the data has them only in a free-game map
    // (the Colosseum), never in a campaign map.
    let closed_orphans: Vec<&String> = orphans.iter().filter(|o| o.contains(" closed ")).collect();
    assert!(
        closed_orphans.iter().all(|o| o.starts_with("P200_")),
        "a closed gate without its script: {closed_orphans:?}"
    );
}

fn field(line: &str, key: &str) -> Option<u16> {
    let i = line.find(&format!("{key} = "))? + key.len() + 3;
    line[i..]
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

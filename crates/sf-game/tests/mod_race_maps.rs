// SPDX-License-Identifier: GPL-3.0-or-later
//! FACTION-02: the shipped free-game, coop and versus maps' race monuments and start seats, and
//! which monument a mod race takes on each (the corpus side of `rts::substitute`).
//!
//! Skips without the corpus (`SPELLFORCE_CORPUS`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::rts::objects::monument_race;
use sf_game::rts::substitute;
use std::path::{Path, PathBuf};

/// The Undead race's monument (race 7 of the editor example) and a second test race's (race 8).
const UNDEAD: u16 = 0x1000;
const SECOND: u16 = 0x1001;

/// Every shipped free-game, co-op and versus map: the monument each seat plays from
/// (FACTION-02-3), and the Undead plus a second mod race chosen at the first two seats re-kind
/// exactly those monuments, re-read from the written map. The table is printed (`--nocapture`).
#[test]
fn every_shipped_free_game_map_gives_each_seat_its_monument() {
    let Some(root) = corpus() else {
        eprintln!("skipped: SPELLFORCE_CORPUS absent");
        return;
    };
    let mut maps = 0usize;
    let mut seated = 0usize;
    let mut unseated: Vec<String> = Vec::new();
    for folder in ["lanfreegame", "lan"] {
        for path in maps_in(&root.join("map").join(folder)) {
            let Ok(doc) = sf_map::MapDocument::load(&path) else {
                continue;
            };
            maps += 1;
            let stem = path.file_stem().unwrap().to_string_lossy().to_string();
            let monuments = substitute::map_monuments(&doc);
            let seats = substitute::map_seats(&doc);
            let own = substitute::seat_monuments(&monuments, &seats);
            let line: Vec<String> = seats
                .iter()
                .zip(&own)
                .map(|(s, m)| match m {
                    Some(m) => format!("{}@{},{} -> {:#x}@{},{}", s.2, s.0, s.1, m.2, m.0, m.1),
                    None => format!("{}@{},{} -> none", s.2, s.0, s.1),
                })
                .collect();
            println!("SEATS {folder}/{stem}: {}", line.join("; "));
            // No two seats share a monument; a labelled seat owns one of its own race.
            let owned: Vec<_> = own.iter().flatten().collect();
            let mut unique = owned.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(
                unique.len(),
                owned.len(),
                "{stem}: a monument has two seats"
            );
            for (s, m) in seats.iter().zip(&own) {
                if let (Some(race), Some(m)) = (substitute::label_race(s.2), m) {
                    assert_eq!(monument_race(m.2), Some(race), "{stem}");
                }
            }
            seated += owned.len();
            let is_rpg = stem.contains("_rpg") || stem == "Marketplace" || stem == "Questplace";
            // The Race column's rule (FACTION-02-4): every map but the RPG ones.
            if !seats.is_empty() {
                assert_eq!(
                    substitute::has_race_starts(&doc),
                    !is_rpg,
                    "{folder}/{stem}"
                );
            }
            if folder == "lanfreegame" && !is_rpg && own.iter().any(Option::is_none) {
                unseated.push(stem.clone());
            }
            // The Undead at the first seat, the second race at the second: both re-read.
            let chosen = [Some(UNDEAD), Some(SECOND)];
            let rekinds = substitute::rekind_seats(&monuments, &seats, &chosen);
            let mut patched = doc.clone();
            let changed = substitute::apply(&mut patched, &rekinds);
            assert_eq!(changed, rekinds.len(), "{stem}: one record per re-kind");
            let again = sf_map::MapDocument::parse(&patched.encode()).expect("re-read");
            let after = substitute::map_monuments(&again);
            for r in &rekinds {
                assert!(after.contains(&(r.x, r.y, r.to)), "{stem}: {r:?}");
            }
            assert_eq!(after.len(), monuments.len(), "{stem}: no record lost");
            assert_eq!(
                substitute::saved_rekinds(&monuments, &after),
                {
                    let mut r = rekinds.clone();
                    r.sort_by_key(|r| (r.y, r.x));
                    r
                },
                "{stem}: a save's table gives the same re-kinds back"
            );
        }
    }
    println!("{maps} maps, {seated} seats own a monument; unseated: {unseated:?}");
    assert!(maps >= 100, "the corpus walk found the maps");
    // Every co-op seat (light and dark) plays from a monument of its own.
    assert!(
        unseated.is_empty(),
        "co-op seats without a monument: {unseated:?}"
    );
}

fn maps_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = read
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("map")))
        .collect();
    out.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    out
}

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from)
}

/// The research dump of FACTION-02-1: per map the side tag, the seats (label id, cell) and the
/// monuments (kind, cell). `cargo test -p sf-game --test all mod_race_maps::dump -- --ignored
/// --nocapture`.
#[test]
#[ignore = "research dump (FACTION-02-1), prints the corpus table"]
fn dump_the_free_game_maps_monuments_and_seats() {
    let Some(root) = corpus() else {
        eprintln!("skipped: SPELLFORCE_CORPUS absent");
        return;
    };
    for folder in ["lanfreegame", "lan"] {
        for path in maps_in(&root.join("map").join(folder)) {
            let Ok(doc) = sf_map::MapDocument::load(&path) else {
                println!("{folder}/{}: does not load", path.display());
                continue;
            };
            let stem = path.file_stem().unwrap().to_string_lossy().to_string();
            let markers = doc.views.lightmap.as_ref().and_then(|l| l.markers.as_ref());
            let tag = markers
                .and_then(|m| m.seats().first().map(|k| k.variant.clone()))
                .unwrap_or_default();
            let seats: Vec<String> = markers
                .map(|m| {
                    m.seats()
                        .iter()
                        .map(|k| format!("{}@{},{}", k.label_id, k.x, k.y))
                        .collect()
                })
                .unwrap_or_default();
            let monuments: Vec<String> = doc
                .views
                .specials
                .iter()
                .filter(|s| (0x302..=0x309).contains(&s.object_id()))
                .map(|s| format!("{:x}@{},{}", s.object_id(), s.id_low, s.id_high))
                .collect();
            let stones = doc
                .views
                .specials
                .iter()
                .filter(|s| s.object_id() == 0x301)
                .count();
            println!(
                "MAP {folder}/{stem} | tag={tag} | seats {} | monuments {} | bindstones {stones}",
                seats.join(" "),
                monuments.join(" ")
            );
        }
    }
}

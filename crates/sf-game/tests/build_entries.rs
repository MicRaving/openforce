// SPDX-License-Identifier: GPL-3.0-or-later
//! The builders a site takes, for every kind (O5-21, owner 2026-11-22, rtsfix13-final).
//!
//! The original's builder walk (job 17, 0x006E4240) takes a free entry cell of the site's 7-byte
//! entry vector (0x006D9EC0, claim 0x006C84C0) and gives up when none is free, so the builders of
//! a site are its entry cells: a per-footprint number (RTS-01-37 O5-21). This guard lists the
//! count of all 207 kinds (`target/rtsfix13/entries.txt`) and pins the rule: every kind with a
//! valid footprint has a crew, the world's `kind_crew` is that count, and the towers the owner
//! counted (the human crossbow tower, kind 13) come out at 4 to 6 - not as a special case, as the
//! count of their footprint's entry cells.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod common;

use std::sync::Arc;

use sf_game::footprint::FootprintCatalog;
use sf_game::rts::RtsCatalog;

#[test]
fn every_kinds_builder_count_is_its_entry_cell_count() {
    let Some(install) = common::install_root() else {
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let rts = RtsCatalog::from_database(&db);
    let fp = Arc::new(FootprintCatalog::from_database(&db));
    assert_eq!(rts.buildings.len(), 207);
    let world = common::greyfell_grid().map(|g| {
        let mut w = sf_game::World::new(g, common::job_table(&install));
        w.rts.catalog = Some(Arc::new(rts.clone()));
        w.rts.footprints = Some(fp.clone());
        w
    });
    let mut out = String::new();
    for (kind, def) in &rts.buildings {
        let entries = fp
            .buildings
            .get(kind)
            .filter(|s| s.valid)
            .map_or(0, |s| s.mask(0).building_entries().len());
        // Not a data column: a kind's data crew (MaxWorkers / WorkerPlaces) no longer decides it.
        let crew = world.as_ref().map(|w| w.kind_crew(*kind));
        if let Some(c) = crew {
            let expect = if entries > 0 {
                entries.min(255) as u8
            } else {
                sf_game::rts::construction::crew_of(def.max_workers, def.worker_places)
            };
            assert_eq!(c, expect, "kind {kind}");
        }
        out.push_str(&format!(
            "{kind:3} race {:3} entries {entries:2} crew {crew:?} (MaxWorkers {}, WorkerPlaces {})\n",
            def.race, def.max_workers, def.worker_places
        ));
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rtsfix13");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("entries.txt"), &out).unwrap();
    // Every kind the player can place has a footprint with entry cells to stand on.
    for (kind, def) in &rts.buildings {
        if def.worker_places > 0 || def.max_workers > 0 {
            let n = fp
                .buildings
                .get(kind)
                .filter(|s| s.valid)
                .map_or(0, |s| s.mask(0).building_entries().len());
            assert!(n > 0, "kind {kind} has no entry cell");
        }
    }
    // The owner's tower: 4 to 6 builders, out of the footprint (the crossbow tower: 6).
    let tower = fp.buildings[&13].mask(0).building_entries().len();
    assert!(
        (4..=6).contains(&tower),
        "the crossbow tower's entry cells: {tower}"
    );
}

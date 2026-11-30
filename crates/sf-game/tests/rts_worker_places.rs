// SPDX-License-Identifier: GPL-3.0-or-later
//! The worker places of every building kind (r66 rts-r66, item 4).
//!
//! The engine stamps a placed building's worker capacity (`+0x32`) with the type row's `+0x13`
//! byte (0x006D6A80 -> 0x006C8660 / 0x006684E0). The type row keeps the file record's bytes at
//! file offset + 0x0F: `RaceID` (file 2) is read at `+0x11` (0x00668520), `LifePoints` (file 5)
//! at `+0x14` (0x006684A0), so `+0x13` is file offset 4, 2029 `MaxWorkers`; `WorkerPlaces` (file
//! 3, `+0x12`) has no reader in that accessor family. This test walks every kind of the install's
//! catalog and checks what the sim does with each: the stamp equals the column, a kind whose
//! column is 0 or 1 is uncapped at the site (`site_room`, our rule: only a real crew of 2+ caps),
//! and the cap the build menu and the top-up use is exactly the stamp.
//!
//! O5-21 (rtsfix13-final): this is the **data fallback** crew (`crew_of`, used without a
//! footprint catalogue) and a finished building's worker count. A site's builders are its entry
//! cells - `build_entries.rs` guards that rule over all 207 kinds.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod common;

use sf_game::rts::construction::site_room;
use sf_game::rts::RtsCatalog;

#[test]
fn every_kinds_site_room_follows_the_type_rows_max_workers() {
    let Some(install) = common::install_root() else {
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = RtsCatalog::from_database(&db);
    assert_eq!(catalog.buildings.len(), 207);
    let mut by_max = [0usize; 6];
    for def in catalog.buildings.values() {
        // O5-21: the cap is the crew from the data (MaxWorkers, else WorkerPlaces) for every
        // kind; only a kind with neither column is uncapped (every tower has a cap).
        let crew = sf_game::rts::construction::crew_of(def.max_workers, def.worker_places);
        if crew == 0 {
            assert_eq!(site_room(0, crew), usize::MAX, "kind {}", def.id);
            assert_eq!(def.worker_places, 0, "kind {}", def.id);
        } else {
            assert_eq!(site_room(0, crew), usize::from(crew), "kind {}", def.id);
            assert_eq!(
                site_room(usize::from(crew), crew),
                0,
                "kind {} is full",
                def.id
            );
        }
        if def.max_workers == 0 && def.worker_places > 0 {
            assert_eq!(
                site_room(0, crew),
                usize::from(def.worker_places),
                "kind {}",
                def.id
            );
        }
        by_max[usize::from(def.max_workers.min(5))] += 1;
    }
    // 136 kinds have no places (96 with WorkerPlaces 0 as well, 40 towers/headquarters with 1);
    // 39 take one, 32 take five.
    assert_eq!(by_max, [136, 39, 0, 0, 0, 32]);
}

/// Survey (kept ignored): place every kind with six idle workers around and print how many
/// builders the site holds after twenty ticks.
#[test]
#[ignore = "heavy: loads the map once per kind, ~3 min; writes target/rts-r66/site_fill.txt"]
fn survey_site_fill() {
    use sf_game::rts::workers::jobs;
    use sf_game::{Cell, Figure};
    let Some(install) = common::install_root() else {
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = std::sync::Arc::new(RtsCatalog::from_database(&db));
    let mut out = String::new();
    for (&kind, def) in &catalog.buildings {
        let Some(grid) = common::greyfell_grid() else {
            return;
        };
        let mut world = sf_game::World::new(grid, common::job_table(&install));
        world.rts.catalog = Some(catalog.clone());
        world.rts.fast_build = false;
        let side = sf_game::rts::goods::side_of_race(def.race);
        for g in 0..8u8 {
            world.rts.stocks.get_mut(1).add(side, g, 100_000);
        }
        for k in 0..6u16 {
            let mut f = Figure {
                owner: 1,
                race: def.race.max(1),
                cell: Cell::new(180 + k, 275),
                ..Figure::default()
            };
            f.job.id = sf_game::job::JobId::NOTHING;
            f.job.task = sf_game::rts::task::WORKER;
            let slot = world.free_slot().unwrap();
            world.insert(slot, f);
        }
        let site = Cell::new(200, 280);
        let crew = world.nearest_idle_workers(1, site, 1);
        let placed = world.place_building(1, kind, site, 0, &crew);
        let line = match placed {
            Ok(b) => {
                for _ in 0..20 {
                    world.step(&mut sf_game::GridPlanner);
                }
                let n = world
                    .figures()
                    .filter(|(_, f)| {
                        f.building == b
                            && (f.job.id == jobs::BUILDER_WALK || f.job.id == jobs::BUILDER_BUILD)
                    })
                    .count();
                let want = match def.max_workers {
                    0 | 1 => 6,
                    n => usize::from(n).min(6),
                };
                assert_eq!(n, want, "kind {kind}: the site's builders");
                format!(
                    "{kind:3} race {} places {} max {} -> builders {n}\n",
                    def.race, def.worker_places, def.max_workers
                )
            }
            Err(e) => format!(
                "{kind:3} race {} max {} -> {e:?}\n",
                def.race, def.max_workers
            ),
        };
        out.push_str(&line);
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rts-r66");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("site_fill.txt"), out).unwrap();
}

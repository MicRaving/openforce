// SPDX-License-Identifier: GPL-3.0-or-later
//! r70 talkreach: the avatar must walk close enough to a talk object to start the dialog, from
//! every side, whatever the object's footprint (owner report: "does not walk close enough to
//! talk-to objects"). Corpus test: skips when the install or the unpacked tree is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::footprint::FootprintCatalog;
use sf_game::handlers::GameEvent;
use sf_game::{Cell, GridPlanner, MapGrid, World};

fn run(map_name: &str) -> (usize, Vec<String>) {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return (0, vec![]);
    };
    let Some(map) = common::corpus_map(map_name) else {
        eprintln!("skipped: no corpus");
        return (0, vec![]);
    };
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = Arc::new(FootprintCatalog::from_database(&db));
    let grid = MapGrid::from_map_with(&doc, Some(&catalog)).unwrap();
    let mut world = World::new(grid, common::job_table(&install));
    world.footprints = Some(catalog);
    world.place_campaign_objects(&doc);
    let ids: std::collections::BTreeSet<u32> = world
        .map_objects
        .iter()
        .filter(|o| o.script_id != 0)
        .map(|o| o.script_id)
        .collect();
    world.map_objects.mark_dialogs(&ids);
    let objects: Vec<_> = world
        .map_objects
        .iter()
        .filter(|o| o.script_id != 0)
        .cloned()
        .collect();
    let mut tried = 0;
    let mut failed = Vec::new();
    for o in &objects {
        for (dx, dy) in [
            (-1i32, 0i32),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (1, -1),
            (-1, 1),
            (1, 1),
        ] {
            for d in [7i32, 12] {
                let (x, y) = (o.cell.x as i32 + dx * d, o.cell.y as i32 + dy * d);
                if x < 2 || y < 2 {
                    continue;
                }
                let start = Cell::new(x as u16, y as u16);
                let Some(hero) = world.spawn_figure(0, start, 1) else {
                    continue;
                };
                if world.figure(hero).map(|f| f.cell) != Some(start) {
                    let _ = world.take_player_carry(1);
                    continue;
                }
                // The start must share a sector with a walkable cell within the talk reach of the
                // object (an object on a ledge or inside a fence cannot be reached at all).
                let sector = world.grid.sector(start);
                let reachable = (-3i32..=3).any(|ry| {
                    (-3i32..=3).any(|rx| {
                        let c = Cell::new(
                            (o.cell.x as i32 + rx).max(0) as u16,
                            (o.cell.y as i32 + ry).max(0) as u16,
                        );
                        (rx, ry) != (0, 0)
                            && world
                                .grid
                                .cell(c)
                                .is_some_and(|g| g.path_bits != 0 && g.sector == sector)
                    })
                });
                if !reachable {
                    let _ = world.take_player_carry(1);
                    continue;
                }
                tried += 1;
                assert!(world.order_talk_object(hero, o.id));
                let mut ok = false;
                for _ in 0..30000 {
                    world.step(&mut GridPlanner);
                    if world
                        .take_events()
                        .iter()
                        .any(|e| matches!(e, GameEvent::ObjectDialogStarted { .. }))
                    {
                        ok = true;
                        break;
                    }
                }
                if !ok {
                    let at = world.figure(hero).unwrap().cell;
                    failed.push(format!(
                        "n{} obj {} at ({},{}) from ({},{}) ended ({},{}) job {}",
                        o.script_id,
                        o.id,
                        o.cell.x,
                        o.cell.y,
                        start.x,
                        start.y,
                        at.x,
                        at.y,
                        world.figure(hero).unwrap().job.id.0
                    ));
                }
                let _ = world.take_player_carry(1);
                let _ = world.take_events();
            }
        }
    }
    (tried, failed)
}

#[test]
fn every_talk_object_opens_its_dialog_from_every_side() {
    let mut all = Vec::new();
    let mut total = 0;
    for m in [
        "map/campaign/001_liannon.map",
        "map/campaign/000_Greyfell.map",
        "map/campaign/002_eloni.map",
        "map/campaign/004_the_shiel.map",
        "map/campaign/007_northern_windwalls.map",
        "map/campaign/012_howling_mounds.map",
        "map/campaign/013_whisper.map",
        "map/campaign/025_breathing_forest.map",
        "map/campaign/027_sharrowdale.map",
    ] {
        let (t, f) = run(m);
        total += t;
        all.extend(f.into_iter().map(|s| format!("{m}: {s}")));
    }
    eprintln!("tried {total}, failed {}", all.len());
    for f in all.iter().take(40) {
        eprintln!("{f}");
    }
    assert!(all.is_empty(), "{} of {total} talks failed", all.len());
}

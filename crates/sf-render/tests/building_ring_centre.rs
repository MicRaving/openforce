// SPDX-License-Identifier: GPL-3.0-or-later
//! A building's ring and bar stand at the placed mesh's origin: the anchor cell plus the type's
//! turned rotation centre, in world units (0x0086E740, the object-entry case; marks-r64). The
//! expected values are rebuilt here from the footprint data alone, not from the renderer.
//! Skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::sync::Arc;

use sf_game::footprint::FootprintCatalog;
use sf_game::{Cell, JobTable, MapGrid, World};
use sf_render::objects::building_ring_centre;
use sf_render::std_camera::CELL_SIZE;

fn env_path(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

#[test]
fn the_ring_stands_at_the_anchor_plus_the_turned_rotation_centre() {
    let install = env_path(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let cff = install.join("data").join("GameData.cff");
    if !cff.is_file() {
        println!("skip: install absent");
        return;
    }
    let db = sf_data::Database::load(&cff).unwrap();
    let footprints = Arc::new(FootprintCatalog::from_database(&db));
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.rts.footprints = Some(Arc::clone(&footprints));
    let cell = Cell::new(30, 30);
    let mut moved = 0;
    for (kind, shape) in &footprints.buildings {
        if !shape.valid {
            continue;
        }
        for angle in [0u16, 90, 180, 270] {
            let (dx, dy) = shape.mesh_offset(angle);
            let want = [
                (f32::from(cell.x) + dx) * CELL_SIZE,
                (f32::from(cell.y) + dy) * CELL_SIZE,
            ];
            let got = building_ring_centre(&world, *kind, cell, angle);
            assert!(
                (got[0] - want[0]).abs() < 1e-3 && (got[1] - want[1]).abs() < 1e-3,
                "kind {kind} at {angle}: {got:?} != {want:?}"
            );
            if dx.abs() + dy.abs() > 0.01 {
                moved += 1;
                // Off the anchor: a ring read off the cell would sit beside the building.
                let anchor = [f32::from(cell.x) * CELL_SIZE, f32::from(cell.y) * CELL_SIZE];
                assert!((got[0] - anchor[0]).hypot(got[1] - anchor[1]) > 0.01);
            }
        }
    }
    assert!(
        moved > 0,
        "some building's rotation centre is off its anchor"
    );
}

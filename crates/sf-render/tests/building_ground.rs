// SPDX-License-Identifier: GPL-3.0-or-later
//! BLD-1 (regress17): a building's base meets the drawn ground. The engine flattens the footprint
//! to its mean height when it stamps a building (0x006D6FB0 / 0x006D6A80, MAP-01-07, RENDER-01-21)
//! and draws the mesh on the anchor cell's height (`objects::building_transform`, RENDER-05-WORLD:
//! "stand on the cell's vertex height with the 2 cm sink"). So over every footprint cell the
//! terrain mesh vertex the renderer draws must equal the sim grid's height, which in turn is the
//! footprint's one flat height, and the building's base sits on it within the 2 cm sink.
//! Skips without the install and the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::sync::Arc;

use sf_game::footprint::FootprintCatalog;
use sf_game::rts::RtsCatalog;
use sf_game::{Cell, JobTable, MapGrid, World};
use sf_render::live::LiveScene;
use sf_render::objects::{add_building, building_transform, DrawableCache, ObjectLibrary};
use sf_render::terrain::drawn_height;
use sf_render::Art;

/// A drawn height may differ from the grid's by the f32 rounding only.
const TOLERANCE: f32 = 0.005;
/// The base of a building sits this far under the cell's height (`OBJECT_SINK`).
const SINK: f32 = 0.02;

fn env_path(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

struct Fixture {
    world: World,
    art: Art,
    library: ObjectLibrary,
}

fn fixture(map: &str) -> Option<Fixture> {
    let install = env_path(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_path(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let path = corpus.join(map);
    if !install.join("pak").is_dir() || !path.is_file() {
        println!("skip: install or corpus absent");
        return None;
    }
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let footprints = Arc::new(FootprintCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&path).unwrap();
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    world.init_rts(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(footprints),
    );
    let library = ObjectLibrary::load(&art);
    Some(Fixture {
        world,
        art,
        library,
    })
}

/// The footprint cells of a building (solid and field), as the renderer patches them.
fn footprint(world: &World, kind: u8, cell: Cell, angle: u16) -> Vec<Cell> {
    let side = i32::from(world.grid.size());
    world
        .building_cells(kind, angle)
        .into_iter()
        .filter(|(_, _, bits)| bits & 3 != 0)
        .filter_map(|(dx, dy, _)| {
            let x = i32::from(cell.x) + dx;
            let y = i32::from(cell.y) + dy;
            ((0..side).contains(&x) && (0..side).contains(&y))
                .then(|| Cell::new(x as u16, y as u16))
        })
        .collect()
}

/// The worst gap between the drawn terrain vertex and the grid height over `cells`, and the
/// spread of the grid heights (a flattened footprint has none).
fn drawn_gap(live: &LiveScene, world: &World, cells: &[Cell]) -> (f32, u16) {
    let side = usize::from(world.grid.size());
    let mesh = &live.scene.meshes[live.terrain_mesh];
    let mut worst = 0.0f32;
    let (mut lo, mut hi) = (u16::MAX, 0u16);
    for c in cells {
        let h = world.grid.height(*c);
        lo = lo.min(h);
        hi = hi.max(h);
        let drawn = mesh.vertices[usize::from(c.y) * side + usize::from(c.x)].position[1];
        worst = worst.max((drawn - drawn_height(h)).abs());
    }
    (worst, hi - lo)
}

/// Every building the map places: its footprint is one height in the grid, the terrain the
/// renderer draws is that height, and the building's base is on it.
#[test]
#[ignore = "BLD-1: no map in the corpus places buildings at load; kept for when one does"]
fn a_map_placed_buildings_base_meets_the_drawn_ground() {
    let mut checked = 0;
    let mut worst = 0.0f32;
    for map in [
        "map/lan/Ashvale.map",
        "map/lan/Iron_Fields.map",
        "map/campaign/002_eloni.map",
        "map/campaign/004_the_shiel.map",
        "map/campaign/000_Greyfell.map",
    ] {
        let Some(f) = fixture(map) else {
            continue;
        };
        let live = sf_render::live::build_live_scene_with(&f.world, None, None).unwrap();
        for record in f.world.rts.records.values() {
            let cells = footprint(&f.world, record.kind, record.cell, record.angle);
            if cells.is_empty() {
                continue;
            }
            let (gap, spread) = drawn_gap(&live, &f.world, &cells);
            let anchor =
                building_transform(&f.world, record.kind, record.cell, record.angle).0[3][1];
            let base_gap = (anchor + SINK - drawn_height(f.world.grid.height(record.cell))).abs();
            assert_eq!(
                spread, 0,
                "{map}: building {} at {:?}: the footprint is not one height",
                record.kind, record.cell
            );
            assert!(
                gap < TOLERANCE,
                "{map}: building {} at {:?}: the drawn ground is {gap} off the footprint's height",
                record.kind,
                record.cell
            );
            assert!(
                base_gap < TOLERANCE,
                "{map}: building {} at {:?}: the base is {base_gap} off the ground",
                record.kind,
                record.cell
            );
            worst = worst.max(gap).max(base_gap);
            checked += 1;
        }
    }
    eprintln!("{checked} map buildings, worst gap {worst}");
    assert!(checked > 5, "only {checked} buildings checked");
}

/// Buildings placed in play on the steepest free ground: the renderer's patch follows the stamp.
#[test]
fn a_building_placed_on_a_slope_stands_on_the_patched_ground() {
    let Some(mut f) = fixture("map/campaign/000_Greyfell.map") else {
        return;
    };
    let player = 1u16;
    f.world.rts.dev_ignore_requirements.insert(player);
    for side in 0..8 {
        for good in 0..20u8 {
            f.world.rts.stocks.get_mut(player).add(side, good, 100_000);
        }
    }
    let mut live = sf_render::live::build_live_scene_with(&f.world, None, None).unwrap();
    let mut cache = DrawableCache::default();
    let side = f.world.grid.size();
    // The free sites with the steepest 5x5 ground, spaced apart.
    let mut candidates: Vec<(u16, Cell)> = Vec::new();
    for y in (10..side - 10).step_by(7) {
        for x in (10..side - 10).step_by(7) {
            let c = Cell::new(x, y);
            if !f.world.site_free(2, c, 0) {
                continue;
            }
            let (mut lo, mut hi) = (u16::MAX, 0u16);
            for dy in 0..5u16 {
                for dx in 0..5u16 {
                    let h = f.world.grid.height(Cell::new(x + dx - 2, y + dy - 2));
                    lo = lo.min(h);
                    hi = hi.max(h);
                }
            }
            candidates.push((hi - lo, c));
        }
    }
    candidates.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    let mut placed = 0;
    let mut worst_slope = 0;
    for (slope, cell) in candidates.into_iter().take(12) {
        if f.world.place_building(player, 2, cell, 0, &[]).is_err() {
            continue;
        }
        add_building(
            &f.world,
            &f.art,
            &f.library,
            &mut cache,
            2,
            cell,
            0,
            &mut live.scene,
            &mut live.base_transforms,
        );
        let cells = footprint(&f.world, 2, cell, 0);
        let _ = live.patch_terrain(&f.world, &cells);
        let (gap, spread) = drawn_gap(&live, &f.world, &cells);
        assert_eq!(spread, 0, "{cell:?}: the stamp left the footprint uneven");
        assert!(
            gap < TOLERANCE,
            "{cell:?} (slope {slope}): the drawn ground is {gap} off the flattened footprint"
        );
        let anchor = building_transform(&f.world, 2, cell, 0).0[3][1];
        let base = (anchor + SINK - drawn_height(f.world.grid.height(cell))).abs();
        assert!(
            base < TOLERANCE,
            "{cell:?}: the base is {base} off the ground"
        );
        worst_slope = worst_slope.max(slope);
        placed += 1;
    }
    eprintln!("{placed} placed, steepest raw spread {worst_slope}");
    assert!(placed >= 3, "only {placed} sites accepted");
}

/// Every building kind at every turn on sloping ground: the lowest ring of the drawn body (its
/// base) lies on the ground the renderer draws under it - not floating over it and not buried in
/// it by more than the walls' own embedding.
#[test]
fn every_kind_at_every_turn_stands_on_the_slope() {
    use sf_render::math::Vec3;
    let Some(mut f) = fixture("map/campaign/000_Greyfell.map") else {
        return;
    };
    let player = 1u16;
    f.world.rts.dev_ignore_requirements.insert(player);
    for side in 0..8 {
        for good in 0..20u8 {
            f.world.rts.stocks.get_mut(player).add(side, good, 100_000);
        }
    }
    let kinds: Vec<u8> = f
        .world
        .rts
        .footprints
        .as_ref()
        .map(|c| {
            c.buildings
                .iter()
                .filter(|(_, s)| s.valid)
                .map(|(k, _)| *k)
                .collect()
        })
        .unwrap_or_default();
    let mut live = sf_render::live::build_live_scene_with(&f.world, None, None).unwrap();
    let mut cache = DrawableCache::default();
    let side = f.world.grid.size();
    let mut sites: Vec<(u16, Cell)> = Vec::new();
    for y in (12..side - 12).step_by(5) {
        for x in (12..side - 12).step_by(5) {
            let (mut lo, mut hi) = (u16::MAX, 0u16);
            for dy in 0..9u16 {
                for dx in 0..9u16 {
                    let h = f.world.grid.height(Cell::new(x + dx - 4, y + dy - 4));
                    lo = lo.min(h);
                    hi = hi.max(h);
                }
            }
            sites.push((hi - lo, Cell::new(x, y)));
        }
    }
    sites.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    let (mut floating, mut sunk) = (0.0f32, 0.0f32);
    let mut checked = 0;
    for kind in kinds {
        for angle in [0u16, 90, 180, 270] {
            let Some((_, cell)) = sites
                .iter()
                .copied()
                .find(|(_, c)| f.world.site_free(kind, *c, angle))
            else {
                continue;
            };
            if f.world
                .place_building(player, kind, cell, angle, &[])
                .is_err()
            {
                continue;
            }
            let nodes = add_building(
                &f.world,
                &f.art,
                &f.library,
                &mut cache,
                kind,
                cell,
                angle,
                &mut live.scene,
                &mut live.base_transforms,
            );
            let cells = footprint(&f.world, kind, cell, angle);
            let _ = live.patch_terrain(&f.world, &cells);
            let Some(body) = nodes.body else { continue };
            let n = &live.scene.nodes[body];
            let mesh = &live.scene.meshes[n.mesh];
            let world_pts: Vec<Vec3> = mesh
                .vertices
                .iter()
                .map(|v| n.transform.transform_point(Vec3::from_array(v.position)))
                .collect();
            let low = world_pts.iter().map(|p| p.y).fold(f32::MAX, f32::min);
            let (mut kf, mut ks) = (f32::MIN, f32::MAX);
            // Only the base over the flattened footprint is the rule's: a wall or fence that
            // reaches past the footprint stands on the unflattened slope in the engine too.
            let set: std::collections::BTreeSet<(u16, u16)> =
                cells.iter().map(|c| (c.x, c.y)).collect();
            let inside = |p: &Vec3| {
                let (gx, gy) = (
                    p.x / sf_render::std_camera::CELL_SIZE,
                    p.z / sf_render::std_camera::CELL_SIZE,
                );
                if gx < 0.0 || gy < 0.0 {
                    return false;
                }
                let (x0, y0) = (gx.floor() as u16, gy.floor() as u16);
                [(0, 0), (1, 0), (0, 1), (1, 1)]
                    .iter()
                    .all(|(dx, dy)| set.contains(&(x0 + dx, y0 + dy)))
            };
            for p in world_pts.iter().filter(|p| p.y < low + 0.1 && inside(p)) {
                let gap = p.y - sf_render::objects::terrain_height_at(&f.world, p.x, p.z);
                kf = kf.max(gap);
                ks = ks.min(gap);
            }
            eprintln!("kind {kind} angle {angle} at {cell:?}: base gap {ks:.3}..{kf:.3}");
            floating = floating.max(kf);
            sunk = sunk.min(ks);
            checked += 1;
        }
    }
    eprintln!("{checked} placements; worst floating {floating:.3}, worst sunk {sunk:.3}");
    assert!(checked >= 8, "only {checked} placements");
    // Measured over 380 placements (every kind, four turns, the steepest Greyfell ground): the base
    // over the flattened footprint floats at most 0.10 and sinks at most 0.555 (kind 7 embeds its
    // base by that much on flat ground too: the same at every turn and slope, so the model's own).
    assert!(
        floating < 0.15 && sunk > -0.6,
        "over its footprint a base floats {floating} or sinks {sunk}"
    );
}

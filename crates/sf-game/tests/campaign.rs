// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign's data and the two rules the sim owns (CAMPAIGN-01): the map's portals and the
//! player's bind points.
//!
//! Corpus tests: they skip when the install or the unpacked tree is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::Path;

use sf_game::footprint::FootprintCatalog;
use sf_game::{BindPoint, Cell, GridPlanner, MapGrid, World};

fn database(install: &Path) -> sf_data::Database {
    sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap()
}

fn world_of(map: &Path, install: &Path) -> (World, sf_map::MapDocument) {
    let doc = sf_map::MapDocument::load(map).unwrap();
    let footprints = FootprintCatalog::from_database(&database(install));
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, common::job_table(install));
    world.place_campaign_objects(&doc);
    (world, doc)
}

/// The portal records of both maps, as the map bytes and CAMPAIGN-01-01 spell them.
#[test]
fn the_two_maps_carry_the_data_portals() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(greyfell) = common::corpus_map("map/campaign/000_Greyfell.map") else {
        eprintln!("skipped: no corpus");
        return;
    };
    let Some(liannon) = common::corpus_map("map/campaign/001_liannon.map") else {
        eprintln!("skipped: no corpus");
        return;
    };
    let (greyfell_world, _) = world_of(&greyfell, &install);
    let cells: Vec<(u16, u16, u16, u16)> = greyfell_world
        .portals
        .iter()
        .map(|p| (p.cell.x, p.cell.y, p.angle, p.portal_id))
        .collect();
    assert_eq!(
        cells,
        vec![
            (470, 340, 0, 1117),
            (470, 230, 90, 1147),
            (420, 142, 0, 1155)
        ]
    );
    let (liannon_world, _) = world_of(&liannon, &install);
    let cells: Vec<(u16, u16, u16, u16)> = liannon_world
        .portals
        .iter()
        .map(|p| (p.cell.x, p.cell.y, p.angle, p.portal_id))
        .collect();
    assert_eq!(
        cells,
        vec![(112, 23, 95, 1048), (56, 213, 50, 1127), (226, 48, 0, 1128)]
    );
}

/// Tables 2053 and 2052: portal 1117 leads to platform 1 and its file, and the platform lookup
/// reads both spellings of a map path (CAMPAIGN-01-03).
#[test]
fn the_portal_table_names_liannon() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let tables = sf_game::CampaignTables::from_database(&database(&install));
    assert_eq!(tables.portals().count(), 195, "table 2053's row count");
    let target = tables.target(1117).expect("portal 1117");
    assert_eq!((target.platform, target.x, target.y), (1, 114, 23));
    // Table 2053's `Flags` byte is the **route**, not the party (r63, item 3): every forward
    // portal of the campaign carries 1 (Greyfell 1117 -> Liannon, Liannon 1127 -> Eloni, Eloni
    // 1141 -> Leafshade, Leafshade 1170 -> the Shiel) and both back portals carry 0 (Liannon 1048
    // -> Greyfell, the Shiel's 1128). It cannot therefore be the "which units travel" marker the
    // open item looked for; the values are pinned here so the next reader starts from data.
    assert_eq!(target.flags, 1, "1117 Greyfell -> Liannon is forward");
    for forward in [1127u16, 1141, 1170] {
        assert_eq!(
            tables.target(forward).map(|t| t.flags),
            Some(1),
            "portal {forward} is forward"
        );
    }
    for back in [1048u16, 1128] {
        assert_eq!(
            tables.target(back).map(|t| t.flags),
            Some(0),
            "portal {back} is a way back"
        );
    }
    assert_eq!(
        tables.map_file(target.platform).unwrap().replace('\\', "/"),
        "Campaign/001_liannon"
    );
    // Liannon's own portals lead back and onward.
    let back = tables.target(1048).expect("portal 1048");
    assert_eq!((back.platform, back.x, back.y), (63, 470, 338));
    assert_eq!(
        tables.map_file(back.platform).unwrap().replace('\\', "/"),
        "Campaign/000_Greyfell"
    );
    assert_eq!(
        tables.platform_of_map("map\\Campaign\\001_liannon.map"),
        Some(1)
    );
    assert_eq!(
        tables.platform_of_map("map\\Campaign\\000_Greyfell.map"),
        Some(63)
    );
    assert_eq!(
        tables.platform_of_map("D:/unpacked/map/campaign/001_liannon.map"),
        Some(1)
    );
    // The short names the travel window lists come from table 2052's file (the table's own
    // StringID is not the map name in this install; CAMPAIGN-01-14).
    assert_eq!(tables.map_title(63).as_deref(), Some("Greyfell"));
    assert_eq!(tables.map_title(1).as_deref(), Some("Liannon"));
    assert_eq!(
        tables.map_title(207).as_deref(),
        Some("Raven Pass"),
        "Campaign3's P207 prefix"
    );
    // The file number is digits with optional trailing capitals, not just digits: Stoneblade
    // Mountain's map file is `Campaign\008NP_stoneblade_mountain.map`, and the name is what
    // follows the prefix (the editor's rule; `campaign::data::map_title`).
    assert_eq!(
        tables.map_title(11).as_deref(),
        Some("Stoneblade Mountain"),
        "the 008NP prefix is file numbering, not a name"
    );
}

/// Job 102 walks the avatar to the portal; the change-map request comes when the avatar stands
/// inside the portal's circle (CAMPAIGN-01-05, O5-32) and not a tick before.
///
/// The first version of this test pinned the engine's arrival on the portal's own cell ("the step
/// onto the cell raises nothing"); the owner's rule O5-32 (2026-11-22) replaces that half: the
/// circle is the arrival (CAMPAIGN-01-05b). The half that stays: nothing is raised while the
/// avatar is outside the circle.
#[test]
fn the_map_change_comes_when_the_avatar_is_inside_the_circle() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/000_Greyfell.map") else {
        eprintln!("skipped: no corpus");
        return;
    };
    let (mut world, _) = world_of(&map, &install);
    world.platform = 63;
    let portal = world
        .portal_at(Cell::new(470, 340))
        .expect("Greyfell's portal 1117 stands at (470, 340)");
    // Seven cells north of the portal: outside the ring (2.86 cells).
    let hero = world
        .spawn_figure(0, Cell::new(470, 333), 1)
        .expect("a free slot");
    assert!(world.order_use_portal(hero, portal));
    let mut raised = None;
    for _ in 0..400 {
        world.step(&mut GridPlanner);
        let cell = world.figure(hero).unwrap().cell;
        let inside = world.portal_in_ring(cell) == Some(portal);
        if let Some(change) = world.take_map_change() {
            assert!(
                inside,
                "the change came from outside the circle, at {cell:?}"
            );
            raised = Some(change);
            break;
        }
    }
    let change = raised.expect("the walk into the circle raised the change");
    assert_eq!(change.portal_id, 1117);
    assert_eq!(change.player, 1);
}

/// O5-32 over every portal of every campaign map in the corpus: a figure ordered to the portal
/// from a free cell inside the circle (any of them) travels, and one ordered from outside travels
/// on its walk into the circle. Never from outside it.
#[test]
fn every_campaign_portal_travels_from_inside_its_circle() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(greyfell) = common::corpus_map("map/campaign/000_Greyfell.map") else {
        eprintln!("skipped: no corpus");
        return;
    };
    let dir = greyfell.parent().unwrap().to_path_buf();
    let mut maps: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "map"))
        .collect();
    maps.sort();
    let (mut portals, mut inside_runs, mut outside_runs) = (0usize, 0usize, 0usize);
    for map in maps {
        let (mut world, _) = world_of(&map, &install);
        for portal in 0..world.portals.len() {
            let portal_cell = world.portals[portal].cell;
            let id = world.portals[portal].portal_id;
            if id == 0 {
                continue;
            }
            portals += 1;
            // Every cell of the circle in turn: the figure is placed there where the grid lets
            // a figure stand, ordered, and must raise the portal's change within a few ticks.
            let r = sf_game::campaign::PORTAL_RING_CELLS.ceil() as i32;
            let mut tried_inside = 0usize;
            for dy in -r..=r {
                for dx in -r..=r {
                    let x = i32::from(portal_cell.x) + dx;
                    let y = i32::from(portal_cell.y) + dy;
                    let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
                        continue;
                    };
                    let cell = Cell::new(x, y);
                    if world.portal_in_ring(cell) != Some(portal) {
                        continue;
                    }
                    // FIG-JOB-24 (parity212): the order asks the figure's walk sector, so a cell
                    // outside the portal's sector (blocked cells and other components inside the
                    // ring) is refused and not part of this walk test.
                    if world.grid.sector(cell) != world.grid.sector(portal_cell) {
                        continue;
                    }
                    let Some(hero) = world.spawn_figure(0, cell, 1) else {
                        continue;
                    };
                    tried_inside += 1;
                    assert!(world.order_use_portal(hero, portal));
                    let mut raised = None;
                    for _ in 0..40 {
                        world.step(&mut GridPlanner);
                        if let Some(change) = world.take_map_change() {
                            raised = Some(change);
                            break;
                        }
                    }
                    let name = map.file_name().unwrap().to_string_lossy();
                    let change = raised.unwrap_or_else(|| {
                        panic!("{name}: portal {id} at {portal_cell:?}: no travel from {cell:?}")
                    });
                    assert_eq!(change.portal_id, id, "{name}");
                    world.drop_figures(&[hero]);
                    inside_runs += 1;
                }
            }
            assert!(
                tried_inside > 0,
                "no free cell in the circle of portal {id}"
            );
            // And from outside: a free cell 6-8 cells away walks in and travels there, never
            // before it stands in the circle.
            let sector = world.grid.sector(portal_cell);
            let mut walked = false;
            'search: for d in 6..=8i32 {
                for dx in -d..=d {
                    for dy in [-d, d] {
                        let x = i32::from(portal_cell.x) + dx;
                        let y = i32::from(portal_cell.y) + dy;
                        let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
                            continue;
                        };
                        let cell = Cell::new(x, y);
                        // FIG-JOB-24: the order asks the walk sector; a cell in another sector
                        // (blocked ground, a walled-off pocket) is refused and not a walk test.
                        if world.grid.sector(cell) != sector {
                            continue;
                        }
                        let Some(hero) = world.spawn_figure(0, cell, 1) else {
                            continue;
                        };
                        assert!(world.order_use_portal(hero, portal));
                        let mut raised = None;
                        for _ in 0..600 {
                            world.step(&mut GridPlanner);
                            let here = world.figure(hero).map(|f| f.cell);
                            if let Some(change) = world.take_map_change() {
                                let here = here.unwrap();
                                assert_eq!(
                                    world.portal_in_ring(here),
                                    Some(portal),
                                    "portal {id}: travelled from outside the circle at {here:?}"
                                );
                                raised = Some(change);
                                break;
                            }
                        }
                        world.drop_figures(&[hero]);
                        if raised.is_some() {
                            walked = true;
                            outside_runs += 1;
                            break 'search;
                        }
                    }
                }
            }
            // A portal walled in on every side within 8 cells has no walk to test; it still
            // passed the inside runs above.
            let _ = walked;
        }
    }
    assert!(portals >= 30, "only {portals} portals found in the corpus");
    assert!(inside_runs >= portals);
    assert!(
        outside_runs >= portals / 2,
        "only {outside_runs} outside walks"
    );
}

/// Binding to Liannon's bindstone appends `{1, 131, 116}` to the player's bind points - the save
/// evidence of CAMPAIGN-01-15 - takes the free stone, and a second bind does not duplicate it.
/// (Until 2026-12-26 this test pinned the claim as the source of the entry; 0x006B9D30 writes
/// none, the Bind button 0x00627BF0 does.)
#[test]
fn a_bound_bindstone_becomes_a_bind_point() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/001_liannon.map") else {
        eprintln!("skipped: no corpus");
        return;
    };
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let footprints = FootprintCatalog::from_database(&database(&install));
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, common::job_table(&install));
    world.platform = 1;
    world.init_rts(&doc, None, None);
    let stone = world
        .rts
        .monuments
        .values()
        .find(|m| m.is_bindstone())
        .expect("Liannon's bindstone at (131, 116)")
        .object;
    let hero = world
        .spawn_figure(0, Cell::new(128, 116), 1)
        .expect("a free slot");
    let dead = world.figure(hero).is_some_and(|f| !f.is_free());
    assert!(dead, "the avatar stands for the bind");
    world.bind_stone(1, Cell::new(131, 116));
    assert_eq!(world.rts.monuments.get(&stone).map(|m| m.owner), Some(1));
    world.bind_stone(1, Cell::new(131, 116));
    assert_eq!(
        world.bind_points,
        vec![BindPoint {
            platform: 1,
            x: 131,
            y: 116
        }]
    );
    assert!(!world.add_bind_point(BindPoint::at(1, Cell::new(131, 116))));
    assert_eq!(
        world.active_bind_point(),
        Some(BindPoint::at(1, Cell::new(131, 116)))
    );
}

/// The avatar comes back on the bound stone's cell with its life filled (CAMPAIGN-01-16, the
/// placement rule is the lane's draft; the cell is the engine's free-place search).
#[test]
fn the_avatar_respawns_on_the_bound_stone() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/001_liannon.map") else {
        eprintln!("skipped: no corpus");
        return;
    };
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let footprints = FootprintCatalog::from_database(&database(&install));
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, common::job_table(&install));
    world.platform = 1;
    world.init_rts(&doc, None, None);
    let stone = world
        .rts
        .monuments
        .values()
        .find(|m| m.is_bindstone())
        .unwrap()
        .cell;
    let hero = world.spawn_figure(0, Cell::new(128, 116), 1).unwrap();
    world.bind_stone(1, stone);
    world.deal_damage(0, hero, 0x7FFF);
    assert!(world
        .figure(hero)
        .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::DEAD)));
    let cell = world.respawn_player(1).expect("a bind point on this map");
    // The stone's own cell is blocked by its footprint (flags 0x222C); the free-place search
    // starts at the point and scans square rings from dx,dy = -1 first, so the avatar comes back
    // on (130, 115).
    assert_eq!(cell, Cell::new(130, 115));
    let f = world.figure(hero).unwrap();
    assert!(!f.has_flag(sf_game::figure::figure_flags::DEAD));
    assert_eq!(f.stats.life.current(), i32::from(f.stats.life.max()));
}

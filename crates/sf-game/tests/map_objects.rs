// SPDX-License-Identifier: GPL-3.0-or-later
//! The map-object table against the corpus (SCRIPT-02-06): Greyfell's 1,721 rows of the start
//! save's chunk `0x12` (SAVE-01-T3), the portal types and the anchor rule. Skips without the
//! corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::objects::{MapObjectTable, PORTAL_OBJECT};
use sf_game::rts::objects::MapObjects;
use sf_game::Cell;

fn greyfell_table() -> Option<(MapObjectTable, MapObjects)> {
    let install = common::install_root()?;
    let map = common::corpus_map("map/campaign/000_Greyfell.map")?;
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = sf_game::rts::RtsCatalog::from_database(&db);
    let table = MapObjectTable::from_map(&doc);
    let rts = MapObjects::from_map(&doc, &catalog.object_amount);
    Some((table, rts))
}

#[test]
fn greyfell_has_the_start_saves_1721_objects_in_order() {
    let Some((table, rts)) = greyfell_table() else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    assert_eq!(table.len(), 1721, "the start save's 0x12 rows");
    let ids: Vec<u16> = table.iter().map(|o| o.id).collect();
    assert_eq!(ids, (1..=1721).collect::<Vec<u16>>());
    // Every id the object manager knows, in the same order. The RTS table may add chunk-`0x14`
    // resources after the specials; on Greyfell there are none.
    let rts_ids: Vec<u16> = rts.used.iter().copied().collect();
    assert_eq!(ids, rts_ids, "the object-manager numbering");
}

#[test]
fn the_portals_and_specials_are_objects_with_their_extra_data() {
    let Some((table, _)) = greyfell_table() else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    let portal = table
        .at(Cell::new(470, 340))
        .expect("Greyfell's portal 1117 object");
    assert_eq!(portal.kind, PORTAL_OBJECT);
    assert_eq!(portal.xdata.get(&0x1F), Some(&1117));
    let bindstone = table
        .at(Cell::new(62, 249))
        .expect("the start point's bindstone");
    assert_eq!(bindstone.kind, 0x301);
}

#[test]
fn object_exist_is_the_anchor_and_its_type() {
    let Some((mut table, _)) = greyfell_table() else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    let Some((cell, object)) = table
        .iter()
        .find(|o| sf_game::objects::is_misc(o.kind))
        .map(|o| (o.cell, o.clone()))
    else {
        panic!("Greyfell has misc objects (gates, props)");
    };
    assert!(table.exists(cell, object.kind));
    assert!(!table.exists(cell, object.kind.wrapping_add(1)));
    // A `ChangeObject` reaches the type: the gate's scripted open/closed swap.
    let other = if object.kind == 803 { 809 } else { 803 };
    assert!(table.change(cell, other, None));
    assert!(table.exists(cell, other));
    assert!(!table.exists(cell, object.kind));
    // A bound object leaves the anchor.
    assert!(table.set(cell, 0, 0, true, false));
    assert!(table.at(cell).is_none());
}

/// The tutorial's stone gates (CAMPAIGN-MAPS §6.2, the round-33 "walks the tutorial" item): the
/// `0x1D` objects of type 2141 (SteinTorGross closed, n3276/3277/3280) block the doorway, and a
/// script's `ChangeObject` to the open 2162 must free exactly those cells — the walk through the
/// open gate is the prologue's own instruction. Skips without the corpus.
#[test]
fn a_changed_gate_frees_its_footprint_and_the_path_follows() {
    use std::sync::Arc;

    use sf_game::footprint::FootprintCatalog;
    use sf_game::{JobTable, World};

    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/tutorial.map") else {
        eprintln!("skipped: corpus not found");
        return;
    };
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = Arc::new(FootprintCatalog::from_database(&db));
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(&catalog)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    world.footprints = Some(catalog);
    world.place_campaign_objects(&doc);

    // n3276's door: the closed stone gate at (157,426) facing 135.
    let gate = Cell::new(157, 426);
    assert_eq!(
        world.map_objects.at(gate).map(|o| o.kind),
        Some(2141),
        "SteinTorGross closed"
    );
    // The window around the gate, cell by cell: what was passable before the change.
    let window = |world: &World| {
        let mut out = Vec::new();
        for dy in -8i32..=8 {
            for dx in -8i32..=8 {
                let (Ok(x), Ok(y)) = (
                    u16::try_from(i32::from(gate.x) + dx),
                    u16::try_from(i32::from(gate.y) + dy),
                ) else {
                    continue;
                };
                let cell = Cell::new(x, y);
                out.push((cell, world.grid.passable(cell)));
            }
        }
        out
    };
    let before = window(&world);
    assert!(
        !before
            .iter()
            .any(|&(cell, passable)| cell == gate && passable),
        "the closed gate blocks its anchor"
    );

    // The script's open: the doorway cells lose their blocked bits, and the path bits and the
    // sectors follow (the walk through the open gate is orderable).
    assert!(world.change_map_object(gate, 2162, None), "the gate opens");
    let after = window(&world);
    let freed: Vec<Cell> = before
        .iter()
        .zip(&after)
        .filter(|((_, was), (_, now))| !*was && *now)
        .map(|((cell, _), _)| *cell)
        .collect();
    assert!(
        !freed.is_empty(),
        "the open gate frees cells the closed one blocked"
    );
    for cell in &freed {
        assert!(
            world.grid.flags(*cell) & sf_game::map::cell_flags::BLOCKED == 0,
            "{cell:?} stays blocked"
        );
    }
    // The path graph was rebuilt with the freed cells in it: each freed doorway cell is wired
    // into the walkable world (path bits to a passable neighbour, a sector of its own) — the
    // walk through the open gate is orderable.
    for cell in &freed {
        assert_ne!(world.grid.sector(*cell), 0, "{cell:?} joined no sector");
        assert_ne!(
            world.grid.cell(*cell).map(|c| c.path_bits),
            Some(0),
            "{cell:?} has no way out"
        );
    }
    // And the freed doorway connects to the road that was walkable before: some passable-before
    // cell beside it shares its sector (the relabel around the region merged the two sides).
    let joined = freed.iter().any(|f| {
        (0..8)
            .filter_map(|d| f.step(sf_game::Direction::new(d)))
            .any(|n| {
                before.iter().any(|&(cell, was)| cell == n && was)
                    && world.grid.sector(n) == world.grid.sector(*f)
            })
    });
    assert!(joined, "the freed doorway joins the road's sectors");

    // And the road the prologue walks: after the gate opens, the hut (140,395) reaches the soul
    // stone's area (176,436) — the walk the round-33 build refused.
    let mut seen = std::collections::BTreeSet::new();
    let mut queue = std::collections::VecDeque::new();
    let start = Cell::new(140, 395);
    seen.insert(start);
    queue.push_back(start);
    while let Some(cell) = queue.pop_front() {
        for d in 0..8u8 {
            let Some(next) = cell.step(sf_game::Direction::new(d)) else {
                continue;
            };
            if world.grid.passable(next) && seen.insert(next) {
                queue.push_back(next);
            }
        }
    }
    assert!(
        seen.contains(&Cell::new(176, 436)),
        "the road to the soul stone is walkable once the gate is open"
    );

    // The live update leaves the node graph a full rebuild makes (PATH-01-13), so the change
    // path and the load path of a save without a table (`rebuild_quads`) agree: the same leaves,
    // sectors and neighbour sets, and the same routes. The node numbers and the lists' order are
    // the in-place table's own; with the lists in the build's order the routes are the build's
    // leaf for leaf, and for these probes the table as it stands answers the same too.
    use crate::quad_incremental::{assert_same_graph, in_order_of, route_blocks};
    let probes = [
        (Cell::new(140, 395), Cell::new(176, 436)),
        (Cell::new(165, 440), Cell::new(150, 415)),
    ];
    let live = world.quads.clone();
    world.rebuild_quads();
    let whole = world.quads.clone();
    assert_same_graph(&live, &whole, 0);
    let ordered = in_order_of(&live, &whole);
    let mut crossed = false;
    for (a, b) in probes {
        let reference = whole.route(a, b).map(|r| route_blocks(&whole, &r));
        crossed |= reference.is_some();
        for tree in [&ordered, &live] {
            assert_eq!(
                tree.route(a, b).map(|r| route_blocks(tree, &r)),
                reference,
                "a rebuild changes the route {a:?} -> {b:?}"
            );
        }
    }
    assert!(crossed, "the probes cross a coarse route");

    // And the planner agrees: a figure beside the hut ordered to the stone's area walks (no
    // no-way), through the opened gate. The hut's own cell is the bindstone's blocked anchor,
    // so the walker stands on the free cell the materialise placement picks.
    let stand = world.free_standing_near(start, 0, 8).expect("a free cell");
    let hero = world.spawn_figure(0, stand, 1).expect("the walker");
    world.start_idle(hero);
    assert!(
        world.issue(
            hero,
            sf_game::orders::Order::Walk {
                to: Cell::new(176, 436),
                run: true
            },
            sf_game::orders::OrderMode::Now
        ),
        "the walk order is taken"
    );
    let mut planner = sf_game::GridPlanner;
    for _ in 0..40 {
        world.tick += 1;
        world.step(&mut planner);
    }
    let walker = world.figure(hero).unwrap();
    assert!(
        !walker.has_flag(sf_game::figure::figure_flags::NO_WAY_TO_TARGET),
        "the planner refuses the walk across the open gate (cell {:?}, job {})",
        walker.cell,
        walker.job.id.0
    );
}

/// The slot cells of Greyfell's specials (0x006B8140, the cells a figure approaches the object
/// on and the claim's enemy test measures from, RTS-01-04): the T-001 start save's four `0x33`
/// records hold 23, 4, 5 and 4 cells (SAVE-01; 23 for the human monument at (194,293)).
/// Skips without the corpus.
#[test]
fn greyfells_specials_have_the_start_saves_slot_counts() {
    use sf_game::footprint::FootprintCatalog;
    use sf_game::rts::MapObjects;

    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/000_Greyfell.map") else {
        eprintln!("skipped: corpus not found");
        return;
    };
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = FootprintCatalog::from_database(&db);
    let slots = |kind: u16, angle: u16| {
        catalog
            .objects
            .get(&kind)
            .map_or(0, |shape| shape.mask(angle).slot_offsets().len())
    };
    let specials = MapObjects::from_map(&doc, &Default::default()).specials;
    let monument = specials.iter().find(|s| s.kind == 0x303).unwrap();
    assert_eq!(monument.cell, Cell::new(194, 293));
    assert_eq!(slots(monument.kind, monument.angle), 23);
    let mut counts: Vec<usize> = specials.iter().map(|s| slots(s.kind, s.angle)).collect();
    counts.sort_unstable();
    assert_eq!(counts, [4, 4, 5, 23]);
}

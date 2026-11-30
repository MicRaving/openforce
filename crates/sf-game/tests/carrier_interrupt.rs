// SPDX-License-Identifier: GPL-3.0-or-later
//! O5-24: a worker carrying a good that is taken off its delivery walk by an area gather order
//! (collect wood / stone / iron: 0x006FB12A, 0x006FB1CC, 0x006FB26E write the carried-good byte
//! to 0) loses the good. The walk orders keep it (0x006FBBFB has no such write).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod common;

use sf_game::rts::objects::Resource;
use sf_game::{Cell, Figure, World};

fn carrier() -> Option<(World, u16)> {
    let install = common::install_root()?;
    let mut world = World::new(common::greyfell_grid()?, common::job_table(&install));
    let mut f = Figure {
        owner: 1,
        race: 1,
        cell: Cell::new(180, 275),
        ..Figure::default()
    };
    f.job.id = sf_game::job::JobId::NOTHING;
    f.job.task = sf_game::rts::task::WORKER;
    f.good = 3; // a log in the hands
    let slot = world.free_slot().unwrap();
    world.insert(slot, f);
    Some((world, slot))
}

/// A carrier in a world with the RTS catalog, footprints and a full stock.
fn carrier_with_catalog() -> Option<(World, u16)> {
    use std::sync::Arc;
    let (mut world, w) = carrier()?;
    let install = common::install_root()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    world.rts.catalog = Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db)));
    world.rts.footprints = Some(Arc::new(
        sf_game::footprint::FootprintCatalog::from_database(&db),
    ));
    world.rts.fast_build = false;
    let side = sf_game::rts::goods::side_of_race(1);
    for g in 0..8u8 {
        world.rts.stocks.get_mut(1).add(side, g, 100_000);
    }
    Some((world, w))
}

/// The first free cell near the base where a hut (kind 4) fits.
fn site_cell(world: &World) -> Cell {
    for r in 0..30u16 {
        for dy in 0..=2 * r {
            for dx in 0..=2 * r {
                let at = Cell::new(200 + dx - r, 280 + dy - r);
                if world.site_free(4, at, 0) {
                    return at;
                }
            }
        }
    }
    panic!("no site for a hut");
}

fn carried(world: &World, w: u16) -> u8 {
    world.figure(w).unwrap().good
}

/// The object gather order (a click on a tree) is an assignment to a work job: the load goes
/// (the owner's rule; the engine's object gather does not clear it).
#[test]
fn the_object_gather_order_drops_the_good() {
    let Some((mut world, w)) = carrier_with_catalog() else {
        println!("skip: install or corpus absent");
        return;
    };
    world.rts.objects.resources.insert(
        900,
        sf_game::rts::objects::ResourceObject::placed(0x205, Cell::new(184, 277), 0, 80),
    );
    assert_eq!(carried(&world, w), 3);
    assert!(world.order_gather(w, 900), "the order is taken");
    assert_eq!(carried(&world, w), 0, "gathering elsewhere drops the log");
}

/// Go-to-work at a finished building drops the load; a refused order (an unfinished building)
/// leaves the worker as it was.
#[test]
fn go_to_work_drops_the_good_but_a_refused_order_keeps_it() {
    let Some((mut world, w)) = carrier_with_catalog() else {
        println!("skip: install or corpus absent");
        return;
    };
    let hut = {
        let at = site_cell(&world);
        world.place_building(1, 4, at, 0, &[])
    }
    .unwrap();
    // An unfinished building refuses the worker (0x006F9CB3): the good stays.
    assert!(!world.employ(w, hut));
    assert_eq!(carried(&world, w), 3, "a refused order changes nothing");
    world.complete_building(hut);
    assert!(world.employ(w, hut));
    assert_eq!(
        carried(&world, w),
        0,
        "the load is dropped on the way to work"
    );
}

/// A build order and a repair order start the builder's job: the load goes.
#[test]
fn build_and_repair_orders_drop_the_good() {
    let Some((mut world, w)) = carrier_with_catalog() else {
        println!("skip: install or corpus absent");
        return;
    };
    let site = {
        let at = site_cell(&world);
        world.place_building(1, 4, at, 0, &[])
    }
    .unwrap();
    assert_eq!(carried(&world, w), 3);
    world.order_build(&[w], site);
    assert_eq!(carried(&world, w), 0, "a builder carries nothing");

    // Repair: a finished, damaged building.
    world.complete_building(site);
    {
        let r = world.rts.records.get_mut(&site).unwrap();
        r.health = r.life_current_max / 2;
    }
    world.figure_mut(w).unwrap().good = 3;
    world.order_repair(&[w], site);
    assert_eq!(carried(&world, w), 0, "a repairer carries nothing");
}

/// The automatic pick: the construction top-up sends an idle worker (it may stand idle with a
/// load) to an unfinished site: the load goes.
#[test]
fn the_top_up_pick_drops_the_good() {
    let Some((mut world, w)) = carrier_with_catalog() else {
        println!("skip: install or corpus absent");
        return;
    };
    let _site = {
        let at = site_cell(&world);
        world.place_building(1, 4, at, 0, &[])
    }
    .unwrap();
    assert_eq!(carried(&world, w), 3);
    for _ in 0..3 {
        world.step(&mut sf_game::GridPlanner);
    }
    assert_eq!(
        carried(&world, w),
        0,
        "the idle worker is picked for the site"
    );
}

/// Not an assignment to another job: a plain walk and a stop keep the good (the engine's walk
/// and stop orders do not write it, 0x006FBBFB / 0x006FD571).
#[test]
fn a_plain_walk_or_stop_keeps_the_good() {
    let Some((mut world, w)) = carrier_with_catalog() else {
        println!("skip: install or corpus absent");
        return;
    };
    world.order_walk(w, Cell::new(185, 277), false);
    assert_eq!(carried(&world, w), 3, "a walk keeps the load");
    world.order_stop(w);
    assert_eq!(carried(&world, w), 3, "a stop keeps the load");
}

#[test]
fn an_area_gather_order_makes_the_carrier_lose_its_good() {
    let Some((mut world, w)) = carrier() else {
        println!("skip: install or corpus absent");
        return;
    };
    assert_eq!(world.figure(w).unwrap().good, 3);
    for resource in [Resource::Tree, Resource::Stone, Resource::Iron] {
        world.figure_mut(w).unwrap().good = 3;
        assert!(world.order_gather_area(w, Cell::new(181, 275), resource));
        assert_eq!(
            world.figure(w).unwrap().good,
            0,
            "{resource:?}: the carried good is gone"
        );
    }
}

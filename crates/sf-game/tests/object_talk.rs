// SPDX-License-Identifier: GPL-3.0-or-later
//! Talking to a scripted map object (INPUT-01-07): the order, job 110 on a kind-3 target, the
//! arrival and the dialog start event the script host answers with the object's script id.
//!
//! Corpus test: skips when the install or the unpacked tree is absent.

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

#[test]
fn the_avatar_walks_to_a_greyfell_gravestone_and_the_dialog_starts() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/000_Greyfell.map") else {
        eprintln!("skipped: no corpus");
        return;
    };
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = Arc::new(FootprintCatalog::from_database(&db));
    let grid = MapGrid::from_map_with(&doc, Some(&catalog)).unwrap();
    let mut world = World::new(grid, common::job_table(&install));
    world.footprints = Some(catalog);
    world.place_campaign_objects(&doc);

    // The scripted object n4879 at (163,223) (CAMPAIGN-WALK §4, stall 1).
    let object = world
        .map_objects
        .iter()
        .find(|o| o.script_id == 4879)
        .expect("Greyfell's object with script id 4879")
        .clone();
    assert_eq!(object.cell, Cell::new(163, 223));
    // Only an object whose script registers a dialog is one (the record's flag byte 8; the
    // retail start save has it on n4879 and not on n4802, a cave with no dialog script).
    assert!(
        world.talk_object(object.id).is_none(),
        "no dialog marked yet"
    );
    let marked = world.map_objects.mark_dialogs(&[4879].into());
    assert_eq!(marked, 1);
    assert!(world.talk_object(object.id).is_some(), "a talk object");
    let silent = world
        .map_objects
        .iter()
        .find(|o| o.script_id == 4802)
        .expect("Greyfell's object with script id 4802")
        .id;
    assert!(world.talk_object(silent).is_none());
    // An object without a script id is not one.
    let plain = world
        .map_objects
        .iter()
        .find(|o| o.script_id == 0)
        .unwrap()
        .id;
    assert!(world.talk_object(plain).is_none());

    // The hero starts on a standing cell 6-8 cells from the object.
    let hero = world.spawn_figure(0, Cell::new(10, 10), 1).unwrap();
    let start = (6..=8u16)
        .flat_map(|d| {
            [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)].map(|(dx, dy)| {
                (
                    object.cell.x as i32 + dx * d as i32,
                    object.cell.y as i32 + dy * d as i32,
                )
            })
        })
        .map(|(x, y)| Cell::new(x as u16, y as u16))
        .find(|c| {
            world.figure_mut(hero).unwrap().cell = *c;
            world.standing_place_near(hero, *c, 0) == Some(*c)
        })
        .expect("a standing cell near the object");
    world.figure_mut(hero).unwrap().cell = start;
    world.figure_mut(hero).unwrap().destination = start;
    assert!(!world.order_talk_object(hero, plain), "refused");
    assert!(world.order_talk_object(hero, object.id));

    let mut started = None;
    for _ in 0..600 {
        world.step(&mut GridPlanner);
        for e in world.take_events() {
            if let GameEvent::ObjectDialogStarted {
                avatar,
                object: id,
                script_id,
            } = e
            {
                started = Some((avatar, id, script_id, world.figure(hero).unwrap().cell));
            }
        }
        if started.is_some() {
            break;
        }
    }
    let (avatar, id, script_id, at) = started.expect("the dialog starts");
    assert_eq!((avatar, id, script_id), (hero, object.id, 4879));
    let reach =
        at.x.abs_diff(object.cell.x)
            .max(at.y.abs_diff(object.cell.y));
    assert!(reach <= 3, "stopped {reach} cells from the object");
    // The avatar faces the object it talks to (DIALOG-01-19).
    assert_eq!(
        Some(world.figure(hero).unwrap().direction),
        sf_game::handlers::direction_toward(at, object.cell),
        "the avatar turned to the object"
    );
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! EFFECT-02-R41-mapfx41-1: a map's own effects script (`script/P<N>/EffectsP<N>.lua`, run by the
//! platform's npc-0 definition, `GdsBase.lua`) lights its campfires and torches at night and puts
//! them out by day. Skips when the install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::{GridPlanner, JobTable, MapGrid, World};
use sf_scriptapi::ScriptApi;

fn host(platform: u32) -> Option<(ScriptApi, World)> {
    let install = common::install_root()?;
    let mut api = ScriptApi::new(&install, platform).expect("script host");
    let mut world = World::new(MapGrid::flat(512), JobTable::from_millis(&[]));
    api.load(&sf_scriptapi::loader::figures_of(&world));
    eprintln!("errors: {:?}", api.errors());
    world.tick = 0;
    Some((api, world))
}

fn run_to(api: &mut ScriptApi, world: &mut World, tick: u64) {
    while world.tick < tick {
        world.step(&mut GridPlanner);
        api.pump(world);
    }
}

fn names(api: &ScriptApi, at: (u16, u16)) -> Vec<String> {
    api.cutscene()
        .world_effects
        .get(&at)
        .map(|l| l.iter().map(|e| e.name.clone()).collect())
        .unwrap_or_default()
}

#[test]
fn greyfell_campfires_and_torches_burn_at_night_only() {
    let Some((mut api, mut world)) = host(63) else {
        eprintln!("skipped: install not found");
        return;
    };
    // 07:00 at tick 0: by day nothing burns.
    run_to(&mut api, &mut world, 200);
    assert!(api.cutscene().world_effects.is_empty(), "no fire by day");
    // 19:00 is tick 7200; the toggle polls every 60 ticks.
    run_to(&mut api, &mut world, 7_400);
    for at in [(175u16, 161u16), (191, 167), (195, 153)] {
        assert_eq!(names(&api, at), ["Campfire"], "campfire at {at:?}");
    }
    // 4 bridge + 7 village + 32 town torches; Stadt28 and Stadt32 share a cell (436,168).
    let torches: usize = api
        .cutscene()
        .world_effects
        .values()
        .map(|l| l.iter().filter(|e| e.name == "Torch").count())
        .sum();
    assert_eq!(torches, 43);
    for at in [
        (71u16, 151u16),
        (101, 144),
        (299, 219),
        (391, 246),
        (452, 306),
    ] {
        assert_eq!(names(&api, at), ["Torch"], "torch at {at:?}");
    }
    // 05:00 is tick 13,200: the campfires go out, the torches smoke for 5 s (`TorchOff`) and
    // are then gone too.
    run_to(&mut api, &mut world, 13_190);
    assert_eq!(names(&api, (71, 151)), ["Torch"], "still lit at 04:59");
    let mut smoked = false;
    while world.tick < 13_400 && !smoked {
        let next = world.tick + 10;
        run_to(&mut api, &mut world, next);
        smoked = names(&api, (71, 151)) == ["TorchOff"];
    }
    assert!(smoked, "the torch smokes once the day begins");
    // Every toggle polls on its own 60-tick phase: a minute after dawn they have all run.
    run_to(&mut api, &mut world, 13_270);
    assert!(
        names(&api, (175, 161)).is_empty(),
        "the campfire is out by day"
    );
    run_to(&mut api, &mut world, 14_000);
    assert!(
        api.cutscene().world_effects.is_empty(),
        "nothing burns by day"
    );
}

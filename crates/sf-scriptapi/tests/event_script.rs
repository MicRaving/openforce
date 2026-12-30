// SPDX-License-Identifier: GPL-3.0-or-later
//! What a script does to the weather (`Atmosphere:WeatherActivate`, 0x007BD5E0 -> 0x00879330,
//! WORLD-01-03), through the shipped console function and through an event script of our own
//! ([`ScriptApi::run_event_script`]).
//!
//! Skips when the install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::{GridPlanner, MapGrid, World};
use sf_scriptapi::ScriptApi;

/// An empty world on a free game's platform, a few ticks in, so its first weather roll is over.
fn run() -> Option<(World, ScriptApi)> {
    let install = common::install_root()?;
    let mut world = World::new(MapGrid::empty(64), common::job_table(&install));
    world.set_weather_roulette(vec![100]);
    let mut api = ScriptApi::new(&install, 6666).expect("script host");
    for _ in 0..5 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    Some((world, api))
}

#[test]
fn the_shipped_weather_function_reaches_the_world() {
    let Some((mut world, mut api)) = run() else {
        println!("skip: install absent");
        return;
    };
    assert_eq!(world.weather.slot, 0, "the map's own roll");
    api.eval("dofile('script/ConWeatherInit.lua')")
        .expect("the console's weather script loads");

    // `AtmoWeather(weather, time)`: no time is a switch at once; it always re-arms.
    api.eval("AtmoWeather(2)").unwrap();
    assert_eq!(
        world.weather.slot, 0,
        "the world changes with the pump only"
    );
    api.pump(&mut world);
    let tick = world.tick as u32;
    assert_eq!((world.weather.slot, world.weather.ramp(tick)), (2, 1.0));
    assert_eq!(world.weather.last_roll_step, tick);
    let roll = u32::from(world.weather_roll);
    assert_eq!(
        world.weather.next_roll_step,
        tick + 300 + 600 + 1200 * roll / 100
    );

    // With a time it blends from here.
    api.eval("AtmoWeather(1, 5)").unwrap();
    api.pump(&mut world);
    assert_eq!((world.weather.slot, world.weather.ramp(tick)), (1, 0.0));

    // Past the shipped eight the function itself does nothing.
    api.eval("AtmoWeather(8)").unwrap();
    api.pump(&mut world);
    assert_eq!(world.weather.slot, 1);

    // The console's own way to the object is the same object.
    api.eval("GameView:GetAtmosphere():WeatherActivate(3, 0, 0)")
        .unwrap();
    api.pump(&mut world);
    assert_eq!(world.weather.slot, 3);
    assert!(
        api.eval("Atmosphere:WeatherActivate(3)").is_err(),
        "the wrapper wants all three numbers"
    );
}

#[test]
fn an_event_script_joins_the_running_platform() {
    let Some((mut world, mut api)) = run() else {
        println!("skip: install absent");
        return;
    };
    let machines = api.model().machines.len();
    api.run_event_script(
        "storm.lua",
        b"function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)
            BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)
            OnOneTimeEvent{ Conditions = {}, Actions = { SetGlobalFlagTrue{Name = 'StormCame'} } }
            Atmosphere:WeatherActivate(2, 0, 1)
            EndDefinition()
        end",
    )
    .expect("the script makes its machine");
    assert_eq!(api.model().machines.len(), machines + 1);
    for _ in 0..5 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    assert_eq!(world.weather.slot, 2);
    assert_eq!(
        api.global_flag("gfStormCame"),
        Some(1),
        "its event ran in the pump"
    );

    // A script that defines no machine is an error, and so is one that does not parse.
    assert!(api.run_event_script("empty.lua", b"x = 1").is_err());
    assert!(api.run_event_script("broken.lua", b"function (").is_err());
}

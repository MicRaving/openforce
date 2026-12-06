// SPDX-License-Identifier: GPL-3.0-or-later
//! The day clock and the script stores of batch six on a loaded Gold world (`SF2-WORLD-DAYTIME`,
//! `SF2-WORLD-SCRIPTSTORES`): the clock moves with the tick and wraps on its own day, and the
//! clock, the purse, the kill counters and the weather all survive `write_state`/`read_state`.
//!
//! Without `SPELLFORCE2_INSTALL` the test reports that it skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf2_game::daytime::{DayTime, UNITS_PER_DAY};
use sf2_game::World;

use crate::westguard::{fixture, load};

#[test]
fn the_world_clock_moves_with_the_tick_and_wraps_its_day() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mut world = load(&fixture);
    // A load starts at the engine's counter 0, which the day reader places at 10:00.
    assert_eq!(world.day_time(), DayTime::start());
    assert!((world.day_time().hour() - 10.0).abs() < 1e-4);
    for _ in 0..100 {
        world.step();
    }
    let moved = world.day_time();
    assert_eq!(moved.counter(), 100.0, "one counter unit per 100 ms tick");
    // The counter wraps into its own day: 14,400 units is back to the start's hour.
    let mut wrapped = DayTime::start();
    wrapped.advance(UNITS_PER_DAY);
    assert_eq!(wrapped, DayTime::start());
    // And the hour the scripts read moves on with it.
    assert!((moved.hour() - 10.0).abs() > 0.0);
}

#[test]
fn the_clock_and_the_batch_six_stores_survive_a_save() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mut world = load(&fixture);
    world.set_day_time(DayTime::at_hour(20.0));
    world.give_money("pl_Human", 700);
    world.take_money("pl_Human", 250);
    world.kills_mut().increment("pl_Human", 71);
    world.kills_mut().increment("pl_Human", 71);
    let tick = world.tick();
    world
        .weather_mut()
        .set("base/sound/00_atmoset_lake.xml", true, 1_500, tick);
    // A clan record, with a player of this map behind it (the engine's guard is the player row).
    let clan_player = world
        .players()
        .first()
        .map(|row| row.name.clone())
        .expect("the map has players");
    assert!(world.deactivate_clan(&clan_player).is_some());

    let mut writer = sf2_game::codec::Writer::new();
    world.write_state(&mut writer);
    let bytes = writer.finish();
    let fresh = load(&fixture);
    let mut reader = sf2_game::codec::Reader::new(&bytes);
    let back = fresh
        .read_state(&mut reader, &fixture.stack)
        .expect("the state reads back");
    assert_eq!(reader.remaining(), 0);
    assert_eq!(back.state_hash(), world.state_hash());

    assert_eq!(back.day_time(), DayTime::at_hour(20.0));
    assert_eq!(back.money().amount("pl_Human"), 450);
    assert_eq!(back.kills().count("pl_Human", 71), 2);
    let weather = back.weather().current().expect("the weather survived");
    assert_eq!(weather.file, "base/sound/00_atmoset_lake.xml");
    assert!(weather.keep);
    assert_eq!(
        back.clan_state(&clan_player)
            .map(sf2_game::ClanState::state),
        Some(sf2_game::ActivationState::Deactivated)
    );
    // A world read back answers the purse and the clock like the saved one.
    assert!(back.has_money("pl_Human", 450) && !back.has_money("pl_Human", 451));
    assert!(back.day_time().is_between(19.0, 21.0));
    let _: &World = &back;
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The scenario harness headless on a new Shadow Wars campaign (`p301`): the driver plays parsed
//! scripts frame by frame through its public face - waits in ticks, `keep`/`%`, `print`, a capture
//! the window answers, a failed `expect`, a `wait_until` that runs out, and a target that is not on
//! screen. Skips without `SPELLFORCE2_INSTALL`.
//!
//! No window: the driver is a [`sf_render::LiveApp`], so its `frame` can be called directly.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use openforce_sf2::scenario::{Driver, Outcome, Scenario};
use openforce_sf2::{BootOptions, GameOptions, Sf2Game};
use sf_render::{set_frame_tick_budget, LiveApp};

const VIEW: (u32, u32) = (1280, 720);

fn installed() -> bool {
    let found = std::env::var_os("SPELLFORCE2_INSTALL")
        .map(PathBuf::from)
        .is_some_and(|p| p.is_dir());
    if !found {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
    }
    found
}

/// A parsed scenario; a parse error fails the test with its line.
fn script(text: &str) -> Scenario {
    Scenario::parse("headless", text).expect("the test scenario parses")
}

/// Play at most `frames` frames, returning the outcome once the run ends.
fn play(driver: &mut Driver<'_>, frames: u32) -> Option<Outcome> {
    for _ in 0..frames {
        let _ = driver.frame(VIEW);
        if driver.outcome().is_some() {
            break;
        }
    }
    driver.outcome().cloned()
}

#[test]
fn the_driver_plays_a_script_headless_and_reports_what_happened() {
    if !installed() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("openforce-sf2-scenario-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    set_frame_tick_budget(1);
    let mut game = Sf2Game::new(
        &BootOptions {
            seed: 1,
            ..BootOptions::default()
        },
        GameOptions {
            save_dir: dir.join("saves"),
            scripted: true,
        },
    )
    .expect("p301 boots");

    // A script that runs to its end: waits count ticks, a kept value is compared with `%`.
    let passing = script(
        "set window 1280 720\n\
         set timeout 120\n\
         set campaign shadowwars\n\
         set seed 1\n\
         wait_until phase == InGame within 30s\n\
         expect map contains P301_Iron_Fields\n\
         expect world.figures >= 175\n\
         wait 20t\n\
         expect script.fired > 0\n\
         keep t tick\n\
         wait 5t\n\
         expect tick > %t\n\
         print camera.x\n\
         note the driver runs headless\n",
    );
    let mut driver = Driver::new(&mut game, passing, dir.join("pass"));
    let outcome = play(&mut driver, 400);
    assert_eq!(outcome, Some(Outcome::Pass), "{}", driver.verdict_line());
    assert_eq!(driver.exit_code(), 0);
    assert!(
        driver.verdict_line().contains(": PASS"),
        "{}",
        driver.verdict_line()
    );
    assert!(
        driver.verdict_line().contains("capture(s)"),
        "{}",
        driver.verdict_line()
    );
    assert!(driver.steps_done());
    assert!(driver.logged_steps() >= 10, "{}", driver.logged_steps());
    let log = driver.log_json();
    assert_eq!(log["result"], serde_json::json!("pass"));
    assert_eq!(log["clock"], serde_json::json!("fixed"));
    assert_eq!(log["ticks_per_frame"], serde_json::json!(1));
    assert!(log["steps"].as_array().is_some_and(|s| s.len() >= 10));
    assert!(log["printed"].get("camera.x").is_some());
    let notes = log["notes"].as_array().cloned().unwrap_or_default();
    assert!(
        notes
            .iter()
            .any(|n| n.as_str().is_some_and(|s| s.contains("boot: map"))),
        "{notes:?}"
    );
    drop(driver);

    // A failed `expect` ends the run with exit 1 and its line.
    let failing = script("set timeout 60\nexpect world.figures >= 1000000\n");
    let mut driver = Driver::new(&mut game, failing, dir.join("fail"));
    let outcome = play(&mut driver, 20);
    match &outcome {
        Some(Outcome::Fail { line, why }) => {
            assert_eq!(*line, 2, "{why}");
            assert!(why.contains("world.figures"), "{why}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(driver.exit_code(), 1);
    assert!(
        driver.verdict_line().contains("FAIL at line 2"),
        "{}",
        driver.verdict_line()
    );
    assert_eq!(driver.log_json()["failure"]["line"], serde_json::json!(2));
    drop(driver);

    // A `wait_until` that never holds times out with exit 2.
    let timing_out = script("set timeout 60\nwait_until tick > 100000000 within 1s\n");
    let mut driver = Driver::new(&mut game, timing_out, dir.join("timeout"));
    let outcome = play(&mut driver, 60);
    match &outcome {
        Some(Outcome::Timeout { line, .. }) => assert_eq!(*line, 2),
        other => panic!("{other:?}"),
    }
    assert_eq!(driver.exit_code(), 2);
    assert!(
        driver.verdict_line().contains("TIMEOUT at line 2"),
        "{}",
        driver.verdict_line()
    );
    drop(driver);

    // A target that is not on screen fails the step instead of clicking somewhere else.
    let missing = script("set timeout 60\nclick figure tag no_such_figure\n");
    let mut driver = Driver::new(&mut game, missing, dir.join("missing"));
    let outcome = play(&mut driver, 20);
    match &outcome {
        Some(Outcome::Fail { line, why }) => {
            assert_eq!(*line, 2);
            assert!(why.contains("not on screen"), "{why}");
        }
        other => panic!("{other:?}"),
    }
    drop(driver);

    // A capture blocks the script until the window answers it.
    let capturing = script("set timeout 60\ncapture probe\nwait 1t\n");
    let mut driver = Driver::new(&mut game, capturing, dir.join("capture"));
    let _ = driver.frame(VIEW);
    let path = driver.capture_request().expect("the capture is asked for");
    assert!(
        path.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("01_probe")),
        "{}",
        path.display()
    );
    assert!(driver.outcome().is_none(), "the script waits for it");
    assert!(
        driver.capture_request().is_none(),
        "a frame never asks twice"
    );
    driver.capture_done(&path, Ok((1280, 720)));
    assert_eq!(driver.captures().len(), 1);
    let outcome = play(&mut driver, 40);
    assert_eq!(outcome, Some(Outcome::Pass), "{}", driver.verdict_line());
    drop(driver);

    // A `set known_failure` reports its failure as XFAIL and passing as FIXED.
    let marked = script(
        "set timeout 60\nset known_failure the opening is not modelled yet\n\
         expect world.figures >= 1000000\n",
    );
    let mut driver = Driver::new(&mut game, marked, dir.join("marked"));
    let _ = play(&mut driver, 20);
    assert_eq!(
        driver.exit_code(),
        0,
        "a known failure does not fail the run"
    );
    assert!(
        driver.verdict_line().contains("KNOWN FAILURE"),
        "{}",
        driver.verdict_line()
    );
    drop(driver);
    let fixed = script("set timeout 60\nset known_failure stale\nexpect world.figures >= 1\n");
    let mut driver = Driver::new(&mut game, fixed, dir.join("fixed"));
    let _ = play(&mut driver, 10);
    assert!(
        driver.verdict_line().contains(": FIXED:"),
        "{}",
        driver.verdict_line()
    );
    drop(driver);

    set_frame_tick_budget(0);
    let _ = std::fs::remove_dir_all(&dir);
}

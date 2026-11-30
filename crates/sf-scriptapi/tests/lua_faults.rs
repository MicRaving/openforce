// SPDX-License-Identifier: GPL-3.0-or-later
//! A failed Lua call says where and why in the console (owner item, round 70).
//!
//! The engine's line names the NPC and a Lua status (`0x008D0750`, SCRIPT-01-04). The host adds
//! the script file and line, a few traceback frames, what was being run and the error text, and
//! counts identical repeats instead of printing them once per tick (`crate::faults`).
//!
//! Each test writes a temporary mod script under the lane's `target/` (mounted as the campaign
//! overlay, `tests/mod_events.rs`) and reads the console feed back. Skips when the install or the
//! corpus map is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::{Path, PathBuf};

use sf_game::figure::{figure_flags, Cell};
use sf_game::{Figure, GridPlanner, World};
use sf_scriptapi::ScriptApi;

/// A scratch overlay holding one mod script, under the lane's target directory.
fn write_mod_script(tag: &str, body: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let root = target.join("luaerr-r70").join("faults").join(tag);
    let script = root.join("script").join("mod_events.lua");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, body).unwrap();
    root
}

/// A host over `tag`'s mod script and the Greyfell world it pumps.
fn host(install: &Path, tag: &str, body: &str) -> Option<(ScriptApi, World)> {
    let overlay = write_mod_script(tag, body);
    let grid = common::greyfell_grid(install)?;
    let mut world = World::new(grid, common::job_table(install));
    let mut api = ScriptApi::new_overlaid(install, Some(&overlay), 63).ok()?;
    api.set_event_scripts(vec!["script/mod_events.lua".to_string()]);
    api.load_with(&[], &[]);
    api.pump(&mut world);
    Some((api, world))
}

fn unit(cell: Cell) -> Figure {
    Figure {
        cell,
        destination: cell,
        owner: 2,
        unit_id: 100,
        race: 1,
        level: 1,
        ..Figure::default()
    }
}

/// Put a figure in the world that is already dead, so the next pump raises `figure.death`.
fn kill(api: &mut ScriptApi, world: &mut World, slot: u16) {
    let cell = Cell { x: 40, y: 40 };
    let mut dead = unit(cell);
    dead.stats.life.base = 100;
    dead.stats.life.used = 100;
    dead.flags |= figure_flags::DEAD;
    world.insert(slot, dead);
    world.step(&mut GridPlanner);
    api.pump(world);
}

/// The handler raises on the line that indexes nil: the console message must name the file, that
/// line, the function and the frames it escaped through.
const RAISING_HANDLER: &str = r#"
seen = 0
function OnDeath(e)
  seen = seen + 1
  local t = nil
  return t.field
end
Events.On("figure.death", function(e) OnDeath(e) end)
"#;

#[test]
fn a_failing_callback_is_one_message_with_file_line_function_and_traceback() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = host(&install, "raising", RAISING_HANDLER) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // Nothing failed yet, so the console feed is quiet.
    assert!(api.take_faults().is_empty());
    kill(&mut api, &mut world, 900);
    let feed = api.take_faults();
    assert_eq!(feed.len(), 1, "one message for one failure: {feed:?}");
    let message = &feed[0].text;
    assert!(
        message.contains("script/mod_events.lua:6"),
        "the script file and the failing line: {message}"
    );
    assert!(
        message.contains("attempt to index"),
        "the error text: {message}"
    );
    assert!(
        message.contains("OnDeath"),
        "the function that was running: {message}"
    );
    assert!(
        message.contains("Events figure.death"),
        "the event that was being dispatched: {message}"
    );
    assert!(
        message.contains("traceback:") && message.contains("<- "),
        "the frames it escaped through: {message}"
    );
    // The same message is in the host's log, which is what the app and the inventory read.
    assert!(
        api.log()
            .iter()
            .any(|l| l.contains("script/mod_events.lua:6")),
        "the log carries the failure: {:?}",
        api.log()
    );
}

#[test]
fn the_same_failure_is_counted_not_printed_again() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = host(&install, "repeats", RAISING_HANDLER) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    kill(&mut api, &mut world, 901);
    assert_eq!(api.take_faults().len(), 1, "the first failure is shown");
    // The handler is switched off after three errors (EVENTS-01 4.5), so the second and third
    // deaths fail at the same place: the second is summarised with a count, not repeated.
    kill(&mut api, &mut world, 902);
    let feed = api.take_faults();
    assert_eq!(feed.len(), 1, "a summary, not a second message: {feed:?}");
    assert!(
        feed[0].repeat && feed[0].text.contains("more times") && feed[0].text.contains("2 in all"),
        "the repeat is counted: {}",
        feed[0].text
    );
    kill(&mut api, &mut world, 903);
    // The third failure is one tick later: inside the summary window, so it is counted only.
    assert!(
        api.take_faults().is_empty(),
        "a repeat inside the window prints nothing"
    );
    assert_eq!(
        api.faults_at("script/mod_events.lua", 6),
        3,
        "three failures at that line"
    );
    // Once the window has passed the count is written: one line, the whole tally. The window is
    // the report's own constant, not a number copied into the test.
    let ticks = sf_scriptapi::faults::REPEAT_WINDOW_TICKS + 10;
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let feed = api.take_faults();
    assert_eq!(feed.len(), 1, "one summary for the window: {feed:?}");
    assert!(
        feed[0].repeat && feed[0].text.contains("3 in all"),
        "the count keeps rising: {}",
        feed[0].text
    );
}

/// A host call given a bad argument names the host function: `CreateTransition` is handed nil
/// where its target state belongs.
#[test]
fn a_bad_host_call_argument_names_the_host_function() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, _world)) = host(&install, "bad-arg", "seen = 0\n") else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let e = api
        .eval(
            "local m = GdsMain:CreateStateMachine(\"probe2\", 1, 7)\n\
             local s = m:CreateState(\"a\")\n\
             local t = s:CreateTransition(\"bad\", nil)",
        )
        .expect_err("the call was expected to raise");
    assert!(
        e.contains("target is not a state"),
        "the reference's words for the bad argument: {e}"
    );
    let faults = api.take_faults();
    assert_eq!(faults.len(), 1, "one message: {faults:?}");
    let message = &faults[0].text;
    assert!(
        message.contains("CreateTransition"),
        "the host function names itself: {message}"
    );
    assert!(message.contains("eval:3"), "the call's own line: {message}");
}

// SPDX-License-Identifier: GPL-3.0-or-later

//! The known load-flaky tests and scenarios, and the one retry each gets (`speedplan30` §2 B,
//! owner decision 2026-12-06).
//!
//! A test or scenario that fails only because the machine was busy cost a whole CI run: round 29
//! spent three (122.7 + 77.9 + 69.1 min) because `sf-net nat::a_mapping_…` and
//! `sf-assets packed_layout` are load-flaky, and three of the last three batches had at least one
//! such failure (`target/speedplan30/REPORT.md` §1.6, §2 B). The list below is the quarantine: a
//! **named** entry with its reason and the date the flake was recorded, so a real regression
//! cannot hide behind "flaky" without someone writing it down.
//!
//! - `cargo xtask ci`: a failed test binary whose **every** failed test is on this list is re-run
//!   once with those tests filtered (`--exact`). Green on the retry passes the step and prints a
//!   `[quarantine]` summary block; red still fails the step, as does any test that is not listed.
//! - `cargo xtask scenarios` (the suite, not `--only`): a listed scenario that failed is played
//!   once more, and the retry's run folder is the one the golden comparison sees.
//! - `cargo xtask quarantine`: runs every listed test once on its own and prints the result. It
//!   never gates: a red line here is the evidence the entry is still needed, a green one the
//!   evidence it can leave the list after a batch without it.
//!
//! An entry is removed by deleting it here once it has stayed green for a batch; never by
//! weakening the test (`AGENTS.md`, "Don't weaken a passing test").

use std::path::Path;
use std::time::Instant;

/// A scenario that fails only under load (or cannot find its fixture outside the main checkout).
pub struct ScenarioEntry {
    /// The `.scn` stem under `apps/openforce/scenarios`.
    pub name: &'static str,
    /// Why it fails when the machine is busy, and the measurement that says so.
    pub reason: &'static str,
    /// The date the flake was recorded (the lane log entry that named it).
    pub since: &'static str,
}

/// A test that fails only under load.
pub struct TestEntry {
    /// The `cargo test` arguments that select the binary, before `--` (as cargo prints them in
    /// `error: test failed, to rerun pass \`…\``).
    pub select: &'static [&'static str],
    /// The test's full libtest name (`<module>::<function>`).
    pub test: &'static str,
    pub reason: &'static str,
    pub since: &'static str,
}

/// The scenario quarantine. Every entry is retried once in the suite.
pub static SCENARIOS: &[ScenarioEntry] = &[
    ScenarioEntry {
        name: "addon_extro3",
        reason:
            "load: the cold intro3 AV1 conversion (~47 s under four suite slots) pushes PreGame \
                 past the scenario's 10 s budget; passes alone and warm (fix29c)",
        since: "2026-12-04",
    },
    ScenarioEntry {
        name: "net25_place",
        reason: "load: the two-window UDP lobby join times out while the suite holds the machine; \
                 passes alone (suite2)",
        since: "2026-12-04",
    },
    ScenarioEntry {
        name: "net25_drop",
        reason: "load: the joiner's drop is not seen within the wait under load; passes alone \
                 (golden28 run 1)",
        since: "2026-12-04",
    },
    ScenarioEntry {
        name: "net26_build",
        reason: "load: the build order over two windows arrives late under load; passes alone \
                 (the sf2 gate's suite)",
        since: "2026-12-04",
    },
    ScenarioEntry {
        name: "mp_lobby",
        reason: "load: the two-window lobby handshake times out under load; passes alone \
                 (golden28 run 2)",
        since: "2026-12-05",
    },
    ScenarioEntry {
        name: "menu_click_latency",
        reason: "load: the 100 ms menu-frame budget is exceeded when other suite windows draw on \
                 the machine; passes alone twice (suite2)",
        since: "2026-12-04",
    },
    ScenarioEntry {
        name: "overhaul_modtexture",
        reason: "environment: its mod fixture (`target/overhaul19/texroot`) is built only in the \
                 main checkout; a lane never has it (golden28)",
        since: "2026-12-04",
    },
];

/// The test quarantine. Every entry is retried once by `ci` and run by `xtask quarantine`.
pub static TESTS: &[TestEntry] = &[
    TestEntry {
        select: &["-p", "sf-net", "--test", "all"],
        test: "nat::a_mapping_the_router_confirms_is_the_one_kept",
        reason: "load: the NAT probe's router answers time out on a busy machine; 5/5 alone and \
                 passed the run before (batch29 ci3)",
        since: "2026-12-04",
    },
    TestEntry {
        select: &["-p", "sf-testkit", "--lib"],
        test: "slots::tests::a_waiter_for_two_slots_goes_before_a_later_one_slot_taker",
        reason: "load: the waiter races the other lanes' live slot locks; 3/3 alone (the sf2 \
                 gate's suite)",
        since: "2026-12-04",
    },
];

/// The function's own name: the last `::` segment of a libtest name.
fn leaf(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

/// The quarantine entry for a failed test name. Matched on the name itself and, because a moved
/// module keeps its entry, on the function's own name (which the lane log records and which is
/// distinctive; a same-named test in another module would be retried once and then fail as today).
pub fn test_is_quarantined(name: &str) -> Option<&'static TestEntry> {
    TESTS
        .iter()
        .find(|e| e.test == name || leaf(e.test) == leaf(name))
}

/// The quarantine entry for a scenario name.
pub fn scenario_is_quarantined(name: &str) -> Option<&'static ScenarioEntry> {
    SCENARIOS.iter().find(|e| e.name == name)
}

/// `cargo xtask quarantine`: run every listed test once, report, never gate.
pub fn run(root: &Path) -> i32 {
    println!(
        "[quarantine] {} test(s) and {} scenario(s) are known load-flaky (xtask/src/quarantine.rs)",
        TESTS.len(),
        SCENARIOS.len()
    );
    println!("[quarantine] the suite retries a listed scenario once; `--only` never does");
    for entry in SCENARIOS {
        println!(
            "[quarantine] scenario {:<20} {} (since {})",
            entry.name, entry.reason, entry.since
        );
    }
    let mut red = 0;
    for entry in TESTS {
        let mut args: Vec<&str> = vec!["test"];
        args.extend(entry.select.iter().copied());
        args.extend(["--", "--exact", entry.test]);
        println!("[quarantine] running `cargo {}`", args.join(" "));
        let started = Instant::now();
        let ok = std::process::Command::new("cargo")
            .args(&args)
            .current_dir(root)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        let seconds = started.elapsed().as_secs_f64();
        if ok {
            println!(
                "[quarantine] PASS {} {:.1} s - {} (since {})",
                entry.select.join(" "),
                seconds,
                entry.reason,
                entry.since
            );
        } else {
            red += 1;
            println!(
                "[quarantine] FAIL {} {:.1} s - {} (since {})",
                entry.select.join(" "),
                seconds,
                entry.reason,
                entry.since
            );
        }
    }
    println!(
        "[quarantine] {} of {} test(s) red; this step never gates - `ci` is the gate",
        red,
        TESTS.len()
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every listed name is one a suite could really report, and every list entry is a scenario
    /// file or a test the repository holds: a typo would silently never match and the entry would
    /// protect nothing.
    #[test]
    fn every_entry_names_something_that_exists() {
        let root = crate::rust_root();
        let scenarios = root.join("apps").join("openforce").join("scenarios");
        for entry in SCENARIOS {
            assert!(
                scenarios.join(format!("{}.scn", entry.name)).is_file(),
                "no scenario file for the quarantine entry `{}`",
                entry.name
            );
            assert!(!entry.reason.is_empty(), "`{}` has no reason", entry.name);
            assert!(!entry.since.is_empty(), "`{}` has no date", entry.name);
        }
        for entry in TESTS {
            assert!(
                entry.select.first() == Some(&"-p"),
                "`{}` does not start with a package selection",
                entry.test
            );
            assert!(!entry.reason.is_empty(), "`{}` has no reason", entry.test);
            assert!(!entry.since.is_empty(), "`{}` has no date", entry.test);
        }
    }

    /// The match `ci` uses on a name cargo printed: exact, and the tail after a module move.
    #[test]
    fn a_failed_name_matches_its_entry_by_tail() {
        let entry = test_is_quarantined("nat::a_mapping_the_router_confirms_is_the_one_kept");
        assert!(entry.is_some(), "the exact name matches");
        let entry =
            test_is_quarantined("nat::moved::a_mapping_the_router_confirms_is_the_one_kept");
        assert!(entry.is_some(), "a moved module keeps the entry");
        assert!(
            test_is_quarantined("nat::a_different_router_test").is_none(),
            "nothing else matches"
        );
        assert!(scenario_is_quarantined("mp_lobby").is_some());
        assert!(scenario_is_quarantined("mp_lobby_join").is_none());
    }

    /// The two lists never carry the same name twice.
    #[test]
    fn no_entry_is_listed_twice() {
        for (i, a) in SCENARIOS.iter().enumerate() {
            assert!(
                SCENARIOS.iter().skip(i + 1).all(|b| b.name != a.name),
                "`{}` is listed twice",
                a.name
            );
        }
        for (i, a) in TESTS.iter().enumerate() {
            assert!(
                TESTS.iter().skip(i + 1).all(|b| b.test != a.test),
                "`{}` is listed twice",
                a.test
            );
        }
    }
}

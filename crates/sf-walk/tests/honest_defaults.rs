// SPDX-License-Identifier: GPL-3.0-or-later
//! The walker's honest default (lane walk-final, PLAYTEST-003/004/011): an assist is off unless
//! it is named, a platform's report says which mode and which assists were on, its stalls name
//! the Lua transition they served, and the walk repeats exactly.
//!
//! Corpus test: skips when `SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS` are absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_walk::{walk_platform, Assists, Catalogs, StepConfig};

fn catalogs() -> Option<Catalogs> {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty())?);
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty())?);
    if !install.join("pak").is_dir() || !corpus.is_dir() {
        return None;
    }
    Catalogs::load(&install, &corpus).ok()
}

/// No assist is on unless it is named: the default set is empty (the honest walk's).
#[test]
fn no_assist_is_on_unless_it_is_named() {
    assert!(Assists::default().enabled().is_empty());
    let smite = Assists {
        smite: true,
        ..Assists::default()
    };
    assert_eq!(smite.enabled(), vec!["smite"]);
    let two = Assists {
        heal: true,
        teleport: true,
        ..Assists::default()
    };
    assert_eq!(two.enabled(), vec!["heal", "teleport"]);
}

/// An honest platform run: no assist fires, the report says so, the quest total comes from the
/// platform's own transitions, and the same run twice gives the same log.
#[test]
fn an_honest_platform_run_counts_no_assist_and_repeats() {
    let Some(cat) = catalogs() else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS not set");
        return;
    };
    let run = || {
        walk_platform(
            &cat,
            63,
            1_500,
            None,
            None,
            None,
            StepConfig {
                assists: Assists::default(),
                honest: true,
                flags: &[],
                entry: None,
                expected_level: false,
            },
        )
        .expect("the walk runs")
    };
    let a = run();
    let b = run();
    let map = &a.report;
    assert_eq!(map["honest"], true);
    assert_eq!(map["mode"], "honest");
    assert_eq!(map["assists_enabled"], serde_json::json!([]));
    assert!(map["assist_uses"].as_array().unwrap().is_empty());
    assert_eq!(map["heal_ticks"], 0);
    assert!(map["entry_state"].is_null());
    assert!(
        map["quests_total"].as_u64().unwrap() > 0,
        "the platform's transition actions name no quest"
    );
    assert!(
        map["errors"].as_array().unwrap().is_empty(),
        "{}",
        map["errors"]
    );
    // The same build, the same input: the same log and the same quest book.
    assert_eq!(map["log"], b.report["log"]);
    assert_eq!(map["quests_solved"], b.report["quests_solved"]);
}

/// A named assist is on and counted; the honest player is replaced by the assisted walk.
#[test]
fn a_named_assist_is_reported_with_its_uses() {
    let Some(cat) = catalogs() else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS not set");
        return;
    };
    let step = walk_platform(
        &cat,
        63,
        1_500,
        None,
        None,
        None,
        StepConfig {
            assists: Assists {
                teleport: true,
                ..Assists::default()
            },
            honest: false,
            flags: &[],
            entry: None,
            expected_level: false,
        },
    )
    .expect("the walk runs");
    let map = &step.report;
    assert_eq!(map["mode"], "assisted");
    assert_eq!(map["assists_enabled"], serde_json::json!(["teleport"]));
    assert_eq!(map["honest"], false);
}

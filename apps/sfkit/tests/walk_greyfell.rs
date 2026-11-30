// SPDX-License-Identifier: GPL-3.0-or-later
//! The headless campaign walker on Greyfell's opening (lane walk-r37, `docs/spec/CAMPAIGN-WALK.md`):
//! from a new game, the walker plays the opening quests by the script state alone - the cutscene,
//! the talks the machines wait on, the walks and the fights - and the quest book advances as the
//! shipped scripts say. The walk is deterministic: the same run twice gives the same log.
//!
//! Corpus test: skips when `SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS` are absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sfkit::walk::{walk, walk_with, Assists, Catalogs};

fn catalogs() -> Option<Catalogs> {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty())?);
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty())?);
    if !install.join("pak").is_dir() || !corpus.is_dir() {
        return None;
    }
    Catalogs::load(&install, &corpus).ok()
}

const ASSISTS: Assists = Assists {
    heal: true,
    teleport: true,
    smite: true,
    object_talk: true,
};

fn solved(report: &serde_json::Value) -> Vec<u64> {
    report["maps"][0]["quests_solved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect()
}

#[test]
fn the_walker_plays_greyfells_opening_quests() {
    let Some(cat) = catalogs() else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS not set");
        return;
    };
    // 14,000 ticks: the walk's pace depends on the random stream (fights, the AI's rolls). With
    // the stage-9 draw (CORE-01-07, sim2-r39) the 11,000 the test had reached 425..427 but ended
    // walking to the second talk (npc 2578, goal at tick 9980); without it 425 was unsolved at
    // 11,000. At 14,000 the chain is through: 12 quests solved, 4 dialogs.
    // 16,000 (round 4, spellrace-final): the walker now follows the main-quest mark the scripts
    // set (`SetDialogType{MainQuest}`, SCRIPT-01-70) like a quest step, so the second talk (npc
    // 2578, across the map) is walked instead of dropped, which costs about 1,800 ticks; the
    // avatar stands as the engine's does (auto-attack 0) in the walker's world. The assertions
    // below are unchanged.
    let report = walk(&cat, 63, 16_000, 1, ASSISTS).expect("the walk runs");
    let map = &report["maps"][0];
    println!(
        "solved {:?}, begun {}, dialogs {}, stalls {}",
        solved(&report),
        map["quests_begun"],
        map["dialogs"],
        map["stalls"]
    );
    assert!(
        map["errors"].as_array().unwrap().is_empty(),
        "{}",
        map["errors"]
    );
    // p63: the opening's chain - 437 at the start, then 438 and 439 by talks and walks, and the
    // first camp's steps (425..427) by the fights (the quest book order of the shipped scripts).
    assert!(solved(&report).len() >= 6, "{}", map["log"]);
    for quest in [425, 437, 438, 439] {
        assert!(
            solved(&report).contains(&quest),
            "quest {quest} not solved: {}",
            map["log"]
        );
    }
    assert!(map["dialogs"].as_u64().unwrap() >= 2, "{}", map["log"]);
}

/// The honest walk (H15): every assist off, the avatar played through the player's real commands
/// plus an `sf-ai` seat for the RTS side. It must reach the opening's quests with no assist use
/// and no heal, and its log must repeat (deterministic). This is the acceptance the lane's
/// non-cheating mode is judged by; a corpus test that skips without the install.
#[test]
fn the_honest_walk_plays_without_a_single_assist() {
    let Some(cat) = catalogs() else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS not set");
        return;
    };
    let report = sfkit::walk::walk_honest(&cat, 63, 20_000, 1, &[]).expect("the walk runs");
    let map = &report["maps"][0];
    assert_eq!(map["honest"], true);
    assert!(
        map["errors"].as_array().unwrap().is_empty(),
        "{}",
        map["errors"]
    );
    // No assist ever fires: the honest player has none (CAMPAIGN-WALK-02).
    assert!(
        map["assist_uses"].as_array().unwrap().is_empty(),
        "an assist fired: {}",
        map["assist_uses"]
    );
    assert_eq!(map["heal_ticks"], 0);
    assert!(map["first_assist"].is_null());
    // The RTS seat is running (the player's own economy: workers, gatherers).
    assert!(
        map["player"]["seat"]["commands"].as_u64().unwrap() > 0,
        "the seat sent nothing: {}",
        map["player"]
    );
    // The opening's chain still advances without help (the assisted walk solves 12 by 14 000).
    assert!(
        solved(&report).len() >= 4,
        "solved only {:?}: {}",
        solved(&report),
        map["log"]
    );
}

#[test]
fn the_walk_is_deterministic() {
    let Some(cat) = catalogs() else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS not set");
        return;
    };
    let a = walk(&cat, 63, 3_000, 1, ASSISTS).expect("the walk runs");
    let b = walk(&cat, 63, 3_000, 1, ASSISTS).expect("the walk runs");
    assert_eq!(a["maps"][0]["log"], b["maps"][0]["log"]);
    assert_eq!(a["maps"][0]["avatar"], b["maps"][0]["avatar"]);
}

/// The three campaigns' start maps put the avatar on a standing cell (SCRIPT-01-14 + the
/// placement search): Greyfell keeps T-001's (69,265); Mirraw Thur's monument front and
/// Blackwater Coast's bindstone cell are not standing cells and move to the nearest one.
#[test]
fn every_campaign_start_is_a_standing_cell() {
    let Some(cat) = catalogs() else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS not set");
        return;
    };
    for platform in [63u32, 101, 201] {
        let map = cat.map_of(platform).expect("the start map");
        let (world, doc) = cat.build_world(&map).expect("the map builds");
        let raw = sf_game::campaign_start_cell(&doc, world.grid.size()).unwrap();
        let at = world.campaign_start_place(&doc).expect("a start place");
        assert!(world.grid.passable(at), "P{platform}: {at:?}");
        assert_ne!(
            world.grid.sector(at),
            0,
            "P{platform}: {at:?} has no walk sector"
        );
        if platform == 63 {
            assert_eq!(at, sf_game::Cell::new(69, 265));
        }
        println!(
            "P{platform}: start cell {raw:?} -> place {at:?} (sector {} -> {})",
            world.grid.sector(raw),
            world.grid.sector(at)
        );
    }
}

/// The Bone Temple's finale (CAMPAIGN-WALK stall 3): the intro cutscene sets
/// `UmspawnIntroBone` and stamps `t_P213_HokanNachHause`, n11183's despawn sets
/// `g_P213_BelialErscheint`, and the extro `ExtroBone` (n32592) ends the game once it is set,
/// Belial (n11190) is dead or below 19 % and `g_nP201_PhoenixSteinSpieler` holds. That flag is
/// set only on platforms 201 and 202 (GdsBase.lua's one-time event on the Phoenix Stone, item
/// 2814) and carried as a global; a walk started on the Bone Temple stands in for it.
#[test]
fn the_bone_temple_extro_ends_the_game_on_the_phoenix_side() {
    let Some(cat) = catalogs() else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS not set");
        return;
    };
    let phoenix = ["g_nP201_PhoenixSteinSpieler".to_string()];
    let report = walk_with(&cat, 213, 3_000, 1, ASSISTS, &phoenix).expect("the walk runs");
    let map = &report["maps"][0];
    assert_eq!(map["end"].as_str().unwrap(), "EndGame", "{}", map["end"]);
    assert_eq!(map["outputs"]["EndGame"], 1);
    // Without the flag the extro waits: no end in the same ticks.
    let report = walk(&cat, 213, 3_000, 1, ASSISTS).expect("the walk runs");
    assert_ne!(report["maps"][0]["end"].as_str().unwrap(), "EndGame");
}

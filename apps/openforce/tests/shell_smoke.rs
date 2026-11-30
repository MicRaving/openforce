// SPDX-License-Identifier: GPL-3.0-or-later
//! The game shell's headless pass, end to end through the real binary: Boot -> MainMenu
//! -> (a click on Campaign) -> Loading -> N in-game ticks, with the scripts pumped and the music
//! director running offline.
//!
//! Needs `SPELLFORCE_INSTALL` (the install) and `SPELLFORCE_CORPUS` (the unpacked tree); skips
//! when either is absent, because game data is never committed.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::process::Command;

fn dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The binary under test, run from a uniquely named copy. Other lanes and scripts on a shared
/// machine clean up with `Stop-Process -Name openforce` / `taskkill /IM openforce.exe`; a kill
/// by image name ends a run with exit code -1 and no panic text (it showed up as a run whose
/// stderr stops at "state -> Loading"). A copy named per process and call is out of its reach.
fn bin_copy() -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let src = std::path::Path::new(env!("CARGO_BIN_EXE_openforce"));
    let name = format!(
        "of-smoke-{}-{}.exe",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    );
    let dst = src.with_file_name(name);
    std::fs::copy(src, &dst)
        .map(|_| dst)
        .unwrap_or_else(|_| src.to_path_buf())
}

/// One game process at a time: each run creates a GPU device, and six at once (the test
/// harness's default parallelism) ran out of GPU memory on the lead's machine while other windows
/// were open (round 59; 6/6 passed serially). A poisoned lock only means another test failed.
static ONE_RUN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn smoke(install: &PathBuf, corpus: &PathBuf, extra: &[&str]) -> serde_json::Value {
    let _one = ONE_RUN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let bin = bin_copy();
    // The run takes one of the machine's GPU slots (the scenario harness's, `sf_testkit::slots`),
    // so lanes, the lead and this test never exceed the card together. A run the GPU's memory
    // ended (exit 87, `environment: GPU out of memory`) is not a failure of the code under test:
    // the slot goes back, and the run is made once more after a new one is taken.
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let home = sf_testkit::slots::slot_home(manifest.ancestors().nth(2).unwrap_or(manifest));
    let run = |slot: Vec<sf_testkit::slots::SlotGuard>| {
        let out = Command::new(&bin)
            .args(["run", "--smoke", "--steps", "30"])
            .args(extra)
            .env("SPELLFORCE_INSTALL", install)
            .env("SPELLFORCE_CORPUS", corpus)
            .output()
            .unwrap();
        drop(slot);
        out
    };
    let mut out = run(sf_testkit::slots::take(&home, 1, false));
    if let Some(why) = sf_testkit::slots::gpu_environment_failure(
        out.status.code(),
        &String::from_utf8_lossy(&out.stderr),
    ) {
        eprintln!("shell_smoke: {why}; retrying once after re-acquiring a slot");
        std::thread::sleep(std::time::Duration::from_secs(20));
        out = run(sf_testkit::slots::take(&home, 1, false));
    }
    if bin
        .file_name()
        .is_some_and(|n| n != "openforce.exe" && n != "openforce")
    {
        let _ = std::fs::remove_file(&bin);
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "smoke failed ({:?}):\n{stderr}",
        out.status
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(stdout.lines().last().unwrap()).unwrap()
}

#[test]
fn the_shell_walks_boot_to_greyfell_and_the_sim_does_not_depend_on_sound_or_art() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    // With the offline music director and the terrain art.
    let full = smoke(&install, &corpus, &[]);
    assert_eq!(
        full["transitions"],
        // The campaign click opens the pre-game screen (round 41) before the creation screen.
        serde_json::json!([
            "Boot",
            "MainMenu",
            "PreGame",
            "CharCreate",
            "Loading",
            "InGame"
        ])
    );
    // The default hero of the creation screen is the T-001 hero (FIG-STAT-T3): Life 25, Mana 40,
    // Stamina 25, armor 12 from the starter kit's robe (items 684 and 578), speed 100.
    assert_eq!(
        full["hero"],
        serde_json::json!({
            "level": 1, "life": 25, "mana": 40, "stamina": 25, "armor": 12, "walk": 100,
            "equipment": [0, 684, 578, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        })
    );
    assert_eq!(full["ticks_run"], 30);
    assert_eq!(full["game_ticks_run"], 30);
    assert_eq!(full["world_tick"], 30);
    assert!(
        full["script_effects"].as_u64().unwrap() > 0,
        "Greyfell's scripts ran: {full}"
    );
    assert!(
        full["music_track"].is_u64(),
        "the menu music was chosen: {full}"
    );

    // Without sound and art: the same world, tick for tick.
    let bare = smoke(&install, &corpus, &["--no-audio", "--no-art"]);
    assert_eq!(full["sim_hash"], bare["sim_hash"]);
    assert_ne!(full["sim_hash"], "0000000000000000");
}

/// The turns of the Captain's first dialog in trace T-001 (DIALOG-01-06): ticks per turn.
const T001_TURNS: [(&str, &str, i64); 7] = [
    ("npc", "captain001", 35),
    ("hero", "captain001PC", 24),
    ("npc", "captain002", 64),
    ("hero", "captain003PC", 20),
    ("npc", "captain004", 26),
    ("npc", "captain005", 45),
    ("npc", "captain006", 46),
];

fn talk(install: &PathBuf, corpus: &PathBuf, extra: &[&str]) -> serde_json::Value {
    let report = smoke(
        install,
        corpus,
        &[&["--talk", "--run-dir", ".openforce-runs/test-talk"], extra].concat(),
    );
    report["dialog"].clone()
}

#[test]
fn the_smoke_walks_the_hero_to_the_captain_and_runs_the_dialog() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    for extra in [&[][..], &["--no-audio"][..]] {
        let dialog = talk(&install, &corpus, extra);
        // The hero walked from the T-001 start and stopped within talking range of the Captain.
        assert_eq!(dialog["hero_start"], serde_json::json!([62, 173]));
        assert_eq!(dialog["npc_cell"], serde_json::json!([68, 151]));
        let at_open = dialog["hero_cell_at_open"].as_array().unwrap();
        let (hx, hy) = (at_open[0].as_i64().unwrap(), at_open[1].as_i64().unwrap());
        assert!((hx - 68).abs().max((hy - 151).abs()) <= 3, "{dialog}");
        assert!(
            dialog["opened_tick"].is_u64() && dialog["closed_tick"].is_u64(),
            "{dialog}"
        );

        // The lines shown are the Captain's seven turns, with the game's English text.
        let lines = dialog["lines"].as_array().unwrap();
        let shown: Vec<(&str, &str)> = lines
            .iter()
            .map(|l| (l["speaker"].as_str().unwrap(), l["tag"].as_str().unwrap()))
            .collect();
        let expected: Vec<(&str, &str)> = T001_TURNS.iter().map(|t| (t.0, t.1)).collect();
        assert_eq!(shown, expected, "{dialog}");
        assert!(lines[0]["text"]
            .as_str()
            .unwrap()
            .contains("northern realms"));
        assert!(lines[2]["text"].as_str().unwrap().contains("Shadow Pass"));
        assert_eq!(
            lines[3]["text"].as_str().unwrap(),
            "How do I get to Greyfell?",
            "the chosen answer is spoken by the hero"
        );
        assert_eq!(dialog["hero_was_talking"], true);

        if extra.is_empty() {
            // With the speech clips the turns are as long as in the trace (clip plus tail),
            // within two ticks.
            for (line, turn) in lines.iter().zip(T001_TURNS) {
                let ticks = line["ticks"].as_i64().unwrap();
                assert!(
                    (ticks - turn.2).abs() <= 2,
                    "{} lasted {ticks} ticks, the trace has {}",
                    turn.1,
                    turn.2
                );
            }
            // The captures were written.
            for shot in dialog["screenshots"].as_array().unwrap() {
                assert!(
                    std::path::Path::new(shot.as_str().unwrap()).is_file(),
                    "{shot}"
                );
            }
            assert_eq!(dialog["screenshots"].as_array().unwrap().len(), 3);
        }

        // The flags end as DIALOG-01-06 says: HAS_DIALOG removed by the script (answer 7), the
        // talking and active-dialog flags cleared when the dialog returned to idle; the important
        // flag stays.
        let end = u64::from_str_radix(
            dialog["npc_flags_end"]
                .as_str()
                .unwrap()
                .trim_start_matches("0x"),
            16,
        )
        .unwrap();
        assert_eq!(
            end & 0x0040_0400,
            0,
            "IS_TALKING and HAS_DIALOG are off: {dialog}"
        );
        assert_eq!(end & 0x0008_0000, 0, "CUR_ACTIVE_DIALOG is off: {dialog}");
        assert_eq!(
            end & 0x0080_0000,
            0x0080_0000,
            "IS_IMPORTANT_DIALOG stays: {dialog}"
        );
    }
}

#[test]
fn the_smoke_kills_a_looting_monster_loots_it_and_reports_the_items_and_coins() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    let run = |dir: &str| {
        smoke(
            &install,
            &corpus,
            &["--loot", "--no-audio", "--run-dir", dir, "--steps", "5"],
        )
    };
    let a = run("target/loot-smoke-a");
    let loot = &a["loot"];
    eprintln!("{}", serde_json::to_string_pretty(loot).unwrap());
    assert!(loot["killed_tick"].is_u64(), "the monster died: {loot}");
    assert!(
        loot["loot_flag_tick"].is_u64(),
        "the corpse holds loot: {loot}"
    );
    assert_eq!(loot["click"], "ordered", "the click was allowed: {loot}");
    assert!(loot["taken_tick"].is_u64(), "the loot was taken: {loot}");
    assert!(
        !loot["backpack"].as_array().unwrap().is_empty(),
        "the backpack holds the drop: {loot}"
    );
    // Deterministic: a second run reports the same.
    let b = run("target/loot-smoke-b");
    assert_eq!(a["loot"]["backpack"], b["loot"]["backpack"]);
    assert_eq!(a["loot"]["purse"], b["loot"]["purse"]);
    assert_eq!(a["loot"]["events"], b["loot"]["events"]);
}

#[test]
fn the_smoke_casts_the_heros_first_spell_from_the_bar_at_a_monster() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    let run = |dir: &str| {
        smoke(
            &install,
            &corpus,
            &["--cast", "--no-audio", "--run-dir", dir, "--steps", "5"],
        )
    };
    let a = run("target/cast-smoke-a");
    let cast = &a["cast"];
    eprintln!("{}", serde_json::to_string_pretty(cast).unwrap());
    // The default hero is a black mage: its kit memorises Pain (item 1578 -> spell 14).
    assert_eq!(cast["bar"], serde_json::json!([14]), "{cast}");
    assert_eq!(cast["orders"][0]["result"], "ordered", "{cast}");
    let events = cast["events"].as_array().unwrap();
    assert!(
        events.iter().any(|e| e["mana_paid"] == 15),
        "Pain costs 15 mana: {cast}"
    );
    let mana = cast["hero_mana"].as_array().unwrap();
    assert!(
        mana[1].as_i64() < mana[0].as_i64(),
        "mana was spent: {cast}"
    );
    let life = cast["target_life"].as_array().unwrap();
    assert!(
        life[1].as_i64() < life[0].as_i64(),
        "the target was hurt: {cast}"
    );
    // Deterministic: a second run reports the same.
    let b = run("target/cast-smoke-b");
    assert_eq!(a["cast"], b["cast"]);
}

#[test]
fn the_smoke_runs_greyfell_until_a_quest_changes_and_reports_the_book() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    let report = smoke(
        &install,
        &corpus,
        &[
            "--quests",
            "--no-audio",
            "--run-dir",
            "target/quest-smoke-test",
            "--steps",
            "5",
        ],
    );
    let quests = &report["quests"];
    eprintln!("{}", serde_json::to_string_pretty(quests).unwrap());
    assert!(
        quests["first_change_tick"].is_u64(),
        "the scripts moved a quest: {quests}"
    );
    // The new-game scripts begin the main quest 424 "To Greyfell" (QUEST-01-6); the book lists it
    // as an active main quest with its first step.
    let book = quests["book"].as_array().unwrap();
    let main = book.iter().find(|q| q["quest"] == 424).unwrap();
    assert_eq!(main["state"], 3);
    assert_eq!(main["main"], true);
    assert_eq!(main["parent"], 0);
    assert!(
        !main["title"].as_str().unwrap().is_empty(),
        "the title comes from the install's texts"
    );
    // Each change was seen once, and the page was captured.
    let changes = quests["changes"].as_array().unwrap();
    assert!(changes.iter().any(|c| c["quest"] == 424 && c["to"] == 3));
    let shots = quests["screenshots"].as_array().unwrap();
    assert!(shots.len() >= 2, "notice and quest page captured: {quests}");
    for shot in shots {
        assert!(
            std::path::Path::new(shot.as_str().unwrap()).is_file(),
            "{shot}"
        );
    }
}

#[test]
fn the_smoke_kills_monsters_for_experience_and_levels_the_hero_up() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    let run = |dir: &str| {
        smoke(
            &install,
            &corpus,
            &["--xp", "--no-audio", "--run-dir", dir, "--steps", "5"],
        )
    };
    let a = run("target/xp-smoke-a");
    let xp = &a["xp"];
    eprintln!("{}", serde_json::to_string_pretty(xp).unwrap());
    // Kills of the same type pay 3, then 2 each (unit 750: XP 3, falloff 50, FIG-STAT-T6).
    assert!(xp["after_kills"]["xp"].as_u64().unwrap() > 0, "{xp}");
    assert_eq!(xp["levelled_up"], true, "{xp}");
    assert_eq!(xp["after_level"]["level"], 2, "{xp}");
    assert_eq!(xp["after_level"]["stat_points"], 5, "{xp}");
    assert_eq!(xp["after_level"]["ability_points"], 2, "{xp}");
    // The ability `+` waits for the ability's condition (FIG-STAT-11): the raise is refused
    // before the attribute it asks for is spent, then allowed; the point it costs is one.
    assert_eq!(xp["ability"]["allowed_before"], false, "{xp}");
    assert_eq!(xp["ability"]["spent"], true, "{xp}");
    assert_eq!(xp["ability"]["slot"], serde_json::json!([7, 0, 2]), "{xp}");
    // One attribute point for the condition and one strength point.
    assert_eq!(xp["after_spend"]["stat_points"], 3, "{xp}");
    assert_eq!(xp["after_spend"]["ability_points"], 1, "{xp}");
    // Deterministic.
    let b = run("target/xp-smoke-b");
    assert_eq!(a["xp"]["kills"], b["xp"]["kills"]);
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Saving and loading in the running game, end to end through the real binary (M-A lane L7).
//!
//! * `run --load <save>` boots straight into a retail save (the T-001 levelup save) and runs ticks;
//! * `run --smoke --save-at K --reload` saves at tick K, quickloads the file and runs on, and the
//!   sim hash at the end equals a straight run (determinism through save/load);
//! * a new game is saved whole by F5 (SAVE-01-T3) and the file loads back.
//!
//! Needs `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS` (default to the repo owner's corpus paths),
//! and the T-001 rig saves (`target/rig/saves/T-001`); skips when any is absent. Saves are written
//! only into a temporary folder.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};
use std::process::Command;

const LEVELUP: &str = "Grarg~000_Greyfell levelup.sav";

fn dir_of(name: &str, default: &str) -> Option<PathBuf> {
    let p = std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from(default), PathBuf::from);
    p.is_dir().then_some(p)
}

fn levelup_save() -> Option<PathBuf> {
    let local = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/rig/saves/T-001")
        .join(LEVELUP);
    let main = Path::new(r"D:\spellforce_reconstruction\Rust\target\rig\saves\T-001").join(LEVELUP);
    [local, main].into_iter().find(|p| p.is_file())
}

struct Env {
    install: PathBuf,
    corpus: PathBuf,
    save: PathBuf,
}

fn env() -> Option<Env> {
    let install = dir_of(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    )?;
    let corpus = dir_of(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    )?;
    let save = levelup_save()?;
    Some(Env {
        install,
        corpus,
        save,
    })
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("openforce-l7-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn run(env: &Env, args: &[&str]) -> serde_json::Value {
    // A uniquely named copy: a `Stop-Process -Name openforce` / `taskkill /IM` from another lane
    // would otherwise end this run with exit code -1 and no output.
    let src = std::path::Path::new(env!("CARGO_BIN_EXE_openforce"));
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let bin = src.with_file_name(format!("of-save-{}-{n}.exe", std::process::id()));
    let copied = std::fs::copy(src, &bin).is_ok();
    let out = Command::new(if copied { &bin } else { src })
        .args(["run", "--smoke", "--no-audio", "--no-art"])
        .args(args)
        .env("SPELLFORCE_INSTALL", &env.install)
        .env("SPELLFORCE_CORPUS", &env.corpus)
        .output()
        .unwrap();
    if copied {
        let _ = std::fs::remove_file(&bin);
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "run failed:\n{stderr}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(stdout.lines().last().unwrap()).unwrap()
}

#[test]
fn load_boots_into_the_t001_levelup_save_and_runs() {
    let Some(env) = env() else {
        eprintln!("skipped: install, corpus or the T-001 saves are absent");
        return;
    };
    let report = run(
        &env,
        &["--steps", "40", "--load", env.save.to_str().unwrap()],
    );
    assert_eq!(report["from_save"], true, "{report}");
    assert_eq!(
        report["transitions"],
        serde_json::json!(["Boot", "MainMenu", "Loading", "InGame"])
    );
    assert_eq!(report["ticks_run"], 40);
    // The save holds engine tick 8911; the world continues from it.
    assert_eq!(report["world_tick"], 8911 + 40, "{report}");
}

#[test]
fn a_save_and_reload_mid_run_matches_a_straight_run() {
    let Some(env) = env() else {
        eprintln!("skipped: install, corpus or the T-001 saves are absent");
        return;
    };
    let saves = temp_dir("reload");
    let report = run(
        &env,
        &[
            "--no-scripts",
            "--steps",
            "60",
            "--save-at",
            "25",
            "--reload",
            "--load",
            env.save.to_str().unwrap(),
            "--save-dir",
            saves.to_str().unwrap(),
        ],
    );
    // The file is the player's quicksave, in the folder asked for.
    let file = saves.join("Grarg~QUICKSAVE.sav");
    assert!(file.is_file(), "{report}");
    assert_eq!(report["tick_at_save"], 8911 + 25, "{report}");
    assert_eq!(report["tick_after_load"], 8911 + 25, "{report}");
    assert_eq!(
        report["hash_at_save"], report["hash_after_load"],
        "{report}"
    );
    assert_eq!(report["reloaded_tick"], 8911 + 60, "{report}");
    assert_eq!(report["equal"], true, "{report}");
    assert_eq!(report["straight_hash"], report["reloaded_hash"], "{report}");
    let _ = std::fs::remove_dir_all(&saves);
}

/// With the scripts on, a save carries their state (active states, variables, quest book and the
/// host's poller phases, SCRIPT-01-T2), so the reloaded run equals the straight one. The save
/// point (tick 8971) is one tick before the first poll read after a load, where four of
/// Greyfell's transitions fire, so the reload has to restore the poll phase.
#[test]
fn a_scripted_reload_matches_a_straight_run() {
    let Some(env) = env() else {
        eprintln!("skipped: install, corpus or the T-001 saves are absent");
        return;
    };
    let saves = temp_dir("scripted");
    let report = run(
        &env,
        &[
            "--steps",
            "120",
            "--save-at",
            "60",
            "--reload",
            "--load",
            env.save.to_str().unwrap(),
            "--save-dir",
            saves.to_str().unwrap(),
        ],
    );
    assert_eq!(
        report["hash_at_save"], report["hash_after_load"],
        "{report}"
    );
    assert_eq!(report["reloaded_tick"], 8911 + 120, "{report}");
    assert_eq!(report["equal"], true, "{report}");
    assert_eq!(report["straight_hash"], report["reloaded_hash"], "{report}");
    let _ = std::fs::remove_dir_all(&saves);
}

/// A new game has no source save, so F5 builds the whole file from the world and the retail map
/// (SAVE-01-T3). Without scripts (their state is not in the file yet) a save and quickload mid-run
/// matches a straight run.
///
/// The opening cutscene is not played again by a load (savecut-r59): the new game plays Greyfell's
/// scene to its end, F5 inside the scene is refused (as in the original), F5 after it writes a
/// save, F9 loads it and 600 more ticks start no scene. (A pre-game or Load-window click on the
/// *first row* of the list loads a hero save and so starts a new game: that plays the scene, and
/// is not this bug.)
#[test]
fn a_load_does_not_play_the_opening_cutscene_again() {
    let Some(env) = env() else {
        eprintln!("skipped: install, corpus or the T-001 saves are absent");
        return;
    };
    let saves = temp_dir("cutscene");
    let report = run(
        &env,
        &[
            "--cutscene",
            "--reload",
            "--save-at",
            "20",
            "--steps",
            "600",
            "--save-dir",
            saves.to_str().unwrap(),
        ],
    );
    assert_eq!(report["status"], "smoke-cutscene-reload", "{report}");
    assert!(
        report["began"].is_u64(),
        "the opening scene began: {report}"
    );
    assert!(report["ended"].is_u64(), "and ended: {report}");
    assert_eq!(report["save_refused_during_scene"], true, "{report}");
    assert_eq!(report["in_cutscene_at_load"], false, "{report}");
    assert!(report["scene_restarted_at"].is_null(), "{report}");
    assert_eq!(report["restarted"], false, "{report}");
}

#[test]
fn a_new_game_is_saved_whole_and_reloads_to_the_same_run() {
    let Some(env) = env() else {
        eprintln!("skipped: install, corpus or the T-001 saves are absent");
        return;
    };
    let saves = temp_dir("fresh");
    let report = run(
        &env,
        &[
            "--no-scripts",
            "--steps",
            "40",
            "--save-at",
            "15",
            "--reload",
            "--save-dir",
            saves.to_str().unwrap(),
        ],
    );
    let file = saves.join("Hero~QUICKSAVE.sav");
    assert!(file.is_file(), "{report}");
    assert_eq!(report["tick_at_save"], 15, "{report}");
    assert_eq!(report["tick_after_load"], 15, "{report}");
    assert_eq!(
        report["hash_at_save"], report["hash_after_load"],
        "{report}"
    );
    assert_eq!(report["equal"], true, "{report}");

    // The file is a full save: our own loader boots into it and runs on.
    let report = run(&env, &["--steps", "10", "--load", file.to_str().unwrap()]);
    assert_eq!(report["from_save"], true, "{report}");
    assert_eq!(report["world_tick"], 15 + 10, "{report}");

    // F5 on a new game reports the file it wrote.
    let report = run(
        &env,
        &[
            "--no-scripts",
            "--steps",
            "5",
            "--save-at",
            "2",
            "--save-dir",
            saves.to_str().unwrap(),
        ],
    );
    assert!(report["quicksave"]["ok"].as_str().is_some(), "{report}");
    let _ = std::fs::remove_dir_all(&saves);
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The SF2 scenario harness: a strict subset of SF1's scenario lines (`docs/TESTING.md`, "The SF2
//! scenarios"), the driver that plays it into [`crate::app::Sf2Game`], the probe paths it reads and
//! the runner's entry point for one scenario run.
//!
//! SF1's grammar, driver, probe and runner are **not** reused: they are bound to `sf_game::World`
//! (design section 1). The line syntax is the same where the subset overlaps so a reader of
//! `docs/TESTING.md` and a reader of this agree.

pub mod driver;
pub mod probe;
pub mod script;

use std::path::{Path, PathBuf};

pub use driver::{Driver, Outcome};
pub use script::{Op, Scenario, Settings, Step, Target, Value, Wait};

use sf_render::{run_live, WindowOptions};

use crate::app::{GameOptions, Sf2Game};
use crate::boot::BootOptions;

/// The folder of the app's scenarios, from the Rust root.
pub const SCENARIO_DIR: &str = "apps/openforce-sf2/scenarios";

/// Where a scenario's run files go when `--run-dir` names none.
pub const RUN_ROOT: &str = "target/sf2-scenario-runs";

/// The file a scenario name or path names, if it exists.
///
/// A word without a separator and without `.scn` is a scenario name under [`SCENARIO_DIR`]; a path
/// is taken relative to the Rust root (or absolute).
#[must_use]
pub fn resolve(root: &Path, arg: &str) -> Option<PathBuf> {
    let named_path = arg.contains('/') || arg.contains('\\') || arg.ends_with(".scn");
    let candidate = if named_path {
        let path = Path::new(arg);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        }
    } else {
        root.join(SCENARIO_DIR).join(format!("{arg}.scn"))
    };
    candidate.is_file().then_some(candidate)
}

/// Play one scenario in the real window and write its run files.
///
/// # Errors
///
/// A scenario that does not parse, an install that cannot boot, or a window that cannot be had.
/// The process exit code on success is the run's: 0 passed, 1 a failed step, 2 a timeout.
pub fn run(
    root: &Path,
    arg: &str,
    run_dir: Option<&Path>,
    boot: &BootOptions,
) -> Result<u8, String> {
    let path = resolve(root, arg).ok_or_else(|| {
        format!("no scenario `{arg}` (looked for `{SCENARIO_DIR}/{arg}.scn` and as a path)")
    })?;
    let source = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let name = path
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or("scenario")
        .to_string();
    let script = Scenario::parse(&name, &source)?;
    let settings = script.settings.clone();
    let dir = run_dir.map_or_else(
        || root.join(RUN_ROOT).join(&name),
        std::path::Path::to_path_buf,
    );
    prepare(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;

    // The harness window: device pixels, no vsync. A scenario run is the harness's own, not the
    // player's, so it reads and writes nothing of the player's folders (its saves are its own).
    std::env::set_var("OPENFORCE_WINDOW_PHYSICAL", "1");
    std::env::set_var("OPENFORCE_NOVSYNC", "1");

    let boot_options = BootOptions {
        campaign: settings.campaign,
        seed: settings.seed,
        install: boot.install.clone(),
        load: boot.load.clone(),
    };
    let save_dir = dir.join("saves");
    let mut game = Sf2Game::new(
        &boot_options,
        GameOptions {
            save_dir,
            scripted: true,
        },
    )
    .map_err(|e| e.to_string())?;
    println!("openforce-sf2: scenario {name} from {}", path.display());
    let scene = game.initial_scene();
    let options = WindowOptions {
        title: format!("OpenForce - SpellForce 2 ({name})"),
        width: settings.window.0,
        height: settings.window.1,
        fullscreen: settings.borderless,
    };
    let mut driver = driver::Driver::new(&mut game, script, dir.clone());
    let live = run_live(&scene, &options, &mut driver, None);
    let code = driver.exit_code();
    let log = driver.log_json();
    let lines = driver.closing_lines();
    let captures = driver.captures().len();
    drop(driver);
    let probe = game.probe();
    let times = crate::app::frame_report(game.stats());
    let mut log = log;
    if let Some(object) = log.as_object_mut() {
        object.insert("frame_report".to_string(), serde_json::json!(times));
    }
    write_json(&dir.join("log.json"), &log)?;
    write_json(&dir.join("probe.json"), &probe::probe_json(&probe))?;
    for line in lines.iter().chain(&times) {
        println!("{line}");
    }
    println!(
        "openforce-sf2: run directory {} ({captures} capture(s))",
        dir.display()
    );
    match live {
        Ok(report) => println!(
            "openforce-sf2: {} frame(s) presented, adapter {}",
            report.frames_presented, report.adapter
        ),
        Err(e) => return Err(format!("the window failed: {e}")),
    }
    Ok(code)
}

/// Write a JSON file beside the run's captures.
fn write_json(path: &Path, value: &serde_json::Value) -> Result<(), String> {
    let text =
        serde_json::to_string_pretty(value).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Create the run directory and drop the files of an earlier run in it, so a second run of the same
/// scenario never shows a stale capture or log (only directly in the directory, never through a
/// link or a subfolder).
fn prepare(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.ends_with(".png") || matches!(name.as_str(), "log.json" | "probe.json" | "app.log")
        {
            let _ = std::fs::remove_file(&path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sf2-scenario-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_name_resolves_under_the_scenario_folder_and_a_path_as_given() {
        let root = temp("resolve");
        let dir = root.join(SCENARIO_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("demo.scn"), "wait 1s\n").unwrap();
        assert_eq!(resolve(&root, "demo"), Some(dir.join("demo.scn")));
        assert_eq!(
            resolve(&root, "apps/openforce-sf2/scenarios/demo.scn"),
            Some(dir.join("demo.scn"))
        );
        // A backslash separates only on Windows; elsewhere it is a character of the file name.
        if cfg!(windows) {
            assert_eq!(
                resolve(&root, "apps\\openforce-sf2\\scenarios\\demo.scn"),
                Some(dir.join("demo.scn"))
            );
        }
        assert_eq!(resolve(&root, "nope"), None);
        assert_eq!(
            resolve(&root, "demo.scn"),
            None,
            "a missing path is nothing"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_run_folder_is_created_and_an_earlier_runs_files_go() {
        let dir = temp("prepare");
        std::fs::create_dir_all(dir.join("saves")).unwrap();
        for name in [
            "01_start.png",
            "log.json",
            "probe.json",
            "app.log",
            "keep.txt",
        ] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        std::fs::write(dir.join("saves").join("keep.of2c"), b"x").unwrap();
        prepare(&dir).unwrap();
        assert!(!dir.join("01_start.png").exists());
        assert!(!dir.join("log.json").exists());
        assert!(!dir.join("probe.json").exists());
        assert!(!dir.join("app.log").exists());
        assert!(dir.join("keep.txt").exists(), "another file stays");
        assert!(dir.join("saves").join("keep.of2c").exists(), "a save stays");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_json_file_is_pretty_and_readable() {
        let dir = temp("json");
        let path = dir.join("log.json");
        write_json(&path, &serde_json::json!({"a": 1, "b": [true, null]})).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\n  \"a\": 1"), "{text}");
        let back: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back["a"], serde_json::json!(1));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

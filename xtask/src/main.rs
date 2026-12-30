// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! xtask — the gates (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8: a check that cannot fail is not a check,
//! so every gate here has a self-test that plants a violation and watches it fail).

mod assets;
mod buildslot;
mod ci;
mod cleanroom;
mod determinism;
mod editor_scenarios;
mod editor_style;
mod evidence;
mod golden;
mod heavy;
mod kb;
mod lanetest;
mod layers;
mod native;
mod package;
mod packed;
mod quarantine;
mod relevance;
mod rundirs;
mod scenarios;
mod setupshots;
mod sf2_scenarios;
mod testtargets;
mod world_writes;

use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

#[derive(Parser)]
#[command(
    name = "xtask",
    about = "OpenForce workspace automation: gates, CI, self-tests."
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// The whole gate: fmt, clippy (no-panic lints), tests, layers, cleanroom, assets, corpus.
    Ci,
    /// The quarantined load-flaky tests (`xtask/src/quarantine.rs`), run once on their own and
    /// reported: never part of `ci`'s verdict, never a gate.
    Quarantine,
    /// Run every gate against seeded-bad input; all must FAIL as designed.
    SelfTest,
    /// Native-resolution digests of 2-D screens (apps/openforce/scenarios/native, 1920 x 1080):
    /// play them and compare with the committed digests; a mismatch keeps the PNG and a diff
    /// crop under `target/`. Not part of `ci` or `gate`.
    Native {
        /// Comma-separated native scenario names (default: all).
        #[arg(long)]
        only: Option<String>,
        /// Compare the last run again; play nothing.
        #[arg(long)]
        no_run: bool,
        /// Write the digests (and the local baseline) of the run.
        #[arg(long)]
        approve: bool,
        /// Take the machine's GPU slots from a stuck run.
        #[arg(long)]
        force: bool,
    },
    /// Layering check only.
    Layers,
    /// Run a command while holding one of the machine's build slots (`docs/TESTING.md`, "Build
    /// slots"): `cargo xtask slot -- cargo test -p sf-ui`. Sets the shared sccache and the job
    /// count for the command when the caller named none.
    Slot {
        /// The command and its arguments, after `--`.
        #[arg(last = true, num_args = 1..)]
        command: Vec<String>,
    },
    /// A lane's own tests, inside a build slot: `cargo xtask lane-test -- -p sf-ui --lib picking`.
    /// Refuses `--workspace`, the whole `openforce` suite and a bare `cargo test` from a lane
    /// worktree (AGENTS 4, "Test once, at the end"); `OPENFORCE_FULL_SUITE=1` overrides.
    LaneTest {
        /// The arguments after `cargo test`, after `--`.
        #[arg(last = true, num_args = 1..)]
        args: Vec<String>,
    },
    /// Run-directory shape scan only.
    Rundirs {
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Cleanroom (decompiler-fingerprint) scan only.
    Cleanroom {
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Test-target scan only: every `tests/*.rs` file is a module of its package's `all`
    /// binary or an own `[[test]]` target with a recorded reason (`docs/TESTING.md`).
    TestTargets {
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// World-write lint only: the app layer must not mutate the simulation outside the
    /// command stream (MP-01-17, brief phase P4).
    WorldWrites {
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Determinism scan only: no inexact float function, `HashMap`/`HashSet` or wall clock in the
    /// simulation crates' non-test code (MP-01, `docs/spec/MP-01.md`).
    Determinism {
        #[arg(long)]
        path: Option<PathBuf>,
        /// List the standing exceptions and their reasons instead of scanning.
        #[arg(long)]
        exceptions: bool,
    },
    /// Editor skin scan only: literal UI colours belong in ui/style.rs.
    EditorStyle {
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Asset/licence scan only.
    Assets {
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// The original-first review list since `--base` (`docs/RESEARCH.md`): hedged rules,
    /// special-case literals, cited addresses without a KB entry, rule commits without a source.
    Evidence {
        /// The branch the change is measured against.
        #[arg(long, default_value = "main")]
        base: String,
        /// Fail on any finding (lanes, before they report).
        #[arg(long)]
        strict: bool,
    },
    /// The engine knowledge base (`docs/kb`): validate the entries, then write INDEX.md,
    /// TODO.md and COVERAGE.md. `--check` validates only (what `ci` runs).
    Kb {
        /// Validate only; write nothing.
        #[arg(long)]
        check: bool,
        /// The decompiler output directory (default: `target/decomp`); the reach part of
        /// COVERAGE.md is skipped when it is absent.
        #[arg(long)]
        decomp: Option<PathBuf>,
        /// Print every error (default: the first 50). The summary by kind and file is always
        /// printed.
        #[arg(long)]
        all: bool,
    },
    /// Play the windowed scenarios (apps/openforce/scenarios) against the real game window.
    Scenarios {
        /// Comma-separated scenario names (default: all).
        #[arg(long)]
        only: Option<String>,
        /// How input reaches the window: inject (default) or os (SendInput, Windows).
        #[arg(long, default_value = "inject")]
        input: String,
        /// Scenarios played at once, each its own process and window (default: a third of the
        /// cores, at most 4).
        #[arg(long)]
        jobs: Option<usize>,
        /// Play the suite twice and compare the two runs: the sim tick of every step and every
        /// capture byte for byte (`docs/TESTING.md`, the determinism check).
        #[arg(long)]
        twice: bool,
        /// Compare each passing scenario's captures with the approved references
        /// (`apps/openforce/scenarios/golden`).
        #[arg(long)]
        golden: bool,
        /// With --golden: do not play, compare the captures of the last run.
        #[arg(long)]
        no_run: bool,
        /// Approve the last run's captures of these scenarios (comma-separated, or `all`) as
        /// the references. Look at the captures first.
        #[arg(long)]
        approve: Option<String>,
        /// With --approve or --golden --no-run: take the captures from this run folder (one folder per scenario)
        /// instead of `target/scenario-runs`.
        #[arg(long)]
        from: Option<PathBuf>,
        /// With --approve: a CSV file `scenario,capture,...`; only the captures it names are
        /// approved (a pending mark on them is dropped), every other reference stays.
        #[arg(long = "list-file", value_name = "FILE")]
        approve_list: Option<PathBuf>,
        /// Take the machine's suite lock even if another live suite holds it (a stuck run).
        #[arg(long)]
        force: bool,
        /// Also play the review scenarios (borderless fullscreen: they cover the monitor).
        #[arg(long)]
        review: bool,
        /// Play only the scenarios relevant to what changed since this git ref.
        #[arg(long)]
        changed: Option<String>,
        /// Play the **install path**: a scratch `.ofpak`-only install the setup builds under
        /// `target/packed-install` (no `SPELLFORCE_CORPUS`; rebuilt when its inputs change) and
        /// the short install-path set (`docs/TESTING.md`).
        #[arg(long)]
        packed: bool,
        /// With `--packed`: play this install instead of the scratch one (read-only).
        #[arg(long)]
        install: Option<PathBuf>,
        /// Build profile of the game the scenarios play: release (default; perf scenarios and
        /// goldens) or dev (faster; a lane's own captures once the scene is proven identical).
        #[arg(long, default_value = "release")]
        profile: String,
        /// Print which scenarios would play, and play nothing.
        #[arg(long)]
        list: bool,
        /// Share one warm process per machine slot among the scenarios that start from Greyfell
        /// (`docs/TESTING.md`, "Warm runner"): the map is booted and loaded once per slot. Off by
        /// default until the proven list is complete; `OPENFORCE_SCENARIOS_WARM=1` does the same.
        #[arg(long)]
        warm: bool,
        /// One process per scenario, as before (the default).
        #[arg(long)]
        cold: bool,
        /// Play at once even while the lead's full suite or gate holds the machine's gate ticket
        /// (`sf_testkit::slots::take_gate`, `docs/TESTING.md`, "The quiet machine"). A one-off
        /// look during the lead's pass; the default waits, naming the holder once.
        #[arg(long)]
        no_quiet: bool,
    },
    /// Play the editor's scenarios (apps/editor/scenarios) in the real editor window: an editor
    /// run's own `--script` and `capture:` steps, checked against the approved references
    /// (`apps/editor/scenarios/golden`), `docs/TESTING.md`.
    EditorScenarios {
        /// Comma-separated scenario names (default: all).
        #[arg(long)]
        only: Option<String>,
        /// Approve the last run's captures of these scenarios (comma-separated, or `all`) as the
        /// references. Look at the captures first; a pending capture is never approved.
        #[arg(long)]
        approve: Option<String>,
        /// Do not play: compare (or approve) the captures of the last run.
        #[arg(long)]
        no_run: bool,
        /// Do not compare the captures with the references (play the scenarios only).
        #[arg(long)]
        no_golden: bool,
        /// Build profile of the editor: release (the default; the references) or dev (faster).
        #[arg(long, default_value = "release")]
        profile: String,
        /// Print which scenarios would play, and play nothing.
        #[arg(long)]
        list: bool,
        /// Take the machine's GPU slots from a stuck run.
        #[arg(long)]
        force: bool,
    },
    /// Play the setup's shots (apps/openforce-setup/shots) in the real setup window: its own
    /// `--script` and `capture:` steps, the fixture repository served in-process, checked
    /// against the approved references (`apps/openforce-setup/shots/golden`),
    /// `docs/TESTING.md`, "Setup shots".
    SetupShots {
        /// Comma-separated shot names (default: all; a lane worktree must pass it).
        #[arg(long)]
        only: Option<String>,
        /// Approve the last run's captures of these shots (comma-separated, or `all`).
        #[arg(long)]
        approve: Option<String>,
        /// Do not play: compare (or approve) the captures of the last run.
        #[arg(long)]
        no_run: bool,
        /// Do not compare the captures with the references (play only).
        #[arg(long)]
        no_golden: bool,
        /// Build profile of the setup: dev (the default here; faster) or release.
        #[arg(long, default_value = "dev")]
        profile: String,
        /// Print which shots would play, and play nothing.
        #[arg(long)]
        list: bool,
        /// Take the machine's GPU slots from a stuck run.
        #[arg(long)]
        force: bool,
    },
    /// Play the SpellForce 2 scenarios (`apps/openforce-sf2/scenarios`) in the real game window
    /// (`docs/TESTING.md`, "The SF2 scenarios"): the harness's own runner, at most two of the
    /// machine's slots, no goldens before M5.
    Sf2Scenarios {
        /// Comma-separated scenario names (default: all; a lane worktree must pass it).
        #[arg(long)]
        only: Option<String>,
        /// Build profile of the app: dev (the default here; a lane's) or release.
        #[arg(long, default_value = "dev")]
        profile: String,
        /// The most windows at once, 1 to 2 (the SF2 runner never holds more slots).
        #[arg(long, default_value_t = 2)]
        max_slots: usize,
        /// Print which scenarios would play, and play nothing.
        #[arg(long)]
        list: bool,
        /// Take the machine's GPU slots from a stuck run.
        #[arg(long)]
        force: bool,
    },
    /// The merge gate: ci, then the scenarios with the golden comparison **once** (needs the
    /// corpus), the determinism check (`--twice`) on the changed set only, then the install-path
    /// set on the scratch ofpak-only install (`scenarios --packed`).
    /// Full by default; `--changed <base>` narrows ci's tests and the scenarios to the change.
    Gate {
        /// Only what is relevant to the paths changed since this git ref (e.g. `main`).
        #[arg(long)]
        changed: Option<String>,
        /// Also play the review scenarios (borderless fullscreen; takes the monitor).
        #[arg(long)]
        review: bool,
        /// Skip the determinism pass (the changed scenarios played twice).
        #[arg(long)]
        once: bool,
        /// The base of the determinism pass: the scenarios whose own `.scn` or golden changed since
        /// it, plus the `render` area of a renderer change (default: `origin/main`, else `main~1`).
        /// `--changed` wins when both are given.
        #[arg(long)]
        base: Option<String>,
        /// Print the tests and the scenarios the gate would run once and twice; run nothing.
        #[arg(long)]
        dry_run: bool,
        /// Do not hold the machine's gate ticket: other window runs may play beside this pass.
        #[arg(long)]
        no_quiet: bool,
        /// The fast SpellForce 2 gate instead (`docs/TESTING.md`, "The SF2 gate"): fmt, clippy and
        /// tests of the `sf2-*` packages and the shared crates SF2 depends on, the source scans
        /// and the KB check. No scenarios, no goldens; under 10 minutes.
        #[arg(long, conflicts_with_all = ["changed", "review", "once", "base", "dry_run"])]
        sf2: bool,
    },
    /// The heavy tests (`#[ignore = "heavy: ..."]`: corpus walks, video decodes, encoder runs)
    /// that `ci` never runs. Without `--changed` every registered binary is selected.
    Heavy {
        /// Comma-separated binaries: `video_totals`, a package (`sfkit`) or `pkg/bin`.
        #[arg(long)]
        only: Option<String>,
        /// Only the binaries whose OWN package changed since this git ref (no dependents).
        #[arg(long)]
        changed: Option<String>,
        /// Print the selection and the cargo command per binary; run nothing.
        #[arg(long)]
        list: bool,
        /// Also run the ignored tests that need a deliberate request (tens of minutes).
        #[arg(long)]
        deliberate: bool,
    },
    /// Lay out the Windows release folder the way `release.yml` does (build, notices,
    /// the included mods); no game data. `cargo xtask package <out-dir>` (`docs/RELEASE.md`). With
    /// `--patch-from`/`--patch-to` it writes a delta patch between two game-folder states instead
    /// (`docs/spec/ASSETS-04-PACK.md`, ASSETS-04-PACK-10), and `out` is then the `.ofpak`.
    Package {
        /// The folder the package is laid out in.
        out: PathBuf,
        /// Do not build; use the release binaries already under the target dir.
        #[arg(long)]
        no_build: bool,
        /// Write a delta patch instead: the state the patch is against (a game folder: loose
        /// files and the `.ofpak`s at its top level). Needs --patch-to, --patch-id and
        /// --patch-version; `out` is then the `.ofpak` to write.
        #[arg(long, requires_all = ["patch_to", "patch_id", "patch_version"])]
        patch_from: Option<PathBuf>,
        /// The state the patch brings an install to.
        #[arg(long)]
        patch_to: Option<PathBuf>,
        /// The fix's id, `[a-z0-9._-]+` (the setup replaces a pack of the same id by version).
        #[arg(long)]
        patch_id: Option<String>,
        /// The patch's version within its id.
        #[arg(long)]
        patch_version: Option<u32>,
    },
    /// Corpus census.
    Corpus {
        #[arg(long)]
        require: bool,
        #[arg(long)]
        write: Option<PathBuf>,
    },
    /// A test corpus shard (`docs/TESTING.md`, "Test corpora"): one read-only master mirrored by
    /// junctions (directories) and hard links (files); the writable paths are copied instead. No
    /// bytes are copied twice, and removing the shard unlinks its junctions - never the master.
    Shard {
        /// `link` (make a shard), `check` (compare it with its master) or `remove`.
        #[arg(long, default_value = "link")]
        action: String,
        /// The read-only master (`link` and `check`).
        #[arg(long)]
        master: Option<PathBuf>,
        /// The shard folder (every action).
        #[arg(long)]
        shard: PathBuf,
        /// Comma-separated paths copied instead of linked. Default: the corpus's writable
        /// paths (`data/GameData.cff`, `openforce.cfg`, `mods.json`, `save`, `mods`).
        #[arg(long)]
        writable: Option<String>,
        /// Do not create junctions; copy the folders (and say so in the report).
        #[arg(long)]
        no_junctions: bool,
        /// Do not hard-link files; copy them.
        #[arg(long)]
        no_links: bool,
    },
}

/// The Rust workspace root (`.../Rust`). The git top level of the current directory wins, so a
/// shared `CARGO_TARGET_DIR` across worktrees still checks the tree the command was run in. The
/// compile-time location is the fallback (no git, or not a workspace checkout).
fn rust_root() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        git_top_level()
            .filter(|p| p.join("Cargo.toml").is_file() && p.join("xtask").is_dir())
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."))
            })
    })
    .clone()
}

/// `git rev-parse --show-toplevel` from the current directory, if git knows one.
fn git_top_level() -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
}

/// The names of the workspace's packages, from `cargo metadata` run in `root`.
fn workspace_package_names(root: &Path) -> Option<Vec<String>> {
    let out = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(root)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let names = json
        .get("packages")?
        .as_array()?
        .iter()
        .filter_map(|p| p.get("name").and_then(serde_json::Value::as_str))
        .map(str::to_owned)
        .collect();
    Some(names)
}

/// `cargo fmt --check`, one package at a time. `cargo fmt --all` hands rustfmt every workspace
/// file on one command line, which overflows the Windows limit (32,767 characters, os error 206)
/// once the tree's path is long, as in a worktree under `.claude\worktrees`. Per package, each
/// command line stays short. Falls back to `--all` only when the package list is unavailable.
fn fmt_check(root: &Path) -> bool {
    let run = |args: &[&str]| {
        Command::new("cargo")
            .args(args)
            .current_dir(root)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    match workspace_package_names(root) {
        Some(names) if !names.is_empty() => names
            .iter()
            .all(|name| run(&["fmt", "-p", name, "--", "--check"])),
        _ => run(&["fmt", "--all", "--", "--check"]),
    }
}

/// The tree root (`Rust/..`), where `game_data` lives.
fn tree_root() -> PathBuf {
    rust_root()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let code = match cli.command {
        Cmd::Ci => ci::run(None),
        Cmd::Quarantine => quarantine::run(&rust_root()),
        Cmd::SelfTest => self_test(),
        Cmd::Native {
            only,
            no_run,
            approve,
            force,
        } => native::run(
            &rust_root(),
            native::Options {
                only: only.as_deref(),
                no_run,
                approve,
                force,
            },
        ),
        Cmd::Package {
            out,
            no_build,
            patch_from,
            patch_to,
            patch_id,
            patch_version,
        } => {
            if let Some(from) = patch_from {
                let to = patch_to.unwrap_or_default();
                let id = patch_id.unwrap_or_default();
                let version = patch_version.unwrap_or(1);
                let options = package::PatchOptions {
                    from: &from,
                    to: &to,
                    id: &id,
                    version,
                    out: &out,
                };
                match package::run_patch(&options) {
                    Ok(()) => 0,
                    Err(e) => {
                        println!("[package] FAIL {e}");
                        1
                    }
                }
            } else {
                let options = package::Options {
                    out: &out,
                    no_build,
                };
                match package::run_package(&rust_root(), &options) {
                    Ok(()) => 0,
                    Err(e) => {
                        println!("[package] FAIL {e}");
                        1
                    }
                }
            }
        }
        Cmd::Slot { command } => buildslot::run(&rust_root(), &command),
        Cmd::LaneTest { args } => lanetest::run(&rust_root(), &args),
        Cmd::Layers => match layers::check_workspace(&rust_root()) {
            Ok(()) => {
                println!("[layers] OK");
                0
            }
            Err(e) => {
                println!("[layers] FAIL {e}");
                1
            }
        },
        Cmd::Rundirs { path } => {
            let root = path.unwrap_or_else(rust_root);
            let violations = rundirs::scan_path(&root);
            let lines: Vec<String> = violations
                .iter()
                .map(|(file, line, why)| format!("{}:{line}: {why}", file.display()))
                .collect();
            report("rundirs", &lines.len().to_string(), lines.is_empty());
            print_violations(&lines);
            i32::from(!lines.is_empty())
        }
        Cmd::Cleanroom { path } => {
            let root = path.unwrap_or_else(rust_root);
            let violations = cleanroom::scan_path(&root);
            let lines: Vec<String> = violations.iter().map(|v| v.to_string()).collect();
            report("cleanroom", &lines.len().to_string(), lines.is_empty());
            print_violations(&lines);
            i32::from(!lines.is_empty())
        }
        Cmd::TestTargets { path } => {
            let root = path.unwrap_or_else(rust_root);
            let findings = testtargets::scan(&root);
            report(
                "tests",
                &format!("{} findings", findings.len()),
                findings.is_empty(),
            );
            print_violations(&findings);
            i32::from(!findings.is_empty())
        }
        Cmd::WorldWrites { path } => {
            let root = path.unwrap_or_else(rust_root);
            let findings = world_writes::scan_path(&root);
            report(
                "world-writes",
                &format!("{} findings", findings.len()),
                findings.is_empty(),
            );
            for f in findings.iter().take(40) {
                println!("    {f}");
            }
            i32::from(!findings.is_empty())
        }
        Cmd::Determinism { path, exceptions } => {
            if exceptions {
                for a in determinism::ALLOWED {
                    println!("{} `{}`: {}", a.file, a.token, a.reason);
                }
                return ExitCode::SUCCESS;
            }
            let root = path.unwrap_or_else(rust_root);
            let lines: Vec<String> = determinism::scan_path(&root)
                .iter()
                .map(ToString::to_string)
                .collect();
            report(
                "determinism",
                &format!("{} findings", lines.len()),
                lines.is_empty(),
            );
            print_violations(&lines);
            i32::from(!lines.is_empty())
        }
        Cmd::Evidence { base, strict } => evidence::run(&rust_root(), &base, strict),
        Cmd::Kb { check, decomp, all } => {
            println!("[kb] root {}", rust_root().display());
            kb::run(&rust_root(), check, decomp.as_deref(), all)
        }
        Cmd::EditorStyle { path } => {
            let root = path.unwrap_or_else(rust_root);
            let violations = editor_style::scan_path(&root);
            let lines: Vec<String> = violations
                .iter()
                .map(|v| format!("{}:{}: {}", v.path, v.line, v.what))
                .collect();
            report(
                "editor-style",
                &format!("{} findings", lines.len()),
                lines.is_empty(),
            );
            print_violations(&lines);
            i32::from(!lines.is_empty())
        }
        Cmd::Assets { path } => {
            let root = path.unwrap_or_else(rust_root);
            let violations = assets::scan_path(&root);
            let lines: Vec<String> = violations.iter().map(|v| v.to_string()).collect();
            report("assets", &lines.len().to_string(), lines.is_empty());
            print_violations(&lines);
            i32::from(!lines.is_empty())
        }
        Cmd::Scenarios {
            only,
            input,
            jobs,
            twice,
            golden,
            no_run,
            approve,
            from,
            approve_list,
            force,
            review,
            changed,
            packed,
            install,
            profile,
            list,
            warm,
            cold,
            no_quiet,
        } => {
            let Some(profile) = scenarios::Profile::parse(&profile) else {
                eprintln!("[scenarios] unknown --profile '{profile}' (release or dev)");
                return ExitCode::from(2);
            };
            scenarios::run(
                &rust_root(),
                scenarios::Options {
                    only: only.as_deref(),
                    input: &input,
                    jobs,
                    twice,
                    force,
                    golden: scenarios::GoldenOptions {
                        compare: golden,
                        no_run,
                        approve: approve.as_deref(),
                        from: from.as_deref().and_then(|p| p.to_str()),
                        list: approve_list.as_deref().and_then(|p| p.to_str()),
                    },
                    review,
                    changed: changed.as_deref(),
                    list,
                    packed,
                    install: install.as_deref().and_then(|p| p.to_str()),
                    profile,
                    warm: (warm
                        || std::env::var_os("OPENFORCE_SCENARIOS_WARM").is_some_and(|v| v == "1"))
                        && !cold,
                    no_quiet,
                },
            )
        }
        Cmd::EditorScenarios {
            only,
            approve,
            no_run,
            no_golden,
            profile,
            list,
            force,
        } => {
            let Some(profile) = scenarios::Profile::parse(&profile) else {
                eprintln!("[editor-scenarios] unknown --profile '{profile}' (release or dev)");
                return ExitCode::from(2);
            };
            editor_scenarios::run(
                &rust_root(),
                editor_scenarios::Options {
                    only: only.as_deref(),
                    approve: approve.as_deref(),
                    no_run,
                    compare: !no_golden,
                    profile,
                    list,
                    force,
                },
            )
        }
        Cmd::SetupShots {
            only,
            approve,
            no_run,
            no_golden,
            profile,
            list,
            force,
        } => {
            let Some(profile) = scenarios::Profile::parse(&profile) else {
                eprintln!("[setup-shots] unknown --profile '{profile}' (dev or release)");
                return ExitCode::from(2);
            };
            setupshots::run(
                &rust_root(),
                setupshots::Options {
                    only: only.as_deref(),
                    approve: approve.as_deref(),
                    no_run,
                    compare: !no_golden,
                    profile,
                    list,
                    force,
                },
            )
        }
        Cmd::Sf2Scenarios {
            only,
            profile,
            max_slots,
            list,
            force,
        } => {
            let Some(profile) = scenarios::Profile::parse(&profile) else {
                eprintln!("[sf2-scenarios] unknown --profile '{profile}' (dev or release)");
                return ExitCode::from(2);
            };
            sf2_scenarios::run(
                &rust_root(),
                sf2_scenarios::Options {
                    only: only.as_deref(),
                    profile,
                    max_slots,
                    list,
                    force,
                },
            )
        }
        Cmd::Gate {
            changed,
            review,
            once,
            base,
            dry_run,
            no_quiet,
            sf2,
        } => {
            if sf2 {
                gate_sf2()
            } else {
                gate(
                    changed.as_deref(),
                    review,
                    once,
                    base.as_deref(),
                    dry_run,
                    no_quiet,
                )
            }
        }
        Cmd::Heavy {
            only,
            changed,
            list,
            deliberate,
        } => heavy::run(
            &rust_root(),
            heavy::Options {
                only: only.as_deref(),
                changed: changed.as_deref(),
                list,
                deliberate,
            },
        ),
        Cmd::Corpus { require, write } => corpus(require, write.as_deref()),
        Cmd::Shard {
            action,
            master,
            shard,
            writable,
            no_junctions,
            no_links,
        } => {
            let policy = sf_testkit::shared::Policy {
                junctions: !no_junctions
                    && sf_testkit::shared::Policy::from_environment().junctions,
                links: !no_links && sf_testkit::shared::Policy::from_environment().links,
            };
            shard_command(
                &action,
                master.as_deref(),
                &shard,
                writable.as_deref(),
                policy,
            )
        }
    };
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

/// `cargo xtask shard`: build, check or remove a linked test-corpus shard (`sf-testkit::shared`).
fn shard_command(
    action: &str,
    master: Option<&Path>,
    shard: &Path,
    writable: Option<&str>,
    policy: sf_testkit::shared::Policy,
) -> i32 {
    use sf_testkit::shared;
    match action {
        "link" => {
            let Some(master) = master else {
                println!("[shard] FAIL link needs --master <the read-only corpus>");
                return 1;
            };
            let list: Vec<&str> = match writable {
                Some(text) => text
                    .split(',')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .collect(),
                None => shared::SHARD_WRITABLE.to_vec(),
            };
            match shared::link_shard_with(master, shard, &list, policy) {
                Ok(report) => {
                    println!("[shard] {}", report.describe());
                    if report.copied_files > 0 || report.copied_dirs > 0 {
                        println!(
                            "[shard] copied: {} file(s) in {} folder(s) (the writable paths and \
                             the fallbacks named above)",
                            report.copied_files, report.copied_dirs
                        );
                    }
                    0
                }
                Err(e) => {
                    println!("[shard] FAIL {e}");
                    1
                }
            }
        }
        "check" => {
            let Some(master) = master else {
                println!("[shard] FAIL check needs --master <the read-only corpus>");
                return 1;
            };
            match shared::verify(master, shard) {
                Ok(check) if check.ok() => {
                    println!(
                        "[shard] OK {} file(s) read like {} ({} junction(s))",
                        check.files,
                        master.display(),
                        check.junctioned_dirs
                    );
                    0
                }
                Ok(check) => {
                    println!(
                        "[shard] FAIL {} file(s) compared, {} difference(s):",
                        check.files,
                        check.problems.len()
                    );
                    for problem in check.problems.iter().take(20) {
                        println!("    {problem}");
                    }
                    1
                }
                Err(e) => {
                    println!("[shard] FAIL {e}");
                    1
                }
            }
        }
        "remove" => match shared::remove_shard(shard) {
            Ok(unlinked) => {
                println!(
                    "[shard] removed {} ({} junction(s) unlinked; the master is untouched)",
                    shard.display(),
                    unlinked
                );
                0
            }
            Err(e) => {
                println!("[shard] FAIL {e}");
                1
            }
        },
        other => {
            println!("[shard] FAIL unknown action '{other}': link, check or remove");
            1
        }
    }
}

fn print_violations(lines: &[String]) {
    for v in lines.iter().take(50) {
        println!("    {v}");
    }
    if lines.len() > 50 {
        println!("    … and {} more", lines.len().saturating_sub(50));
    }
}

fn report(name: &str, result: &str, ok: bool) {
    if ok {
        println!("[{name}] OK {result}");
    } else {
        println!("[{name}] FAIL {result}");
    }
}

fn cargo(args: &[&str]) -> bool {
    Command::new("cargo")
        .args(args)
        .current_dir(rust_root())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// The in-process source scans of `ci` (layers, run directories, test targets, clean room,
/// determinism, world writes, editor style, assets): about 25 s together, independent of the
/// cargo steps. Returns whether every scan was clean; the report lines go to `out`.
fn source_scans(out: &mut Vec<String>) -> bool {
    let line = |name: &str, result: &str, ok: bool| {
        if ok {
            format!("[{name}] OK {result}")
        } else {
            format!("[{name}] FAIL {result}")
        }
    };
    let root = rust_root();
    let mut ok = true;
    match layers::check_workspace(&root) {
        Ok(()) => out.push("[layers] OK".into()),
        Err(e) => {
            out.push(format!("[layers] FAIL {e}"));
            ok = false;
        }
    }
    let rundir_violations = rundirs::scan_path(&root);
    let clean = rundir_violations.is_empty();
    out.push(line(
        "rundirs",
        &format!("{} findings", rundir_violations.len()),
        clean,
    ));
    ok &= clean;
    let test_target_findings = testtargets::scan(&root);
    let clean = test_target_findings.is_empty();
    out.push(line(
        "tests",
        &format!("{} findings", test_target_findings.len()),
        clean,
    ));
    out.extend(
        test_target_findings
            .iter()
            .take(50)
            .map(|v| format!("    {v}")),
    );
    if test_target_findings.len() > 50 {
        out.push(format!(
            "    . and {} more",
            test_target_findings.len().saturating_sub(50)
        ));
    }
    ok &= clean;
    let cleanroom_violations = cleanroom::scan_path(&root);
    let clean = cleanroom_violations.is_empty();
    out.push(line(
        "cleanroom",
        &format!("{} findings", cleanroom_violations.len()),
        clean,
    ));
    ok &= clean;
    let determinism_findings = determinism::scan_path(&root);
    let clean = determinism_findings.is_empty();
    out.push(line(
        "determinism",
        &format!("{} findings", determinism_findings.len()),
        clean,
    ));
    out.extend(
        determinism_findings
            .iter()
            .take(20)
            .map(|f| format!("    {f}")),
    );
    ok &= clean;
    let world_write_findings = world_writes::scan_path(&root);
    let clean = world_write_findings.is_empty();
    out.push(line(
        "world-writes",
        &format!("{} findings", world_write_findings.len()),
        clean,
    ));
    out.extend(
        world_write_findings
            .iter()
            .take(40)
            .map(|f| format!("    {f}")),
    );
    ok &= clean;
    let editor_style_violations = editor_style::scan_path(&root);
    let clean = editor_style_violations.is_empty();
    out.push(line(
        "editor-style",
        &format!("{} findings", editor_style_violations.len()),
        clean,
    ));
    out.extend(
        editor_style_violations
            .iter()
            .take(40)
            .map(|f| format!("    {}:{}: {}", f.path, f.line, f.what)),
    );
    ok &= clean;
    let asset_violations = assets::scan_path(&root);
    let clean = asset_violations.is_empty();
    out.push(line(
        "assets",
        &format!("{} findings", asset_violations.len()),
        clean,
    ));
    ok &= clean;
    ok
}

/// The merge gate: `ci`, then every scenario with the golden comparison **once**, then the
/// determinism check (`--twice`) on the changed set only ([`scenarios::twice_set`]: the scenarios
/// whose own `.scn` or golden changed, plus the `render` area of a renderer change), then the
/// install-path set on the scratch `.ofpak`-only install (`scenarios --packed`), `docs/TESTING.md`.
///
/// It holds the machine's gate ticket around its scenario parts (`sf_testkit::slots::take_gate`,
/// measure A of `target/speedplan30/REPORT.md` s.2): every other window run waits while the pass
/// plays, so the same scenarios do not cost 2.65x. Builds and headless tests never see it.
fn gate(
    changed: Option<&str>,
    review: bool,
    once: bool,
    base: Option<&str>,
    dry_run: bool,
    no_quiet: bool,
) -> i32 {
    let root = rust_root();
    sf_testkit::slots::set_quiet_disabled(no_quiet);
    let packages = match changed {
        Some(base) => {
            let tested = relevance::changed_paths(&root, base)
                .and_then(|paths| relevance::test_packages(&root, &paths));
            match tested {
                Ok(p) => {
                    match &p {
                        Some(list) => println!(
                            "[gate] --changed {base}: tests for {} package(s): {}",
                            list.len(),
                            list.join(", ")
                        ),
                        None => println!("[gate] --changed {base}: the whole workspace"),
                    }
                    p
                }
                Err(e) => {
                    println!("[gate] FAIL --changed {base}: {e}");
                    return 1;
                }
            }
        }
        None => None,
    };
    let (twice_base, twice_names) = match scenarios::twice_set(&root, changed, base) {
        Ok(plan) => plan,
        Err(e) => {
            println!("[gate] FAIL the determinism set: {e}");
            return 1;
        }
    };
    if dry_run {
        println!("[gate] --dry-run: nothing runs; the plan is printed");
        let code = scenarios::run(
            &root,
            scenarios::Options {
                only: None,
                input: "inject",
                jobs: None,
                twice: false,
                force: false,
                golden: scenarios::GoldenOptions {
                    compare: true,
                    ..Default::default()
                },
                review,
                changed,
                list: true,
                packed: false,
                install: None,
                profile: scenarios::Profile::Release,
                warm: std::env::var_os("OPENFORCE_SCENARIOS_WARM").is_some_and(|v| v == "1"),
                no_quiet,
            },
        );
        if code != 0 {
            return code;
        }
        if once {
            println!("[gate] --once: no determinism pass");
        } else if twice_names.is_empty() {
            println!(
                "[gate] the determinism check (--twice): nothing changed since {twice_base} that \
                 plays twice (no `.scn`, golden or renderer change)"
            );
        } else {
            println!(
                "[gate] the determinism check (--twice) would play {} scenario(s) against \
                 {twice_base}:",
                twice_names.len()
            );
            for name in &twice_names {
                println!("  {name}");
            }
        }
        return 0;
    }
    let code = ci::run(packages.as_deref());
    if code != 0 {
        println!("[gate] FAIL at ci");
        return code;
    }
    if let Some(base) = changed {
        // Heavy binaries run only when their OWN package changed; a full gate never runs them.
        let code = heavy::run(
            &root,
            heavy::Options {
                only: None,
                changed: Some(base),
                list: false,
                deliberate: false,
            },
        );
        if code != 0 {
            println!("[gate] FAIL at heavy");
            return code;
        }
    }
    // The quiet machine: the lead's pass holds the ticket while its windows play. ci is done, so
    // no test binary of this process's own waits behind it.
    let _ticket =
        (!no_quiet).then(|| sf_testkit::slots::take_gate(&sf_testkit::slots::slot_home(&root)));
    let code = scenarios::run(
        &root,
        scenarios::Options {
            only: None,
            input: "inject",
            jobs: None,
            // Measure D: the suite is played once. The determinism check is the `--twice` pass
            // below, on the changed set only.
            twice: false,
            force: false,
            golden: scenarios::GoldenOptions {
                compare: true,
                ..Default::default()
            },
            review,
            changed,
            list: false,
            packed: false,
            install: None,
            profile: scenarios::Profile::Release,
            warm: std::env::var_os("OPENFORCE_SCENARIOS_WARM").is_some_and(|v| v == "1"),
            no_quiet,
        },
    );
    if code != 0 {
        println!("[gate] FAIL at scenarios/golden");
        return code;
    }
    if once {
        println!("[gate] --once: no determinism pass");
    } else if twice_names.is_empty() {
        println!(
            "[gate] the determinism check: nothing changed since {twice_base} that plays twice \
             (no `.scn`, golden or renderer change)"
        );
    } else {
        println!(
            "[gate] the determinism check (--twice): {} scenario(s) against {twice_base}:",
            twice_names.len()
        );
        for line in wrap_names(&twice_names) {
            println!("  {line}");
        }
        let only = twice_names.join(",");
        let code = scenarios::run(
            &root,
            scenarios::Options {
                only: Some(&only),
                input: "inject",
                jobs: None,
                twice: true,
                force: false,
                golden: scenarios::GoldenOptions::default(),
                review,
                changed: None,
                list: false,
                packed: false,
                install: None,
                profile: scenarios::Profile::Release,
                warm: std::env::var_os("OPENFORCE_SCENARIOS_WARM").is_some_and(|v| v == "1"),
                no_quiet,
            },
        );
        if code != 0 {
            println!("[gate] FAIL at the determinism check (scenarios --twice)");
            return code;
        }
    }
    // The install path: the same window against an install of `.ofpak` archives only (the setup's
    // own layout, `target/packed-install`), with no unpacked corpus, so the art, sound and video
    // readers take the path a player's install takes. Its set is the short install-path trio and
    // the scratch install is cached between gates; a machine without a dev install skips it.
    let code = scenarios::run(
        &rust_root(),
        scenarios::Options {
            only: None,
            input: "inject",
            jobs: None,
            twice: false,
            force: false,
            golden: scenarios::GoldenOptions::default(),
            review: false,
            changed: None,
            list: false,
            packed: true,
            install: None,
            profile: scenarios::Profile::Release,
            // The install-path set is its own kind of run: one process each (a scratch install
            // never shares a world, and the set is five scenarios).
            warm: false,
            no_quiet,
        },
    );
    if code != 0 {
        println!("[gate] FAIL at scenarios --packed");
        return code;
    }
    println!("{}", gate_ok_line(scenarios::corpus_present(&rust_root())));
    code
}

/// The determinism set as log lines of at most ~90 characters, so a `render` area's 200+ names
/// stay readable.
fn wrap_names(names: &[String]) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for name in names {
        if !line.is_empty() && line.len() + 2 + name.len() > 90 {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push_str(", ");
        }
        line.push_str(name);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// The shared (SF1) crates the SF2 packages build on or extend; their tests run in the SF2 gate
/// because SF2 work changes them (`sf-lua`'s Lua 5.0 dialect, `sf-io`'s ChunkFile v4). The seam
/// batch adds the seam crates here (their `--lib` tests only).
const SF2_SHARED_PACKAGES: &[&str] = &["sf-io", "sf-lua"];

/// Every workspace package whose directory under `crates/` or `apps/` starts with `sf2-`, and the
/// SF2 game window `openforce-sf2`, sorted.
fn sf2_packages(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for dir in ["crates", "apps"] {
        let Ok(entries) = std::fs::read_dir(root.join(dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if (name.starts_with("sf2-") || name == "openforce-sf2")
                && entry.path().join("Cargo.toml").is_file()
            {
                found.push(name);
            }
        }
    }
    found.sort();
    found
}

/// The fast SF2 gate (`PLAN-SPEEDUP` test policy until milestone M5): fmt over the tree, clippy
/// and tests of the SF2 packages plus `SF2_SHARED_PACKAGES`, the source scans (layers, clean
/// room, test targets, ...) and the KB check. The SF1 gate still runs whenever a batch touches
/// SF1 crates; this gate does not replace it.
fn gate_sf2() -> i32 {
    let root = rust_root();
    let mut packages = sf2_packages(&root);
    packages.extend(SF2_SHARED_PACKAGES.iter().map(|p| (*p).to_string()));
    println!(
        "[gate-sf2] root {}; {} package(s): {}",
        root.display(),
        packages.len(),
        packages.join(", ")
    );
    let scans = std::thread::spawn(|| {
        let mut lines = Vec::new();
        let ok = source_scans(&mut lines);
        (ok, lines)
    });
    let fmt_ok = fmt_check(&root);
    report("fmt", if fmt_ok { "ok" } else { "failed" }, fmt_ok);
    if !fmt_ok {
        println!("[gate-sf2] FAIL at `cargo fmt --check`");
        return 1;
    }
    let mut selection: Vec<&str> = Vec::new();
    for p in &packages {
        selection.push("-p");
        selection.push(p);
    }
    let mut clippy: Vec<&str> = vec!["clippy"];
    clippy.extend(&selection);
    clippy.extend(["--all-targets", "--", "-D", "warnings"]);
    let mut test: Vec<&str> = vec!["test"];
    test.extend(&selection);
    test.push("--no-fail-fast");
    // The SF2 knowledge base on disk (`docs/kb/sf2/*.jsonl`: four fields, one address once across
    // the namespace, every spec id a heading) is checked by xtask's own tests, not by `kb --check`.
    let kb_sf2: Vec<&str> = vec!["test", "-p", "xtask", "--bin", "xtask", "sf2"];
    for (name, args) in [("clippy", clippy), ("test", test), ("kb-sf2", kb_sf2)] {
        let ok = cargo(&args);
        report(name, if ok { "ok" } else { "failed" }, ok);
        if !ok {
            println!("[gate-sf2] FAIL at `cargo {}`", args.join(" "));
            return 1;
        }
    }
    let (mut ok, lines) = scans.join().unwrap_or_else(|_| {
        (
            false,
            vec!["[scans] FAIL a source scan panicked".to_string()],
        )
    });
    for line in lines {
        println!("{line}");
    }
    ok &= kb::check(&root);
    if ok {
        println!("[gate-sf2] OK (heavy tests, scenarios and the SF1 gate not run)");
        0
    } else {
        println!("[gate-sf2] FAIL");
        1
    }
}

/// The gate's final OK line: never a bare OK when the scenarios and goldens did not run.
fn gate_ok_line(corpus_present: bool) -> String {
    if corpus_present {
        "[gate] OK".to_string()
    } else {
        "[gate] OK (scenarios SKIPPED: no corpus)".to_string()
    }
}

fn corpus_json() -> serde_json::Value {
    let install = env_path("SPELLFORCE_INSTALL")
        .unwrap_or_else(|| tree_root().join("game_data").join("gamefiles_shard"));
    let corpus = env_path("SPELLFORCE_CORPUS")
        .unwrap_or_else(|| tree_root().join("game_data").join("unpacked"));
    sf_testkit::manifest::manifest_json(&install, &corpus)
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn corpus(require: bool, write: Option<&std::path::Path>) -> i32 {
    let json = corpus_json();
    let mut ok = true;
    if require {
        if let Err(e) = sf_testkit::manifest::require_present(&json) {
            println!("[corpus] FAIL {e}");
            ok = false;
        }
    }
    if let Some(path) = write {
        let text = serde_json::to_string_pretty(&json).unwrap_or_default();
        if std::fs::write(path, text).is_err() {
            println!("[corpus] FAIL could not write {}", path.display());
            ok = false;
        }
    }
    println!("{json}");
    i32::from(!ok)
}

/// Every gate must be **seen to fail** on seeded input before its pass is trusted.
fn self_test() -> i32 {
    let mut checks: Vec<(String, bool)> = Vec::new();

    // 1. Cleanroom: a planted decompiler-fingerprint line must be found; ordinary source passes.
    let planted = format!(
        "// {}004012ab\n",
        ['F', 'U', 'N', '_'].iter().collect::<String>()
    );
    checks.push((
        "cleanroom detects planted fingerprint".into(),
        cleanroom::line_violation(&planted).is_some(),
    ));
    checks.push((
        "evidence flags a hedged rule and a special-case literal".into(),
        evidence::hedge("// drafted until a trace names it").is_some()
            && evidence::special_case("if map.name == \"Liannon\" {"),
    ));
    // The determinism gate: a planted sine and a planted HashMap in a sim crate are found, the
    // same line with a waiver and exact arithmetic are not.
    checks.push((
        "determinism flags a planted sine and a planted HashMap".into(),
        determinism::scan_text("crates/sf-game/src/x.rs", "let y = a.sin();\n").len() == 1
            && determinism::scan_text("crates/sf-ai/src/x.rs", "let m: HashMap<u8, u8>;\n").len()
                == 1
            && determinism::scan_text(
                "crates/sf-game/src/x.rs",
                "// determinism: allow table built once\nlet y = a.sin();\n",
            )
            .is_empty()
            && determinism::scan_text("crates/sf-game/src/x.rs", "let y = (a * a).sqrt();\n")
                .is_empty(),
    ));
    checks.push((
        "cleanroom passes ordinary source".into(),
        cleanroom::line_violation("fn parse_u32(cursor: &mut Cursor) -> R<u32> { cursor.u32() }")
            .is_none(),
    ));

    // 2. Run directories: the shape that produced four defects must be found; the helper's own
    // spelling (a directory of its own under the working directory) must pass.
    let planted_rundir = [
        "    let run = ",
        "RunDir",
        "::new(",
        "ctx",
        ".cwd",
        ".clone()?;",
    ]
    .concat();
    checks.push((
        "rundirs detects a working-directory run root".into(),
        rundirs::line_violation_in("apps/sfkit/src/other.rs", &planted_rundir).is_some(),
    ));
    let allowed_rundir = [
        "    let run = ",
        "RunDir",
        "::new(",
        "ctx",
        ".cwd",
        ".join(\".openforce-runs\"))?;",
    ]
    .concat();
    checks.push((
        "rundirs passes a directory of its own".into(),
        rundirs::line_violation_in("apps/sfkit/src/other.rs", &allowed_rundir).is_none(),
    ));

    // 2b. Test targets: a planted `tests/*.rs` that neither `tests/main.rs` nor a `[[test]]`
    // declares is a test that never runs (`autotests = false` hides it); a declared one passes.
    let base = std::env::temp_dir().join(format!("sf-testtargets-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let pkg = base.join("crates").join("x");
    std::fs::create_dir_all(pkg.join("tests")).ok();
    std::fs::write(
        pkg.join("Cargo.toml"),
        "[package]\nname = \"x\"\nautotests = false\n\n\
         [[test]]\nname = \"all\"\npath = \"tests/main.rs\"\n",
    )
    .ok();
    std::fs::write(pkg.join("tests").join("orphan.rs"), "#[test]\nfn t() {}\n").ok();
    checks.push((
        "test targets detect a file that would not run".into(),
        testtargets::scan(&base)
            .iter()
            .any(|f| f.contains("orphan.rs") && f.contains("neither")),
    ));
    std::fs::write(
        pkg.join("tests").join("main.rs"),
        "#[path = \"orphan.rs\"]\nmod orphan;\n",
    )
    .ok();
    checks.push((
        "test targets pass a declared file".into(),
        testtargets::scan(&base).is_empty(),
    ));
    let _ = std::fs::remove_dir_all(&base);

    // 3. Assets: a planted `.pak` and an unregistered fixture must be found; a clean tree passes.
    let base = std::env::temp_dir().join(format!("sf-assets-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let fixtures = base.join("crates").join("x").join("fixtures");
    std::fs::create_dir_all(&fixtures).ok();
    std::fs::write(fixtures.join("sniff.pak"), b"nope").ok();
    std::fs::write(fixtures.join("unlisted.chunk"), b"ok").ok();
    checks.push((
        "assets detects planted violations".into(),
        assets::scan_path(&base).len() >= 2,
    ));
    let _ = std::fs::remove_dir_all(&base);
    let base2 = std::env::temp_dir().join(format!("sf-assets-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base2);
    std::fs::create_dir_all(base2.join("docs")).ok();
    std::fs::write(base2.join("docs").join("ASSETS.md"), "| p | k |\n").ok();
    // A gitignored run directory holds derived captures - a `.wav` there must NOT be a finding
    // (else any `audio.capture` would fail `ci`), while the same file outside it must be one.
    let run_dir = base2.join(".openforce-runs").join("x");
    std::fs::create_dir_all(&run_dir).ok();
    std::fs::write(run_dir.join("capture.wav"), b"RIFF").ok();
    checks.push((
        "assets passes a clean tree".into(),
        assets::scan_path(&base2).is_empty(),
    ));
    let planted = base2.join("crates").join("x");
    std::fs::create_dir_all(&planted).ok();
    std::fs::write(planted.join("leak.wav"), b"RIFF").ok();
    checks.push((
        "assets still refuses a capture outside a run directory".into(),
        !assets::scan_path(&base2).is_empty(),
    ));
    let _ = std::fs::remove_dir_all(&base2);

    // 4. Layers: an upward dependency must be rejected; a downward one accepted.
    let bad =
        "[package]\nname = \"sf-map\"\n\n[dependencies]\nsf-render = { path = \"../sf-render\" }\n";
    checks.push((
        "layers rejects upward dependency".into(),
        layers::check_manifest("sf-map", bad).is_err(),
    ));
    let good = "[package]\nname = \"sf-map\"\n\n[dependencies]\nsf-io = { path = \"../sf-io\" }\n";
    checks.push((
        "layers accepts downward dependency".into(),
        layers::check_manifest("sf-map", good).is_ok(),
    ));

    // 5. Golden captures: a single changed HUD pixel (or a single changed view pixel) must fail
    // the exact comparison; an identical capture must pass.
    let (reference, one_pixel, moved_view) = golden::seeded_pictures();
    let regions = golden::default_regions();
    let pixel_cmp = golden::compare(&reference, &one_pixel, &regions);
    checks.push((
        "golden detects a one-pixel HUD change".into(),
        pixel_cmp.is_ok_and(|c| {
            c.failed()
                && c.regions
                    .iter()
                    .any(|r| r.name == "command-bar" && r.bad == 1)
        }),
    ));
    checks.push((
        "golden detects a moved figure in the exact view".into(),
        golden::compare(&reference, &moved_view, &regions).is_ok_and(|c| c.failed()),
    ));
    checks.push((
        "golden passes an identical capture".into(),
        golden::compare(&reference, &reference, &regions).is_ok_and(|c| !c.failed()),
    ));

    // 6. Scenario determinism: same file, same hash; changed input, moved hash.
    let scenario = sf_testkit::scenario::Scenario {
        name: "probe".into(),
        seed: 7,
        steps: vec![sf_testkit::scenario::Step {
            id: "echo".into(),
            params: serde_json::json!({"value": "x"}),
        }],
    };
    let mut changed = scenario.clone();
    changed.seed = 8;
    let ha = sf_testkit::scenario::run(&scenario)
        .map(|r| r.replay_hash)
        .ok();
    let hb = sf_testkit::scenario::run(&scenario.clone())
        .map(|r| r.replay_hash)
        .ok();
    let hc = sf_testkit::scenario::run(&changed)
        .map(|r| r.replay_hash)
        .ok();
    checks.push((
        "replay hash deterministic and input-sensitive".into(),
        ha.is_some() && ha == hb && hc.is_some() && ha != hc,
    ));

    // 7. Knowledge base: the validator refuses a planted fingerprint, an unknown rule, and
    // accepts a well-formed entry.
    checks.extend(kb::self_test());

    for (name, ok) in &checks {
        println!("[self-test] {name}: {ok}");
    }
    let passed = checks.iter().filter(|(_, ok)| *ok).count();
    println!("[self-test] PASS {passed}/{}", checks.len());
    i32::from(passed != checks.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ci` formats per package; if the package list stops resolving, fmt silently falls back to
    /// `--all`, which overflows the Windows command line on this tree. Guard the list itself.
    #[test]
    fn workspace_package_list_resolves_and_names_xtask() {
        let names = workspace_package_names(&rust_root()).expect("cargo metadata resolves");
        assert!(
            names.iter().any(|n| n == "xtask"),
            "xtask missing: {names:?}"
        );
        assert!(
            names.iter().any(|n| n == "sf-core"),
            "sf-core missing: {names:?}"
        );
    }

    #[test]
    fn layer_map_rejects_self_dependency() {
        let toml =
            "[package]\nname = \"sf-io\"\n\n[dependencies]\nsf-core = { path = \"../sf-core\" }\n";
        assert!(layers::check_manifest("sf-io", toml).is_ok());
        let bad =
            "[package]\nname = \"sf-io\"\n\n[dependencies]\nsf-map = { path = \"../sf-map\" }\n";
        assert!(layers::check_manifest("sf-io", bad).is_err());
    }

    #[test]
    fn cleanroom_rejects_planted_and_accepts_clean() {
        let planted = format!(
            "// {}004012ab",
            ['F', 'U', 'N', '_'].iter().collect::<String>()
        );
        assert!(cleanroom::line_violation(&planted).is_some());
        assert!(cleanroom::line_violation("fn f(x: u32) -> u32 { x + 1 }").is_none());
    }

    #[test]
    fn editor_style_rejects_a_planted_literal_and_accepts_a_token() {
        assert!(editor_style::line_violation("Color32::from_rgb(1, 2, 3)").is_some());
        assert!(editor_style::line_violation("theme.error").is_none());
    }

    #[test]
    fn the_gate_never_says_a_bare_ok_without_a_corpus() {
        assert_eq!(gate_ok_line(true), "[gate] OK");
        assert_eq!(
            gate_ok_line(false),
            "[gate] OK (scenarios SKIPPED: no corpus)"
        );
    }
}

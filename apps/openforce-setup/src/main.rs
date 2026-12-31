// SPDX-License-Identifier: GPL-3.0-or-later
//! The OpenForce setup programme: installs a complete, self-contained copy of the player's
//! SpellForce Platinum game in the install location, with the converted game folder OpenForce
//! reads (`docs/DECISIONS.md` D15, `docs/spec/ASSETS-02-CURATED.md`).
//!
//! One window (egui over wgpu, like `apps/editor`):
//!
//! * **Installation**: the original game (preset to the registry's install, with a Reset back to
//!   it) and the install location (preset to the folder this programme is in);
//! * **Convert**: the textures (convert, upscale, a texture pack), the HD models (with a model
//!   pack), the videos, the audio (with a music pack);
//! * Install / Stop, one overall bar weighted by each stage's measured cost with the estimated
//!   time left, a bar per stage, and a log. The HD source upscale reports its work in input
//!   megapixels and the bar's time left follows the rate the running stage reaches
//!   (`crate::timing`); the stop flag reaches it between its batches.
//!
//! The conversions are the same library the command line's `assets.convert`, `assets.hdmesh`
//! and `assets.audio` run (`crate::job`). A run writes `<gamedata>/openforce-setup.json`
//! (`crate::manifest`) and `<location>/openforce-setup-timings.json` (`crate::timing`).
//!
//! The programme is a GUI exe in every build (no console window, the owner's rule of 11-08); a
//! command-line run borrows the console it was started from (`crate::platform`).
//!
//! Nothing in the original installation is written: the paks and the database are opened
//! read-only, and the outputs go to the install location.

#![windows_subsystem = "windows"]

mod app;
mod audio_extra;
mod browser;
mod cli;
mod copy;
mod hdassets;
mod hrtpack;
mod icons;
mod included;
mod job;
mod launcher;
mod manifest;
mod missing;
mod modconv;
mod modinfo;
mod modpack;
mod mods;
mod pack;
mod packs;
mod platform;
mod queue;
mod repo;
mod resources_stage;
mod sources;
mod speech;
mod steampacks;
mod timing;
mod tools;
mod update;
mod window;
mod workshop;

/// The exe resources' builder has no crate of its own: the three `build.rs` files include it by
/// path, and this inclusion exists so its tests (the VERSIONINFO block, `SETUP-01-18-7`) run in
/// this package's test harness.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../../assets/icon/embed_icon.rs"]
mod embed_icon;

use std::process::ExitCode;

fn apply_pending_and_exit(options: &cli::Options) -> ExitCode {
    let location = options
        .location
        .clone()
        .or_else(sf_install::exe_dir)
        .map(|dir| launcher::home(&dir))
        .unwrap_or_default();
    if let Some(pid) = options.wait_pid {
        if let Err(e) = update::wait_until_quiet(
            Some(pid),
            &location,
            std::time::Duration::from_secs(24 * 60 * 60),
        ) {
            eprintln!("update not applied: {e}");
            return ExitCode::FAILURE;
        }
    }
    let updates = options.updates.clone().unwrap_or_else(|| location.clone());
    let last = std::cell::Cell::new(0u64);
    match update::apply_pending_in(&update::UreqHttp, &location, &updates, &|done, total| {
        // One line every 16 MiB (and the last), so a helper's log stays readable.
        if done == total || done.saturating_sub(last.get()) >= 16 << 20 {
            last.set(done);
            eprintln!("update: {done} of {total} bytes");
        }
    }) {
        Ok(update::Apply::Applied(done)) => {
            println!("updated: {}", done.programs.join(", "));
            ExitCode::SUCCESS
        }
        Ok(update::Apply::Nothing) => {
            println!("no pending update");
            ExitCode::SUCCESS
        }
        Ok(update::Apply::AutomaticOff) => {
            println!(
                "automatic program updates are off; the pending update waits for the launcher"
            );
            ExitCode::SUCCESS
        }
        Ok(update::Apply::Busy) => {
            println!("another updater is running; the pending update is left alone");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("update not applied: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The OpenForce folder this run works on: `--location`, else the folder the setup is in.
fn openforce_dir(options: &cli::Options) -> Option<std::path::PathBuf> {
    let location = options
        .location
        .clone()
        .or_else(|| sf_install::default_location(sf_install::exe_dir().as_deref()))?;
    Some(sf_install::programs_dir(&launcher::home(&location)))
}

fn finish_move(options: &cli::Options) -> std::io::Result<()> {
    for dir in [sf_install::exe_dir(), openforce_dir(options)]
        .into_iter()
        .flatten()
    {
        sf_install::finish_move(&dir)?;
    }
    Ok(())
}

/// An install of the older layout moves into its game folder when the setup opens
/// (`SETUP-01-25`): a few renames, never while the game or the editor of that folder runs. It
/// plays on as it is when the move is not possible, and the next start tries again.
fn move_older_install(mut options: cli::Options) -> cli::Options {
    let shown = options.capture.is_some() || options.capture_dir.is_some();
    let Some(dir) = openforce_dir(&options).filter(|dir| sf_install::needs_move(dir)) else {
        return options;
    };
    if options.dry_run || shown || !update::running_from(&dir).is_empty() {
        return options;
    }
    options.moved = Some(match sf_install::move_into_game_folder(&dir) {
        Ok(names) => format!(
            "moved {} entries of SpellForce 1 into {}",
            names.len(),
            dir.join(sf_install::GAME_FOLDER).display()
        ),
        Err(e) => format!(
            "SpellForce 1's files could not be moved into {} and stay where they are: {e}",
            dir.join(sf_install::GAME_FOLDER).display()
        ),
    });
    options
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let options = match cli::Options::parse(&argv) {
        Ok(options) => options,
        Err(text) => {
            platform::attach_parent_console();
            eprintln!("openforce-setup: {text}\n\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
    if options.console() {
        platform::attach_parent_console();
    }
    if options.help {
        println!("{}", cli::USAGE);
        return ExitCode::SUCCESS;
    }
    // A move into the game folder that was cut off is finished before anything looks for a file.
    if !options.dry_run {
        if let Err(e) = finish_move(&options) {
            eprintln!("openforce-setup: the move into the game folder is not finished: {e}");
        }
    }
    if options.check_update {
        // A read-only GET of the latest release: log what was parsed, download nothing.
        let installed = env!("CARGO_PKG_VERSION");
        let feed = update::feed(options.feed.as_deref());
        match update::check(&update::UreqHttp, &feed, installed) {
            Ok(update::Check::Available(r)) => {
                eprintln!(
                    "latest release {} (installed {installed}): newer; zip asset {:?}, sums asset {}",
                    r.tag,
                    r.zip_asset().map(|a| a.name.as_str()),
                    r.sums_asset().is_some()
                );
            }
            Ok(update::Check::UpToDate { latest }) => {
                eprintln!("latest release {latest} (installed {installed}): up to date");
            }
            Err(e) => {
                eprintln!("update check failed: {e}");
                std::process::exit(1);
            }
        }
        return ExitCode::SUCCESS;
    }
    if options.check_pending {
        // The game's background check: the same GET, and the marker under the game folder when
        // the release is newer. Network errors are a quiet exit (the game never waits for it).
        // `--location` is the install (the programmes, the 12 h record); `--updates` is the game
        // folder the marker waits in when it is another one (SETUP-01-18-2).
        let location = options
            .location
            .clone()
            .or_else(sf_install::exe_dir)
            .map(|dir| launcher::home(&dir))
            .unwrap_or_default();
        let updates = options.updates.clone().unwrap_or_else(|| location.clone());
        // A program update replaces the programs only: the extra recordings the new setup carries
        // reach the game folder here, before the network is asked (heard from the next start).
        match audio_extra::refresh(&updates) {
            Ok(Some(line)) => eprintln!("{line}"),
            Ok(None) => {}
            Err(e) => eprintln!("extra recordings not written: {e}"),
        }
        let installed = env!("CARGO_PKG_VERSION");
        let feed = update::feed(options.feed.as_deref());
        let now = sf_install::unix_now();
        match update::check_pending(
            &update::UreqHttp,
            &feed,
            &updates,
            &location,
            installed,
            now,
        ) {
            Ok(update::Check::Available(r)) => eprintln!(
                "latest release {} (installed {installed}): pending update written to {}",
                r.tag,
                sf_install::pending_path(&updates).display()
            ),
            Ok(update::Check::UpToDate { latest }) => {
                eprintln!("latest release {latest} (installed {installed}): up to date")
            }
            Err(e) => {
                eprintln!("update check failed: {e}");
                std::process::exit(1);
            }
        }
        return ExitCode::SUCCESS;
    }
    if options.apply_pending {
        // The detached helper: wait for the game (and every program of the install), then apply.
        return apply_pending_and_exit(&options);
    }
    if options.plan_only {
        // The handover roundtrip test's headless path: the same plan code the page runs,
        // printed and closed.
        let location = options
            .location
            .clone()
            .or_else(sf_install::exe_dir)
            .map(|dir| launcher::home(&dir))
            .unwrap_or_default();
        let Some(path) = &options.mods_handover else {
            eprintln!("openforce-setup: --plan-only needs --mods-handover PATH");
            return ExitCode::from(2);
        };
        return match repo::handover::print_plan(&location, path) {
            Ok(lines) => {
                for line in lines {
                    println!("{line}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("openforce-setup: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if options.apply_mods {
        // The Restart now helper: wait for the game, recover, apply the stored plan and start
        // the game again (into the join when a handover asked for one).
        let location = options
            .location
            .clone()
            .or_else(sf_install::exe_dir)
            .map(|dir| launcher::home(&dir))
            .unwrap_or_default();
        let join = repo::handover::return_address(&location);
        return match repo::apply::wait_then_apply(
            &location,
            options.wait_pid,
            std::time::Duration::from_secs(24 * 60 * 60),
        ) {
            Ok(line) => {
                println!("{line}");
                match repo::apply::relaunch(&location, join.as_deref()) {
                    Ok(started) => println!("{started}"),
                    Err(e) => eprintln!("{e}"),
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("mod changes not applied: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if options.list {
        app::list_installs();
        return ExitCode::SUCCESS;
    }
    if options.list_speech {
        app::list_speech(&options);
        return ExitCode::SUCCESS;
    }
    if options.pack_info {
        app::print_pack_info(&options);
        return ExitCode::SUCCESS;
    }
    if let Some(pack) = &options.pack_stamp {
        return match app::write_pack_stamp(pack, &options) {
            Ok(path) => {
                println!("wrote {}", path.display());
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("openforce-setup: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if let Some(pack) = &options.pack_split {
        return match app::split_pack(pack) {
            Ok(parts) => {
                for part in parts {
                    println!("wrote {}", part.display());
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("openforce-setup: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if options.repair_hd.is_some() || !options.repair_hd_list.is_empty() {
        return match app::repair_hd(&options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("openforce-setup: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if !options.remove_patch.is_empty() {
        // The install to remove from: `--location`, else the folder the setup is in (the same
        // rule the pack stage uses).
        let location = options
            .location
            .clone()
            .or_else(|| sf_install::default_location(sf_install::exe_dir().as_deref()))
            .map(|dir| launcher::home(&dir))
            .unwrap_or_default();
        for id in &options.remove_patch {
            for line in pack::remove_patch(&location, id) {
                println!("{line}");
            }
        }
        return ExitCode::SUCCESS;
    }
    if !options.remove_speech.is_empty() {
        return match app::remove_speech_languages(&options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("openforce-setup: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let options = if options.inspect.is_some() {
        options
    } else {
        move_older_install(options)
    };
    let result = if let Some(path) = &options.inspect {
        app::inspect_pack(path)
    } else if options.run {
        app::run_headless(&options)
    } else {
        window::run(options)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("openforce-setup: {e}");
            ExitCode::FAILURE
        }
    }
}

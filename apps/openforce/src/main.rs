// SPDX-License-Identifier: GPL-3.0-or-later
//! The game binary: the windowed front and the P-axis review-sheet instrument.
//!
//! The windowed front opens a window and runs the **same** sim and the **same** render path as
//! the offscreen captures; `--frames N` bounds the run and writes the last frame through the
//! same capture contract, so a test can assert the windowed path produced a frame with the right
//! metadata (`docs/ARCHITECTURE.md` section 5, `docs/AGENT_SURFACE.md` §3). `--headless` runs the bounded
//! path with no window at all.
//!
//! This build is still far from the M8 game shell: there is no menu, no session and no claim
//! beyond the bounded front and the sheet instrument. `Rust/docs/HANDOVER.md` is the status.

// The scenario snapshot is one deeply nested `json!` literal; the default macro expansion limit
// is too low for the RTS/NPC part of it.
#![recursion_limit = "512"]
// A release exe on Windows is a GUI program: a double-click opens no console window. The output
// goes to the game log (`gamelog.rs`); started from a terminal the exe attaches to it, and
// `--console` opens a console window when there is none (FEATURE-001). Debug and test builds keep
// the console subsystem, as the harnesses always had it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod aiwalk;
#[cfg(feature = "alloc-count")]
mod alloc_count;
mod anim_probe;
mod args;
mod console;
mod crash;
mod cutscene;
mod effects_view;
mod feedback;
mod gamelog;
mod ingame;
mod install;
mod intro;
mod ledger;
mod looting;
#[cfg(feature = "mem-count")]
mod mem_probe;
#[cfg(feature = "mem-count")]
#[global_allocator]
static MEMORY: mem_probe::Counting = mem_probe::Counting;
mod pending;
mod perf_probe;
#[cfg(feature = "alloc-count")]
#[global_allocator]
static ALLOCATOR: alloc_count::Counting = alloc_count::Counting;
mod play;
mod process_memory;
mod run;
mod rundir;
mod saves;
mod scenario;
mod sheet;
mod shell;
#[cfg(test)]
mod test_locks;

use args::Args;
use sf_render::{err, ErrorKind, R};

fn main() {
    let argv_all: Vec<String> = std::env::args().skip(1).collect();
    // A GUI-subsystem exe has no console of its own: use the terminal it was started from, or
    // open one for `--console`, before anything prints.
    gamelog::attach_console(&argv_all);
    // A move into the game folder that was cut off is finished before anything looks for a file.
    if let Some(Err(e)) = sf_install::exe_dir().map(|dir| sf_install::finish_move(&dir)) {
        eprintln!("spellforce: the move into the game folder is not finished: {e}");
    }
    // The game log (FEATURE-001) and its crash handling (FEATURE-002) for a normal run, or for
    // any run told where to log; the harness runs keep their own ledger (`ledger.rs`).
    let env_log_dir = std::env::var_os(sf_install::LOG_DIR_ENV).map(std::path::PathBuf::from);
    let mode = gamelog::mode_for(&argv_all, env_log_dir.as_deref());
    gamelog::start(&mode, &argv_all);
    #[cfg(feature = "mem-count")]
    mem_probe::start();
    if mode != gamelog::Mode::Off {
        crash::install_hook();
    }
    // gpumem-r60: out of memory / device lost end the run with a clear line and exit 87 / 88.
    sf_render::gpu::exit_on_device_errors();
    // The thread that holds the game (ROBUST-01-04): a device error on another thread asks it for
    // an emergency save before the process ends (crash.rs).
    crash::set_main_thread();
    // A native fault (G1-NEW-2) leaves its code and address instead of a silent end.
    crash::install_native_fault_trace();
    // The session's error ledger hears of a device error before the process ends, then the log
    // and (for a player) the message box.
    sf_render::gpu::set_device_error_hook(|text, code| {
        ledger::gpu_error(text);
        crash::device_error(text, code)
    });
    // face2-ingame (FACE-02-20): the model loader asks the game for head assets from the start.
    play::install_face_heads();
    if let Err(e) = dispatch() {
        // A tooling binary may have a top-level catch; the game may not (`AGENTS.md`, rule "No panics on input").
        eprintln!("openforce: {e}");
        crash::startup_error(&e.to_string());
        gamelog::finish();
        std::process::exit(1);
    }
    gamelog::finish();
}

/// The game itself (the shell) needs an installation: say what to do when there is none.
fn game_run(args: &Args) -> R<()> {
    install::require(
        args.value("install"),
        args.value("config").map(std::path::Path::new),
    )?;
    shell::run(args)
}

fn dispatch() -> R<()> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|a| a == "--version") {
        println!(
            "openforce {} ({})",
            env!("CARGO_PKG_VERSION"),
            env!("OPENFORCE_GIT")
        );
        return Ok(());
    }
    if argv.is_empty() {
        // A Flatpak or macOS first start with nothing converted opens the setup instead.
        if install::lead_to_setup() {
            return Ok(());
        }
        return game_run(&Args::default());
    }
    let args = Args::parse(&argv)?;
    if args.flag("devtweak") {
        play::set_devtweak(true);
    }
    if args.flag("help") {
        print_help();
        return Ok(());
    }
    match args.command.as_deref() {
        Some("sheet") => sheet::run(&args),
        Some("play") => play::run(&args),
        Some("run") => game_run(&args),
        // `--start-map FILE` starts the full game on that map at once (the editor's Play), so it
        // is never the bounded capture path, even with `--max-frames`.
        None if args.value("start-map").is_some() => game_run(&args),
        // `--freegame STEM` starts the game's own free game (EDT-04's try-on-a-map, the editor's
        // launch), so it is never the bounded capture path, even with `--max-frames`.
        None if args.value("freegame").is_some() => game_run(&args),
        // `--map FILE` alone opens the live view; any bounded-run option keeps the capture path.
        None if args.value("map").is_some() && !play::bounded_requested(&args) => play::run(&args),
        // Only game options (no capture options): the game itself.
        None if !play::bounded_requested(&args) => game_run(&args),
        None => run::run_front(&args),
        Some(other) => Err(err(
            ErrorKind::Schema,
            format!("unknown command '{other}'; known commands: run, play, sheet"),
        )),
    }
}

fn print_help() {
    println!(
        "openforce {version}\n\
         \n\
         A bounded windowed front over the same sim and render path as the offscreen captures.\n\
         \n\
         USAGE:\n\
         \x20 openforce [OPTIONS]\n\
         \x20 openforce play --map FILE.map [PLAY OPTIONS]   (also: openforce --map FILE.map)\n\
         \x20 openforce sheet <render|assemble|template> [OPTIONS]\n\
         \n\
         GAME OPTIONS (the game itself: `openforce` or `openforce run`):\n\
         \x20 --install DIR           the install (a folder with pak/); default: beside the exe, the\n\
         \x20                         settings file's Game.Install, the registry, Steam, GOG/retail folders\n\
         \x20 --fullscreen            open borderless-fullscreen whatever the settings' window row says\n\
         \x20 --no-cloak              no cloaked map change at a portal (CAMPAIGN-01-20)\n\
         \x20 --console               show the log lines in a console window (a release exe has none;\n\
         \x20                         started from a terminal it prints there without this)\n\
         \x20 --log-dir DIR           write the game log and crash files into DIR (default: the\n\
         \x20                         per-user OpenForce\\logs folder; OPENFORCE_LOG_DIR does the same)\n\
         \x20 --freegame STEM         start the free game on that map at once (the editor's try-on-\n\
         \x20                         a-skirmish-map launch): no menu, no pre-game step, the\n\
         \x20                         ready-made hero\n\
         \x20 --start-map FILE         start the full game on that map at once (the editor's Play):\n\
         \x20                         no menu, the map's scripts, HUD and in-game menu; the default\n\
         \x20                         avatar, or the free game's hero for a map/lanfreegame map\n\
         \n\
         PLAY OPTIONS (live view: WASD/arrows scroll, wheel or PgUp/PgDn zoom, Q/E or middle drag\n\
         \x20 rotate, Space centres on the hero, left click sends the hero running, Esc quits):\n\
         \x20 --install DIR           the install (pak/, data/); default: found beside the exe,\n\
         \x20                         in the settings file, in the registry or in a Steam library\n\
         \x20 --hero X,Y              spawn the hero at a cell (default: owner-1 unit-0 figure, else map centre)\n\
         \x20 --figure N              control figure N instead\n\
         \x20 --walk X,Y              order the hero to run there at start\n\
         \x20 --no-border-scroll      switch edge scrolling off\n\
         \x20 --max-frames N          close after N frames\n\
         \x20 --headless --steps N    one offscreen frame (play.png in the run dir) after N ticks\n\
         \n\
         RUN OPTIONS:\n\
         \x20 --headless              run the bounded path with no window\n\
         \x20 --frames N              frames to render (default 60)\n\
         \x20 --steps N               game ticks to step before rendering (default 0)\n\
         \x20 --map PATH              a .map to build the world from\n\
         \x20 --object-mesh PATH      a .msb/.msh drawn at each entity's cell\n\
         \x20 --object-texture PATH   a texture applied to every object material\n\
         \x20 --figure-mesh PATH      a figure's .msb\n\
         \x20 --figure-skin PATH      the figure's .bsi\n\
         \x20 --figure-skeleton PATH  the figure's .bor\n\
         \x20 --figure-animation PATH the figure's .bob\n\
         \x20 --figure-texture PATH   a texture applied to every figure material\n\
         \x20 --terrain-texture PATH  a texture for the terrain\n\
         \x20 --texture-root PATH     the tree a material's texture name resolves under\n\
         \x20 --placeholder           draw a placeholder cube for entities with no mesh\n\
         \x20 --tick N                the tick the figures animate at (default: the world's tick)\n\
         \x20 --width N --height N    the capture resolution (default 640x480)\n\
         \x20 --title TEXT            the window title\n\
         \x20 --run-dir DIR           a run directory relative to the working directory\n\
         \x20 --out FILE              the image path under the run directory (default frame.png)\n\
         \x20 --metadata FILE         the sidecar path under the run directory\n\
         \x20 --scenario NAME|FILE    play a scenario in the window (apps/openforce/scenarios)\n\
         \x20 --input inject|os       how the script's clicks and keys reach the window\n\
         \x20 --realtime              run the scenario on the wall clock (default: the fixed clock,\n\
         \x20                         one sim tick per frame and waits counted in ticks)\n\
         \n\
         SHEET OPTIONS:\n\
         \x20 --spec FILE             the review sheet spec (openforce.review.sheet.v1)\n\
         \x20 --dir DIR               the sheet directory (render: output; assemble: input)\n\
         \x20 --run-dir DIR           the run root for a sheet with no --dir\n\
         \n\
         \x20 --help, --version",
        version = env!("CARGO_PKG_VERSION")
    );
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The OpenForce editor: the shell of the modding suite (`docs/EDITOR-PLAN.md` M-E0).
//!
//! One window, the complete navigation (every section the plan lists), the project file
//! (`.sfedit`), a status bar and a File menu. The
//! editors themselves fill the main area in later milestones; this binary owns the frame they
//! fill.
//!
//! The window is a `winit` window with a `wgpu` surface, set up the way the renderer's windowed
//! front sets its own up (`sf-render::window`): the instance, the surface configuration, the
//! present mode and the resize path are the same, so the editor and the game cannot disagree on
//! how a window is opened. The panels are drawn by `egui` through `egui-wgpu`.

// The tests exercise paths they know are valid (a sample project round-trips); the shipped code
// keeps the workspace's no-panic lints.
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]
// A release editor on Windows is a GUI program: a double-click opens no console window. What it
// prints goes to its log file (`editorlog.rs`); debug and test builds keep the console.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
// The heavy loads off the UI thread (EDAUD-46): a Job runs on its own thread, the status bar
// names it with its progress, and its Cancel abandons the result.
mod background;
// The Assets hub (UX-20): browse the project's and the game's pictures, sounds, models and
// videos as tiles, import by drag and drop, and the UI skins and layouts tools.
mod assets;
// The campaign editor (M-E5): chain, quests, dialogs; the Campaign tab calls `campaign::show`.
mod campaign;
// The one catalogue of buildings, units, objects, items and spells (`catalog`): the icon grid,
// the category filter and the search the right bar and the Data tab share (M-E3, r55).
mod catalog;
// The cinematic editor (M-E6): a map's cutscenes as a timeline; the Cinematics tab calls
// `cinematic::show`.
mod cinematic;
mod dbedit;
// One faction model, completeness registry and new-faction command (UX-10).
mod faction;
mod hub;
mod import;
// The maps a mod folder holds, for the map picker: its own (`maps/`) and the game maps it
// overrides (`map/`).
mod modmaps;
// The sound and video window (editav12): every sound the editor lists and the movies of
// `videos.ofpak`, played through the game's audio stack and decoders.
mod media;
// "Export for the original SpellForce" and its check (`sf_mod::original`).
mod original;
// Where the game files are (`crate::install`): the game's own install search, curated-folder
// pointer and base mount (`base.ofpak`, the folder packs and the patches), so every reader works
// on a 0.1.6 archive-only install as it does on the original tree.
mod install;
// The guard against shipped game text (GAMEDATA-UNDEAD): the test-only scan of every tracked
// file against the install's Lua sources' string literals.
#[cfg(test)]
mod shipped_guard;
// The Lua data writer (M-E3/M-E4): a table's values, a text patch that changes only the edited
// row or field, and the two mod files it writes (a mesh name, a spell cue).
mod luadata;
// Packaging and publishing (M-E9, r54): check, export a `.zip`, install one (Mod settings).
mod package;
// The particle editor (M-E4, r55): an effect's object tree, its tracks and a live 3-D preview,
// saved back as the Lua the effect library loads. The Particles tab calls `particles::show`.
mod particles;
// The one "map of a platform" rule (table 2052's last row, `CAMPAIGN-01-03`, CUTSCENE-01-21):
// the campaign's map paths and the cutscene player's map both come from here.
mod platform;
// Placing buildings, units, objects, monuments, portals and start points (M-E1, r55): the map's
// placement records, the right bar's palettes and the left bar's instance details. The allow covers
// the lane's own demo and test helpers, which the shell does not call.
#[allow(dead_code)]
mod place;
// The unit/equipment preview (`dbedit::view` places it beside the fields).
mod preview;
mod project;
// The save-game quest editor (M-E5, r53): the quest book a save carries; the Campaign tab shows
// it above the campaign editor.
mod savegame;
// The script editor's code view is wired into `app.rs` (the Scripts tab); the block view (M-E7)
// and some helpers are still unreached, so the module keeps the allow.
#[allow(dead_code)]
mod script;
mod sections;
mod shell;
// One Save (UX-07): the edits that wait for it, held per project folder.
mod staged;
// The spell editor (M-E4, UX-16): spell lines by school, one row per level, effect cues with a
// live preview and the link into Effects. The Spells rail item shows it; the Data tab's Spells
// chip keeps it as an alias.
mod spells;
// The map editor (M-E1). The shell draws its panel-free parts (`viewport`, the tool strip, the
// floating minimap) itself; the pre-split panel went with the old window.
mod terrain;
// UI skins (M-E8): the game's own UI art by screen, previewed and replaced into the mod. The lead
// wires `uiskin::skins_panel` under Mod settings; the accessors beside it serve the tests until
// then.
#[allow(dead_code)]
mod uilayout;
mod uiskin;
// The shell's own chrome (M-E0 r55): the one style, the title bar and rail, the dock, the side
// bars, the undo journal and the temporary slots the Map and Data tabs fill until
// e-mapview/e-place/e-data merge.
mod ui;
// The editor's log file: everything it prints (and every panic) in `editor.log`, in the folder
// the game writes its logs to. A release editor is a GUI program with no console.
mod editorlog;

use std::process::ExitCode;

fn main() -> ExitCode {
    // A move into the game folder that was cut off is finished before anything looks for a file.
    let moved = sf_install::exe_dir().map(|dir| sf_install::finish_move(&dir));
    // The log and its tee first: every line after this one (the start-up errors too) reaches it.
    editorlog::start();
    if let Some(Err(e)) = moved {
        eprintln!("editor: the move into the game folder is not finished: {e}");
    }
    // gpumem-r60: out of memory / device lost end the run with a clear line and exit 87 / 88.
    sf_render::gpu::exit_on_device_errors();
    let code = match shell::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("editor: {e}");
            ExitCode::FAILURE
        }
    };
    // Give the output back and let the log's readers write what is left.
    editorlog::finish();
    code
}

/// The unit tests create GPU devices on many threads at once, and the Vulkan validation layer of
/// SDK 1.4.357 dies in the allocator it bundles while a thread makes its first Vulkan call
/// (`_mi_subproc` reads a null thread heap; see `sf_render::gpu::set_driver_validation`).
/// The layer is a driver debugging aid, so the test binary turns it off once, before the test
/// harness starts any thread; wgpu's own validation stays on. A constructor runs while the
/// process is still single-threaded, so this is the one place a process-wide switch is safe.
#[cfg(all(test, windows))]
mod no_driver_validation {
    extern "C" fn off() {
        sf_render::gpu::set_driver_validation(false);
    }

    #[used]
    #[link_section = ".CRT$XCU"]
    static OFF: extern "C" fn() = off;
}

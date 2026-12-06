// SPDX-License-Identifier: GPL-3.0-or-later
//! The warm runner's reset: a snapshot of the freshly loaded world and what a warm process
//! restores before each of its scenarios (`docs/TESTING.md`, "Warm runner").
//!
//! A warm process boots once and loads the map once. Before each scenario of its share the sim is
//! the freshly loaded world again: the snapshot below is put back and the game is rebuilt around
//! it from the same scene (the map did not change, so nothing is read from disk).
//!
//! What a reset takes back, and why each part is in it:
//!
//! | taken back | why it is not the previous scenario's to keep |
//! |---|---|
//! | the whole world ([`sf_game::World`] copy) | figures, jobs, loot, RTS claims and goods, fog, scripts' writes, the weather scheduler and the RNG stream are all what a scenario changed |
//! | the script hosts' state | the map scripts' machines, variables and quests: a `setup flag` or a cutscene's outcome otherwise survives into the next run |
//! | the camera | a scenario pans, zooms and turns; the fresh load stands on the hero |
//! | the HUD and its windows (inventory, character window, dialog, menus) | a scenario opens and drags them; the fresh load shows none |
//! | the selection, the control groups and the spell bar | a scenario clicks figures and arms a spell; the fresh load selects the hero |
//! | the notices, the tooltip hover and the cursor | the fresh load shows none |
//! | the renderer's own per-frame clocks | the fog veil's fade, the weather's followed wind and the held sun/e, the effect pools and the scene's poses and debris (a reset rebuilds the render half of the game from the same scene) |
//! | the run's settings | a scenario `set`s speed, hour, weather and the rest: the reset restores the run's defaults from the process' own environment ([`super::defaults_env`]) |
//! | the driver's state | a new driver per scenario: counters, held buttons, the pointer, the `let`/`keep` values, the watch list |
//!
//! What it deliberately does **not** touch: the map's own files, the upload of the scene (the
//! GPU's textures are the same map's), the sound system's bank and the boot data. Those are the
//! load the process shares, and rebuilding them is what the warm runner saves.

/// A warm process' reset is building the game (`docs/TESTING.md`, "Warm runner").
///
/// Read once by the build that the reset starts ([`crate::shell::loading`]'s menu-prewarm join):
/// a build made for a warm process does not wait for the in-game menu's prewarm thread of the
/// game it replaces (12.6 s measured in the reset, and the dialog is not a scenario's subject).
static RESETTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Mark the build this reset is about to start.
pub(crate) fn begin_reset() {
    RESETTING.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Take the mark: `true` for the one build the reset started.
pub(crate) fn take_resetting() -> bool {
    RESETTING.swap(false, std::sync::atomic::Ordering::SeqCst)
}

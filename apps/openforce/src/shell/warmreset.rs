// SPDX-License-Identifier: GPL-3.0-or-later
//! The shell's half of the warm runner's reset (`docs/TESTING.md`, "Warm runner"): start the
//! game again inside the running process, exactly as a cold run starts it.
//!
//! A warm process boots once (process start, the adapter and device, the menu, the boot data)
//! and then plays its scenarios one after another. Before each one it builds the game the way
//! `cargo xtask scenarios`' cold path does - [`Shell::build_game`] with no save, over the run's
//! own options, then [`Shell::install_built`] - and only the parts that belong to the *process*
//! are shared: the boot data, the art source, the window and its device. The world, the scripts,
//! the HUD and the scene are built again, so a warm scenario starts from exactly the state a
//! fresh process' scenario starts from.
//!
//! What the reset does **not** redo, and why it is safe:
//!
//! | kept | why |
//! |---|---|
//! | the process, the window and its Vulkan device | the boot profile's 1.8 s (process, adapter, surface) |
//! | the boot data (`Catalogs`, the UI strings, the add-ons) | read once from the install, never changed by a scenario |
//! | the art source and the texture set the renderer holds | the same map's files; the renderer swaps the scene in place ([`Renderer`]'s `same_terrain`) |
//! | the pipelines | `wgpu` translates each material pipeline once per process (0.6-1.1 s at the first load) |
//!
//! What a reset takes back is whatever the previous scenario left: the world (built again from
//! the map), the script hosts (started again), the HUD and its windows, the camera, the selection
//! and the settings the scenario `set` (the run's defaults are re-applied from its own `set`
//! lines, [`crate::scenario::warm::DefaultsEnv`]).
//!
//! The snapshot the earlier draft kept (a copy of the freshly loaded world) was dropped: a copy
//! diverged from a cold start (the script host carries state outside its chunks, and a `Game`
//! whose world is replaced keeps per-tick state), so a warm scenario that started from it did not
//! match its cold run's ticks. Building the game again is the cold path itself.

use super::*;

impl Shell {
    /// Start the game again inside this process, as a cold run's start does: the run's map, its
    /// scripts, its HUD, from the options the run was started with (a warm scenario's own `set`
    /// lines are applied to them first by [`crate::scenario::warm_scenario`]'s caller).
    pub(crate) fn restart_warm_game(&mut self) -> R<()> {
        if self.boot.is_none() {
            return Err(err(ErrorKind::Schema, "the warm reset needs the boot data"));
        }
        // A scenario's `set map` or a portal left a different map: the reset is for the run's
        // start map (the scenarios that name one are cold).
        crate::scenario::warm::begin_reset();
        let built = self.build_game(None, super::loading::LoadNotice::None)?;
        let total = super::loading::clock_ms(&built.phases);
        self.note(format!(
            "warm reset: the map built again in {} phases, {:.0} ms",
            built.phases.len(),
            total
        ));
        self.install_game(built);
        // A cold start shows the loading screen until the map's scene is on the GPU, and the game
        // it then draws has its textures, its ground arrays and its light map. A reset that draws
        // before its hand-over lands draws the previous scenario's scene under the new game's HUD
        // (the fog veil covers it whole). Hold it where a cold start holds it: in Loading, so
        // `scene_uploaded` enters the game with the scene it built.
        if self.pending_scene.is_some() && self.async_load {
            self.phase = Phase::Loading;
            self.awaiting_scene = true;
            self.scene_handed_for_wait = false;
        }
        Ok(())
    }
}

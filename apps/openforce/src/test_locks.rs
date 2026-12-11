// SPDX-License-Identifier: GPL-3.0-or-later
//! Locks the unit tests of this binary share when they write process-wide state that a parallel
//! test asserts on (flake48). A test that only reads such state does not take them; a test that
//! sets a value and asserts on it does, and puts the value back before it lets go.
//!
//! What could be made per-thread is per-thread instead: the frame clock (`play::FRAME_TIME`), the
//! running game variant of the save check (`saves::tests::VariantForThisThread`), the ledger, the
//! scenario folder and the game-folder variable. These locks are for the renderer's switches
//! (`sf_render::quality`, `devtweak`, the dev menu's game speed), which live in other crates and
//! are read by the window and the scene builds.

use std::sync::{Mutex, MutexGuard, PoisonError};

static RENDER_SETTINGS: Mutex<()> = Mutex::new(());

/// The renderer's process-wide switches and the dev menu's game speed: the dev-menu tests, the
/// settings tests that apply a file's graphics rows, the normal-map force and a scenario run's
/// pins (`scenario::apply`) take turns under this lock. A failed holder does not lock the others
/// out (the poison is ignored).
pub(crate) fn render_settings() -> MutexGuard<'static, ()> {
    RENDER_SETTINGS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

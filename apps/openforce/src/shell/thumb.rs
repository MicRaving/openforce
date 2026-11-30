// SPDX-License-Identifier: GPL-3.0-or-later
//! The save screenshot (SAVE-01 `0x2F`: a 128 x 128 BGR frame of the screen), taken on demand.
//!
//! The frame is read back from the window only when the player is about to open a menu or write a
//! quicksave (a read-back waits for the GPU, so it is never done on a timer). The key that opens
//! the menu waits one frame: the frame drawn meanwhile is the view without the menu, it is read
//! back, and then the key is handled. A quicksave key does the same, so its save carries the
//! frame the player was looking at. Every later save (the dialog's, a hotkey's) uses that frame.

use super::{LiveEvent, LiveKey, Phase, Shell};

/// Frames a held key waits for the read-back's bytes before it is handled anyway.
const THUMB_WAIT_FRAMES: u8 = 8;

impl Shell {
    /// Hold back `event` one frame when it opens a menu or writes a quicksave over a plain
    /// in-game view, and ask for that frame. True when the event was kept.
    pub(super) fn defer_for_thumb(&mut self, event: LiveEvent, viewport: (u32, u32)) -> bool {
        if self.thumb_replaying
            || self.thumb_pending
            || self.thumb_deferred.is_some()
            || self.phase != Phase::InGame
        {
            return false;
        }
        let LiveEvent::Key { key, pressed: true } = event else {
            return false;
        };
        let Some(game) = self.game.as_deref() else {
            return false;
        };
        if game.menu_open() || game.in_cutscene() {
            return false;
        }
        let opens = match key {
            // Escape opens the game menu unless the game takes it (a spell put away, a dialog).
            LiveKey::Escape => !game.escape_is_mine(),
            // The keyboard's quick save and save window (INPUT-02-KEYS).
            LiveKey::F7 | LiveKey::F12 => true,
            _ => false,
        };
        if !opens {
            return false;
        }
        self.thumb_pending = true;
        self.thumb_deferred = Some((event, viewport));
        true
    }

    /// Handle the held key once its frame was drawn (and read back).
    pub(super) fn replay_deferred(&mut self) {
        // The HUD's "Menu" button (a click has no key to hold): the game only asked for the menu.
        // Ask for this frame's read-back; the menu opens when it has landed.
        if !self.thumb_menu
            && !self.thumb_pending
            && self.thumb_deferred.is_none()
            && self.phase == Phase::InGame
            && self.game.as_deref().is_some_and(|g| g.menu_requested())
        {
            self.thumb_menu = true;
            self.thumb_pending = true;
        }
        if self.thumb_pending {
            return;
        }
        // The window answers a frame or more after it was asked: a quicksave handled before the
        // bytes land would carry the old picture (or none). A window that never answers (no
        // read-back) is waited for a few frames only.
        if self.thumb_awaiting > 0 {
            self.thumb_awaiting -= 1;
            return;
        }
        if self.thumb_menu {
            self.thumb_menu = false;
            let view = self.last_viewport;
            if let Some(game) = self.game.as_deref_mut() {
                if game.menu_requested() {
                    game.open_menu_now(view);
                }
            }
        }
        if let Some((event, viewport)) = self.thumb_deferred.take() {
            self.thumb_replaying = true;
            self.handle_event(event, viewport);
            self.thumb_replaying = false;
        }
    }

    /// Whether the frame about to be shown is the one a held key waits for.
    pub(super) fn thumb_wanted(&mut self) -> bool {
        if self.phase != Phase::InGame && self.phase != Phase::SaveLoad {
            // A new game starts without the last game's picture.
            self.thumb = None;
        }
        let wanted = std::mem::take(&mut self.thumb_pending);
        if wanted {
            self.thumb_awaiting = THUMB_WAIT_FRAMES;
        }
        wanted
    }
}

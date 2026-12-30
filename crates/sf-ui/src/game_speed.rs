// SPDX-License-Identifier: GPL-3.0-or-later
//! The words of the player's game speed (ours, CORE-01-15); their other languages are in
//! `assets/own_text.json`.

/// The note and the message when the speed changes (the speed replaces the braces).
pub const LABEL: &str = "Game speed: {}";
/// Said once when a speed key is pressed in a network game.
pub const NETWORK: &str = "The game speed is fixed in a network game";

// SPDX-License-Identifier: GPL-3.0-or-later
//! The in-game chat line and the player list (NET-02).
//!
//! The engine's own chat is `CUiChat` (`0x009CD320` ctor, `0x009CD770` Init, INPUT-02-06): Enter
//! opens it in a network game (`CUiMain` slot-141 handler `0x009EEC20`, channel 2 "all" with no
//! Ctrl, channel 1 "team" with Ctrl), the typed line is sent on Enter, and the window keeps seven
//! speaker slots (`0x009CDD00`). Its player list is `CUiPlayerList` (`0x00A54C20`, refreshed by
//! `0x00A54E80`): one line per player - the name, the race icon, the faction, the ping and the
//! count - the local player's own row first, and `L` toggles the window (INPUT-02-06,
//! `0x009EFD50`).
//!
//! Ours carries the same two controls over the session's own chat datagrams (MP-01-13's `Chat`,
//! relayed by the host, `crate::play::mp::MpPlay`): Enter opens the line, Enter sends it, Escape
//! closes it; `L` shows the list. The engine's chat line is NET-01-20 (one string with a recipient
//! byte, `0x4B4`, `0xFF` = every player); the team channel (Ctrl+Enter, channel 1) is not carried:
//! the session's `Chat` has one channel, and a team line would need the host to know the seat
//! table's teams (recorded as an open point in `docs/spec/MP-01.md`). The player table the list
//! walks is NET-01-21. What is drawn is [`crate::ingame::GameUi`]'s: the chat's last lines above
//! the input field and the list's rows at the top left.

use super::*;

/// The most chat lines the HUD keeps (the engine's chat shows its last five; a few more are kept
/// for the probe and a re-draw).
pub(super) const CHAT_LINES: usize = 8;

impl Game {
    /// The chat's keystrokes (INPUT-02-06): while the field is open every typed character goes
    /// into the line and the game's shortcuts do not fire; Enter sends, Escape closes. Enter
    /// opens the field in a session only - a single game has no chat (the engine's handler
    /// leaves the key to the tutorial off the campaign, INPUT-02-06).
    /// `true` when the event was the chat's.
    pub(super) fn chat_event(&mut self, event: &LiveEvent) -> bool {
        if let Some(line) = self.chat_input.as_mut() {
            match event {
                LiveEvent::Text(c) => {
                    if !c.is_control() && line.chars().count() < sf_net::proto::MAX_TEXT {
                        line.push(*c);
                    }
                }
                LiveEvent::Key {
                    key: LiveKey::Backspace,
                    pressed: true,
                } => {
                    line.pop();
                }
                LiveEvent::Key {
                    key: LiveKey::Enter,
                    pressed: true,
                } => {
                    let Some(line) = self.chat_input.take() else {
                        return true;
                    };
                    let line = line.trim().to_string();
                    if let Some(session) = self.mp.as_mut() {
                        session.say(&line);
                    }
                }
                LiveEvent::Key {
                    key: LiveKey::Escape,
                    pressed: true,
                } => self.chat_input = None,
                LiveEvent::Focus(focused) if !focused => self.chat_input = None,
                // Everything else is the field's: no shortcut, no click, no camera key.
                _ => {}
            }
            return true;
        }
        if let LiveEvent::Key {
            key: LiveKey::Enter,
            pressed: true,
        } = event
        {
            if self.session
                && self.post_mortem.is_none()
                && !self.in_cutscene()
                && !self.menu_open()
            {
                self.chat_input = Some(String::new());
                return true;
            }
        }
        false
    }

    /// `L`: the multiplayer player list (INPUT-02-06, `0x009EFD50`; the key binding's
    /// `Action::TogglePlayerList`). A single game has none - the engine's handler is a no-op off
    /// a network game; ours says so, as it did before the list existed.
    pub(super) fn toggle_player_list(&mut self) {
        if self.session {
            self.player_list = !self.player_list;
        } else {
            self.notice("the player list is for multiplayer games");
        }
    }

    /// Whether the chat field is open (the probes and the HUD read it).
    pub fn chat_open(&self) -> bool {
        self.chat_input.is_some()
    }

    /// The line being typed, if the field is open.
    pub fn chat_line(&self) -> Option<&str> {
        self.chat_input.as_deref()
    }

    /// Whether the player list is shown.
    pub fn player_list_shown(&self) -> bool {
        self.player_list
    }

    /// Hand the session's chat and player list to the HUD: the last [`CHAT_LINES`] lines with
    /// the speaker's name, the open input line, and - while the list is shown - one row per
    /// player with its state.
    pub(super) fn feed_mp_hud(&mut self) {
        let Some(session) = self.mp.as_ref() else {
            return;
        };
        let names: std::collections::BTreeMap<u16, String> = session
            .roster()
            .into_iter()
            .map(|(owner, name, _)| (owner, name))
            .collect();
        let lines: Vec<String> = session
            .chat()
            .iter()
            .rev()
            .take(CHAT_LINES)
            .rev()
            .map(|(owner, text)| {
                let name = names
                    .get(owner)
                    .cloned()
                    .unwrap_or_else(|| format!("player {owner}"));
                format!("{name}: {text}")
            })
            .collect();
        let input = self.chat_input.clone();
        let list = self.player_list.then(|| {
            session
                .roster()
                .into_iter()
                .map(|(owner, name, silent)| {
                    // The engine's row carries " (x ms)" for a known ping (0x00A54E80); a peer
                    // the session no longer hears says so instead (MP-01-22's silence).
                    match silent {
                        Some(ms) if ms >= crate::play::mp::SLOW_NOTICE_MS => {
                            format!("{name} (no word for {} s)", ms / 1000)
                        }
                        _ => match session.rtt(owner) {
                            Some(ms) => format!("{name} ({ms} ms)"),
                            None => name,
                        },
                    }
                })
                .collect()
        });
        if let Some(ui) = self.ui.as_mut() {
            ui.set_chat(lines, input);
            ui.set_player_list(list);
        }
    }
}

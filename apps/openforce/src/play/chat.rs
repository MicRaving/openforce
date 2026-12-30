// SPDX-License-Identifier: GPL-3.0-or-later
//! The in-game chat line and the player list (NET-02).
//!
//! The engine's own chat is `CUiChat` (`0x009CD320` ctor, `0x009CD770` Init, INPUT-02-06): Enter
//! opens it in a network game (`CUiMain` slot-141 handler `0x009EEC20`, channel 2 "all" with no
//! Ctrl, channel 1 "team" with Ctrl), the typed line is sent on Enter, and the window keeps the
//! last seven lines, each for 15 s (`0x009CDD00`, `0x009CE340`; UI-01-221). Its player list is `CUiPlayerList` (`0x00A54C20`, refreshed by
//! `0x00A54E80`): a header and one line per player - the name in its alliance's colour,
//! "(Defeated)", the ping and a count, with no race icon (MP-01-31) - and `L` toggles
//! the window (INPUT-02-06, `0x009EFD50`).
//!
//! Ours carries the same two controls over the session's own chat datagrams (MP-01-13's `Chat`,
//! delivered by the host, `crate::play::mp::MpPlay`): Enter opens the line on the "All" channel,
//! Ctrl+Enter on the "Team" channel, the field shows which; Enter sends, Escape closes; `L` shows
//! the list. The line carries the engine's recipient byte (NET-01-20): 0xFF for all, else the
//! sender's alliance (MP-01-30). The player table the list walks is NET-01-21. What is drawn is [`crate::ingame::GameUi`]'s: the chat's last lines above
//! the input field and the list's rows at the top left.

use super::*;
use crate::play::mp::ChatChannel;

/// What the player list calls "Defeated" (the scan 0x009698B1, MP-01-31): the player's
/// owned-object list is empty - here no monument or bindstone is its own - and it owns no figure
/// that is neither dead nor reserved.
fn holds_nothing(world: &sf_game::World, owner: u16) -> bool {
    use sf_game::figure::figure_flags::{DEAD, RESERVED_ONLY};
    !world.rts.monuments.values().any(|m| m.owner == owner)
        && !world
            .figures()
            .any(|(_, f)| !f.is_free() && f.owner == owner && !f.has_flag(DEAD | RESERVED_ONLY))
}

/// The field's channel labels (0x009CEDD0): "All" and "Team".
const CHAT_ALL_LABEL: u16 = 0x1B27;
const CHAT_TEAM_LABEL: u16 = 0x19A6;

/// How long a chat line stays (0x009CE340: 0x3A98 ms since it came).
const CHAT_LINE_LIFE: Duration = Duration::from_millis(15_000);

/// The lines the chat window shows (UI-01-221): the last seven rows, a long message's rows each
/// one of them, with the moment each came.
#[derive(Debug, Default)]
pub(super) struct ChatLines {
    /// How many of the session's messages have been taken over.
    taken: usize,
    rows: std::collections::VecDeque<(String, Instant)>,
}

impl ChatLines {
    /// Take over the messages after the ones already shown (`message(i)` for `i < count`) and
    /// drop the rows whose time is up.
    fn update(&mut self, count: usize, now: Instant, message: impl Fn(usize) -> Option<String>) {
        for text in (self.taken.min(count)..count).filter_map(message) {
            for row in sf_ui::freegame::wrap(&text, sf_ui::hud::CHAT_CHARS) {
                self.rows.push_back((row, now));
            }
        }
        self.taken = count;
        while self.rows.len() > sf_ui::hud::CHAT_ROWS {
            self.rows.pop_front();
        }
        self.rows
            .retain(|(_, came)| now.saturating_duration_since(*came) < CHAT_LINE_LIFE);
    }

    fn shown(&self) -> Vec<String> {
        self.rows.iter().map(|(row, _)| row.clone()).collect()
    }
}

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
                    let channel = self.chat_channel;
                    if let Some(session) = self.mp.as_mut() {
                        session.say(&line, channel);
                    }
                }
                LiveEvent::Key {
                    key: LiveKey::Escape,
                    pressed: true,
                } => self.chat_input = None,
                LiveEvent::Focus(focused) if !focused => self.chat_input = None,
                // A release still lets go of what the game held: Ctrl+Enter opens the field
                // with Ctrl down, and a swallowed release would leave Ctrl stuck.
                LiveEvent::Key {
                    key,
                    pressed: false,
                } => self.held.set(*key, false),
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
            // The tutorial's box takes the key first: it is registered first (0x009E7550).
            if !self.menu_open() && self.dismiss_info_text() {
                return true;
            }
            if self.session
                && self.post_mortem.is_none()
                && !self.in_cutscene()
                && !self.menu_open()
            {
                // The modifier picks the channel as the field opens (0x009EEC20).
                self.chat_channel = if self.held.is(LiveKey::Ctrl) {
                    ChatChannel::Team
                } else {
                    ChatChannel::All
                };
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

    /// The channel the field was last opened on (MP-01-30).
    pub fn chat_channel(&self) -> ChatChannel {
        self.chat_channel
    }

    /// The line being typed, if the field is open.
    pub fn chat_line(&self) -> Option<&str> {
        self.chat_input.as_deref()
    }

    /// Whether the player list is shown.
    pub fn player_list_shown(&self) -> bool {
        self.player_list
    }

    /// Hand the session's chat and player list to the HUD: the lines of [`ChatLines`], each
    /// message with its speaker's name, the open input line, and - while the list is shown - one row per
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
        let chat = session.chat();
        self.chat_lines.update(chat.len(), Instant::now(), |i| {
            let (owner, text) = chat.get(i)?;
            let name = names
                .get(owner)
                .cloned()
                .unwrap_or_else(|| format!("player {owner}"));
            Some(format!("{name}: {text}"))
        });
        let lines = self.chat_lines.shown();
        let label = match self.chat_channel {
            ChatChannel::All => CHAT_ALL_LABEL,
            ChatChannel::Team => CHAT_TEAM_LABEL,
        };
        let input = self.chat_input.clone().map(|line| (label, line));
        let world = &self.world;
        let list = self.player_list.then(|| {
            session
                .roster()
                .into_iter()
                .map(|(owner, name, silent)| sf_ui::PlayerRow {
                    name,
                    alliance: session.alliance(owner),
                    defeated: holds_nothing(world, owner),
                    // The engine's row carries " (x ms)" for a known ping (0x00A54E80); a peer
                    // the session no longer hears says so instead (MP-01-22's silence, ours).
                    state: match silent {
                        Some(ms) if ms >= crate::play::mp::SLOW_NOTICE_MS => {
                            format!(" (no word for {} s)", ms / 1000)
                        }
                        _ => session
                            .rtt(owner)
                            .map_or_else(String::new, |ms| format!(" ({ms} ms)")),
                    },
                })
                .collect()
        });
        if let Some(ui) = self.ui.as_mut() {
            ui.set_chat(lines, input);
            ui.set_player_list(list);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sf_game::figure::figure_flags::{DEAD, RESERVED_ONLY};

    #[test]
    fn the_chat_shows_the_last_seven_rows_for_fifteen_seconds() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let message = |i: usize| Some(format!("a: line {i}"));
        let mut lines = ChatLines::default();
        lines.update(2, at(0), message);
        lines.update(2, at(5), message);
        assert_eq!(lines.shown(), ["a: line 0", "a: line 1"], "taken once");
        lines.update(9, at(10), message);
        assert_eq!(lines.shown().len(), 7);
        assert_eq!(lines.shown().first().map(String::as_str), Some("a: line 2"));
        lines.update(10, at(14), message);
        lines.update(10, at(25), message);
        assert_eq!(lines.shown(), ["a: line 9"], "each row has its own time");
        lines.update(10, at(29), message);
        assert!(lines.shown().is_empty());
        // A long message takes several rows.
        lines.update(11, at(30), |_| Some("word ".repeat(40)));
        assert_eq!(lines.shown().len(), 3);
        // A new session's log starts over.
        lines.update(1, at(60), message);
        assert_eq!(lines.taken, 1);
    }

    #[test]
    fn a_player_holds_nothing_without_an_object_and_a_living_figure() {
        let mut world = sf_game::World::new(
            sf_game::MapGrid::flat(32),
            sf_game::JobTable::from_millis(&[]),
        );
        assert!(holds_nothing(&world, 2));
        world.insert(
            1,
            sf_game::Figure {
                owner: 2,
                ..Default::default()
            },
        );
        assert!(!holds_nothing(&world, 2), "a living figure");
        assert!(holds_nothing(&world, 1), "another player's figure");
        for flag in [DEAD, RESERVED_ONLY] {
            if let Some(f) = world.figure_mut(1) {
                f.flags = flag;
            }
            assert!(holds_nothing(&world, 2), "a dead or reserved figure");
        }
        world.rts.monuments.insert(
            7,
            sf_game::rts::monument::Monument {
                object: 7,
                kind: 0,
                cell: sf_game::Cell::new(4, 4),
                angle: 0,
                owner: 2,
                capacity: 0,
                timer: 0,
                exit: None,
                progress: 0,
                duration: 0,
                power: 0,
                power_max: 0,
                queue: Default::default(),
            },
        );
        assert!(!holds_nothing(&world, 2), "an owned object");
    }
}

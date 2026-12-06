// SPDX-License-Identifier: GPL-3.0-or-later
//! The engine's own end of a match (`SF2-SKIRMISH-ENDRULE`): game mode 3 only. Every side arms
//! a repeating check of two seconds when the session makes it (`src: 0x007E5BA0`,
//! `0x007E39B0 [decomp]`), and the check (`src: 0x007E2700 [decomp]`) decides both ends.
//!
//! A side is **out** when it has no finished building, no living hero or avatar and no living
//! Titan. A side that is not out **wins** when one team code remains among the sides that are
//! neither out nor won, and it is its own. A campaign world arms no check.

use std::collections::BTreeSet;

use crate::world::{EntityClass, World};

/// Ticks between two checks of one side: timer period `0x14`, two seconds
/// (`src: 0x007E5BA0 [decomp]`).
pub const CHECK_PERIOD: u64 = 20;
/// The unit category of a hero and of an avatar.
const HERO_CATEGORIES: [u32; 2] = [crate::xp::HERO_CATEGORY, crate::campaign::AVATAR_CATEGORY];
/// The RTS unit table of a Titan figure.
const RTS_CATEGORY: u32 = 2;

/// One side of a match: a player or computer player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    /// The player's name.
    pub player: String,
    /// The level its buildings read (`(slot level + 1) x 3 / 5`, `src: 0x007DD360`,
    /// `0x007C8560 [decomp]`).
    pub level: u16,
    /// `GameOver` (`+0x11C`).
    pub out: bool,
    /// `GameWon` (`+0x120`).
    pub won: bool,
}

/// What the end check told the listeners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchEvent {
    /// A side is out: the game-over listener (`src: 0x0062D460 [decomp]`).
    GameOver {
        /// The tick.
        tick: u64,
        /// The side.
        player: String,
    },
    /// A side won: the victory listener (`src: 0x0062D470 [decomp]`).
    GameWon {
        /// The tick.
        tick: u64,
        /// The side.
        player: String,
    },
}

/// The match's sides and what the end check decided: empty outside a match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EndCheck {
    pub(crate) start: u64,
    pub(crate) sides: Vec<Side>,
    pub(crate) events: Vec<MatchEvent>,
}

impl EndCheck {
    /// The state as words for [`World::state_hash`].
    pub(crate) fn words(&self) -> Vec<u64> {
        if self.sides.is_empty() {
            return Vec::new();
        }
        let mut out = vec![self.start];
        for side in &self.sides {
            out.push(side.player.len() as u64);
            out.extend(side.player.bytes().map(u64::from));
            out.extend([
                u64::from(side.level),
                u64::from(side.out),
                u64::from(side.won),
            ]);
        }
        out
    }
}

impl World {
    /// Arm the end check for a match of game mode 3: the sides in the order the session made
    /// them, each with the level its buildings read.
    pub fn start_end_check(&mut self, sides: &[(String, u16)]) {
        self.endcheck = EndCheck {
            start: self.tick,
            sides: sides
                .iter()
                .map(|(player, level)| Side {
                    player: player.clone(),
                    level: *level,
                    out: false,
                    won: false,
                })
                .collect(),
            events: Vec::new(),
        };
    }

    /// The match's sides; empty outside a match.
    #[must_use]
    pub fn match_sides(&self) -> &[Side] {
        &self.endcheck.sides
    }

    /// One side by its player name.
    #[must_use]
    pub fn match_side(&self, player: &str) -> Option<&Side> {
        self.endcheck.sides.iter().find(|s| s.player == player)
    }

    /// The level a match side's buildings read.
    pub(crate) fn match_level(&self, player: &str) -> Option<u16> {
        self.match_side(player).map(|s| s.level)
    }

    /// Everything the end check reported since the last call, oldest first.
    pub fn take_match_events(&mut self) -> Vec<MatchEvent> {
        std::mem::take(&mut self.endcheck.events)
    }

    /// Does the side still have something that keeps it in (`src: 0x007E2700 [decomp]`): a
    /// finished building (flag `+0xC4` bit 0, which finishing sets, `src: 0x00821EA0`), a living
    /// hero or avatar (the `+0x80` word and the seven `+0x90` slots), or a living Titan
    /// (`src: 0x0080F880`)?
    #[must_use]
    pub fn stays_in(&self, player: &str) -> bool {
        self.entities.iter().any(|e| {
            if !e.alive || e.owner.as_deref() != Some(player) {
                return false;
            }
            match e.class {
                EntityClass::Building => !self.economy.sites.contains_key(&e.id.0),
                EntityClass::Figure => e.unit.is_some_and(|u| {
                    HERO_CATEGORIES.contains(&u.category)
                        || (u.category == RTS_CATEGORY && crate::goods::is_titan(u.id))
                }),
                _ => false,
            }
        })
    }

    /// The team code of a side: the team the player is linked in (the byte `+0x10D`,
    /// `src: 0x007E5130 [decomp]`; that it is the map's team is read from the data).
    fn side_code(&self, player: &str) -> Option<u8> {
        self.player_team(player)
    }

    /// The step of the check: every [`CHECK_PERIOD`] ticks from the session start, each side that
    /// is neither out nor won, in order.
    pub(crate) fn step_end_check(&mut self) {
        let elapsed = self.tick.saturating_sub(self.endcheck.start);
        if self.endcheck.sides.is_empty() || elapsed == 0 || !elapsed.is_multiple_of(CHECK_PERIOD) {
            return;
        }
        let tick = self.tick;
        for index in 0..self.endcheck.sides.len() {
            let Some(side) = self.endcheck.sides.get(index) else {
                continue;
            };
            if side.out || side.won {
                continue;
            }
            let player = side.player.clone();
            if !self.stays_in(&player) {
                if let Some(side) = self.endcheck.sides.get_mut(index) {
                    side.out = true;
                }
                self.endcheck
                    .events
                    .push(MatchEvent::GameOver { tick, player });
                continue;
            }
            let codes: BTreeSet<Option<u8>> = self
                .endcheck
                .sides
                .iter()
                .filter(|s| !s.out && !s.won)
                .map(|s| self.side_code(&s.player))
                .collect();
            if codes.len() == 1 && codes.contains(&self.side_code(&player)) {
                if let Some(side) = self.endcheck.sides.get_mut(index) {
                    side.won = true;
                }
                self.endcheck
                    .events
                    .push(MatchEvent::GameWon { tick, player });
            }
        }
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Side {
    player,
    level,
    out,
    won
});
crate::codec::codec_enum!(MatchEvent {
    0 => GameOver { tick: tick, player: player },
    1 => GameWon { tick: tick, player: player },
});
crate::codec::codec_struct!(EndCheck {
    start,
    sides,
    events
});

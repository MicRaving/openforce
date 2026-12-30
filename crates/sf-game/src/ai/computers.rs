// SPDX-License-Identifier: GPL-3.0-or-later
//! The free game's computer seats (AI-01-27, AI-02): which players of a free game or a
//! multiplayer session are played by the computer, with their race, seat and level.
//!
//! The computer player itself lives in the `sf-ai` crate (AI-02), which plays a seat through the
//! player's commands at the tick boundary; the world only keeps the record a save must carry so a
//! loaded game gets its computer players back. The campaign is never a free game: its session
//! keeps [`ComputerSeats::free_game`] false and no seat.
//!
//! This table replaces the interim economy of AI-01-26 (`AiMode::Player`, retired in ai-r38): a
//! save's economy section of the old versions loads into it (see `ai::save`).

use std::collections::BTreeMap;

use crate::figure::Cell;
use crate::world::World;

/// One computer seat.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ComputerSeat {
    /// The engine race it plays (1 human ..= 6 dark elf).
    pub race: u8,
    /// Its seat: where its avatar starts and its base stands.
    pub home: Cell,
    /// Its level: 0 Easy, 1 Medium, 2 Hard, 3 Extreme (AI-02-05; the lobby's three levels and
    /// our fourth).
    pub level: u8,
}

/// The computer seats of the session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComputerSeats {
    /// True for a free game or multiplayer, false for the campaign (AI-01-27).
    pub free_game: bool,
    /// The seats by owner.
    pub seats: BTreeMap<u16, ComputerSeat>,
}

/// The level a save without one gives a seat (Medium, the lobby's default).
pub const DEFAULT_LEVEL: u8 = 1;

/// The platform a free game's maps run: the engine's map table 2052 has no row for the
/// `map\LanFreeGame\` maps, and its lookup (0x0066CE80) falls back to `0x1A0A` = 6666, which
/// selects `script\p6666\` - the Coop maps' own scripts (FREEGAME-01-02). A world of that
/// platform is a free game's world, not a campaign map.
pub const FREE_GAME_PLATFORM: u32 = 6666;

impl World {
    /// Set the session's kind: false (the default) is the campaign; true a free game or
    /// multiplayer, where computer seats may be added. Turning it off clears the seats, so a
    /// campaign world cannot inherit one (AI-01-27). A campaign map (a platform id the campaign
    /// tables know) stays the campaign; the free game's own maps are the free game's platform
    /// (see [`FREE_GAME_PLATFORM`]) and keep their seats (FREEGAME-01-02: every Coop map runs
    /// `script\p6666\`, the engine's fallback 0x0066CE80 for a map table 2052 does not list).
    pub fn set_free_game(&mut self, free_game: bool) {
        if free_game && self.is_campaign_platform() {
            return;
        }
        self.ai.computers.free_game = free_game;
        if !free_game {
            self.ai.computers.seats.clear();
        }
    }

    /// A lobby's multiplayer free game (MP-01-20b): the session is a free game whatever the
    /// map's platform. The versus maps of `map\lan` carry platform rows of their own (table
    /// 2052, `Lan\The_Pit` = 74), so [`World::set_free_game`]'s campaign test (ours, AI-01-27)
    /// would refuse them; the original takes the free-game flag from the start's mode, not from
    /// the platform (FREEGAME-01-03, getter 0x00576530).
    pub fn set_multiplayer_free_game(&mut self) {
        self.ai.computers.free_game = true;
    }

    /// Whether this world's platform is one the campaign tables know (a campaign map, AI-01-27):
    /// a free game's maps are the free game's platform, and a map no table lists runs that too.
    pub fn is_campaign_platform(&self) -> bool {
        self.platform != 0 && self.platform != FREE_GAME_PLATFORM
    }

    /// Whether the session is a free game or multiplayer (see [`World::set_free_game`]).
    pub fn is_free_game(&self) -> bool {
        self.ai.computers.free_game
    }

    /// Record a computer seat (its avatar and plan board are the caller's). Refused outside a
    /// free game, for owner 0, a race that is no player race (1..=6 or a race-table row) or a level above 3.
    /// The seat is a player of this game, so it gets the player table's start record like the
    /// human (`World::start_player_stats`: the engine's placement writes the lobby team from the
    /// player's global id, `0x006BA730`).
    pub fn add_computer_seat(&mut self, owner: u16, race: u8, home: Cell, level: u8) -> bool {
        if owner == 0 || !self.ai.computers.free_game || !self.is_player_race(race) || level > 3 {
            return false;
        }
        self.ai
            .computers
            .seats
            .insert(owner, ComputerSeat { race, home, level });
        self.start_player_stats(owner);
        true
    }

    /// The computer seats, by owner.
    pub fn computer_seats(&self) -> &BTreeMap<u16, ComputerSeat> {
        &self.ai.computers.seats
    }

    /// The player's team byte (`0x00678D30`, MP-02-01): the map's value, else the owner's own
    /// number (every owner is its own clan), else `0xFF` for the neutral side.
    pub fn clan_of(&self, owner: u16) -> u8 {
        if owner == 0 {
            return u8::MAX;
        }
        self.player_clans
            .get(&owner)
            .copied()
            .unwrap_or_else(|| u8::try_from(owner).unwrap_or(u8::MAX))
    }

    /// Set a player's team byte (the lobby's seat table; a load-time call, MP-02-01). A
    /// statistics record the player already has takes the byte in its `+0x18` word as the
    /// avatar placement `0x006BA730` -> `0x0074CDE0` would write it from `+0x14E`; writing the
    /// seat table does not create a record.
    pub fn set_clan(&mut self, owner: u16, clan: u8) {
        self.player_clans.insert(owner, clan);
        self.player_stats.set_team_byte(owner, clan);
    }

    /// The player record's own clan byte (`+0x14E`, 0x00678D30): the lobby's value, and **0**
    /// when no lobby wrote the seat - the engine zeroes the local player description at a start
    /// (0x006A5FE0) and a load restores the saved byte. This is the byte the colour variant
    /// reads (RTS-01-139); [`World::clan_of`] keeps its own-number default for the team tests
    /// (MP-02-01). `0xFF` for player 0, the neutral side.
    pub fn player_clan_byte(&self, owner: u16) -> u8 {
        if owner == 0 {
            return u8::MAX;
        }
        self.player_clans.get(&owner).copied().unwrap_or(0)
    }

    /// The body-mesh variant a figure of `owner` draws with (RTS-01-133/139, 0x0086DFD0): owner
    /// 0 or above 199 answers 0; every other player answers its clan byte (`+0x14E`). Variants
    /// 0..=3 are the four meshes (`_cold`, `_warm`, `_warm2`, `_cold2`); a byte above 3 has no
    /// registered mesh variant, so the library falls back to 0. The original's player classes 1
    /// and 2 (the network lobby's word `+0x185`) take the view's colour list instead; our world
    /// carries class 3, the word a load writes (0x006A2F40), so it never enters that arm.
    pub fn body_colour(&self, owner: u16) -> u8 {
        if owner == 0 || owner > 199 {
            return 0;
        }
        let clan = self.player_clan_byte(owner);
        if clan <= 3 {
            clan
        } else {
            0
        }
    }
}

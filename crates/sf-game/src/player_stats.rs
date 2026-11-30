// SPDX-License-Identifier: GPL-3.0-or-later
//! The per-player statistics the free game's end panel shows (UI-01-91b, UI-01-91c).
//!
//! The engine keeps one 64-byte record per player in a table (`0x0074C780` finds or creates the
//! record; the table is saved as chunk 5/0/3, one `u16` player id and the record each). The
//! record's fields and what feeds them, read from the callers of its small adders:
//!
//! * seven resource totals, indexed Wood, Stone, Iron, Moonsilver, Aria, Lenya, Food: +10 for
//!   each delivered load (`0x0074CAF0`, called by every gatherer's drop job and the stock
//!   handler);
//! * units created (`0x0074CB30`, the production spawn `0x006BEC60`);
//! * units lost (`0x0074CBA0`, the death handler `0x006F4A57`, for the victim's owner);
//! * defeated units (`0x0074CB70`, the same handler): each of the ten hate entries of the victim
//!   with a player owner gets its share of the kill, `hate * 65536 / total hate`, so a shared
//!   kill is split and 65536 is one unit;
//! * buildings produced (`0x0074CA30`, the building record's creation `0x006D8DE0`), lost
//!   (`0x0074CAB0`, the owner of a building that fell) and destroyed (`0x0074CA70`, the attacker's
//!   owner; both from `0x006D6D80`);
//! * the largest army (`0x0074CE40`, written from `0x006A2BF0` when a unit joins the player's
//!   unit table and the two lowest categories together exceed the stored maximum).
//!
//! The "army" of the last item is the engine's own army count: `0x006A2BF0` is the second half of
//! the figure-registration step `0x00727F20` (the one `World::army_count` follows): it adds the
//! figure to its side's army counter and, when the player's two sides together (a large unit
//! counts three) beat the stored maximum, stores that sum. So the value is the highest army count
//! the player ever had at the moment a figure was registered (`World::stat_unit_created`).
//!
//! Efficiency and score are not fields of the record and no code of the shipped executable
//! computes them: `UiStatistics` only displays the fourteen cells it is handed (the debug
//! builder `0x005A3460`, "stat demo", fills them with 1..14 and 10..140), and the one caller in a
//! single-player game (`0x00599B80`) hands over a single named row. [`PlayerStats::efficiency`]
//! and [`PlayerStats::score`] are therefore ours (UI-01-91c).
//!
//! The lobby words: a player's record is created by the avatar placement `0x006BA730`, which also
//! writes the **lobby team** (record `+0x14`) from the player's global id (`FUN_0074ce10` with
//! the `CGdPlayer:GetGlobalPlayer` lookup `0x006A26A0`, the u32 at the player slot's `+6`; 100 for
//! the human, the id the player database uses). The record's constructor `0x0074C230` zeroes the
//! 64 bytes, so 100 is the placement's write and not a default. The lobby slot (`+0x18`) stays 0
//! in single player and in a free game; a multiplayer lobby writes team and slot from its
//! session. [`World::start_player_stats`] is our start's form of the placement (SAVE-01-T27).

use std::collections::BTreeMap;

use crate::rts::goods::good;
use crate::World;

/// One 16.16 fixed-point unit of a defeated figure's credit.
pub const CREDIT_ONE: u64 = 65_536;

/// The global player id the engine's player table keeps (`CGdPlayer:GetGlobalPlayer`,
/// `0x006A26A0`: the u32 at the player slot's `+6`): 100 for the human (the retail sample's id,
/// the number the player database names), `100 * owner` for the other seats (ours: no retail
/// sample of a second player exists, SAVE-01-T16).
pub fn global_player_id(player: u16) -> u32 {
    if player == crate::avatar::HERO_OWNER {
        100
    } else {
        100 * u32::from(player)
    }
}

/// The resource columns of the panel, in the engine's index order.
pub const RESOURCE_GOODS: [u8; 7] = [
    good::WOOD,
    good::STONE,
    good::IRON,
    good::MOONSILVER,
    good::ARIA,
    good::LENYA,
    good::FOOD,
];

/// A player's counters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayerStats {
    /// Wood, Stone, Iron, Moonsilver, Aria, Lenya, Food delivered in all.
    pub resources: [u32; 7],
    /// Units that came into the world for the player (production, summons, spawns).
    pub created_units: u32,
    /// The player's units that died.
    pub lost_units: u32,
    /// Defeated figures, in 16.16 fixed point (a shared kill is a fraction).
    pub defeated_credit: u64,
    /// Buildings the player started.
    pub buildings_produced: u32,
    /// The player's buildings that fell.
    pub buildings_lost: u32,
    /// Enemy buildings the player brought down.
    pub buildings_destroyed: u32,
    /// The highest army count the player had when a figure was registered (see the module head).
    pub largest_army: u32,
    /// Record `+0x14` as saved: the lobby's team of the player (kept as read).
    pub lobby_team: u32,
    /// Record `+0x18` as saved: the lobby's slot of the player (kept as read).
    pub lobby_slot: u32,
}

impl PlayerStats {
    /// Defeated figures as a whole number (rounded to nearest, as shared credits sum up).
    pub fn defeated_units(&self) -> u32 {
        u32::try_from((self.defeated_credit + CREDIT_ONE / 2) / CREDIT_ONE).unwrap_or(u32::MAX)
    }

    /// The efficiency in percent (draft): what share of the fighting the player won,
    /// `(defeated + destroyed) / (defeated + destroyed + lost units + lost buildings)`; 0 when
    /// nothing happened.
    pub fn efficiency(&self) -> u32 {
        let won = u64::from(self.defeated_units()) + u64::from(self.buildings_destroyed);
        let lost = u64::from(self.lost_units) + u64::from(self.buildings_lost);
        let all = won + lost;
        won.saturating_mul(100)
            .checked_div(all)
            .map_or(0, |share| u32::try_from(share).unwrap_or(100))
    }

    /// The score (draft): 10 for each defeated figure, 50 for each destroyed building, 5 for
    /// each unit created and 20 for each building produced, and 1 for each ten goods delivered.
    pub fn score(&self) -> u32 {
        let goods: u32 = self.resources.iter().sum();
        self.defeated_units()
            .saturating_mul(10)
            .saturating_add(self.buildings_destroyed.saturating_mul(50))
            .saturating_add(self.created_units.saturating_mul(5))
            .saturating_add(self.buildings_produced.saturating_mul(20))
            .saturating_add(goods / 10)
    }
}

/// The table of the world's players.
#[derive(Clone, Debug, Default)]
pub struct PlayerStatsTable {
    players: BTreeMap<u16, PlayerStats>,
    /// The owner of the figure whose blow is being applied to a building, for the "destroyed"
    /// credit when the blow brings it down (set by the building attack, cleared after).
    pub(crate) building_attacker: u16,
}

impl PlayerStatsTable {
    /// The counters of a player, when it has any.
    pub fn get(&self, player: u16) -> Option<&PlayerStats> {
        self.players.get(&player)
    }

    /// The players with counters, in owner order.
    pub fn iter(&self) -> impl Iterator<Item = (u16, &PlayerStats)> {
        self.players.iter().map(|(p, s)| (*p, s))
    }

    /// Replace the counters of a player (the load of a saved table).
    pub fn set(&mut self, player: u16, stats: PlayerStats) {
        self.players.insert(player, stats);
    }

    /// Forget every counter (before a load fills the table).
    pub fn clear(&mut self) {
        self.players.clear();
    }

    /// The counters of a player, made on first use.
    pub(crate) fn of(&mut self, player: u16) -> &mut PlayerStats {
        self.players.entry(player).or_default()
    }
}

impl World {
    /// A player joins the map: the engine's avatar placement (`0x006BA730`) creates the player
    /// table's statistics record and writes its **lobby team** word from the player's global id
    /// ([`global_player_id`]; the constructor `0x0074C230` zeroed the record). The counters of a
    /// record that already exists are kept — a return visit writes the team again and nothing
    /// else. The lobby slot stays 0 (single player and the free game; a multiplayer lobby writes
    /// team and slot from its session).
    pub fn start_player_stats(&mut self, player: u16) {
        if player == 0 || player == 0xFFFF {
            return;
        }
        let team = global_player_id(player);
        self.player_stats.of(player).lobby_team = team;
    }

    /// Count a delivered load of `good` for `player`.
    pub(crate) fn stat_resource(&mut self, player: u16, g: u8, amount: u32) {
        if player == 0 {
            return;
        }
        if let Some(i) = RESOURCE_GOODS.iter().position(|r| *r == g) {
            if let Some(total) = self.player_stats.of(player).resources.get_mut(i) {
                *total = total.saturating_add(amount);
            }
        }
    }

    /// A unit left a production queue for `player` (`0x006BEC60`): counted as created, and the
    /// figure is registered ([`World::stat_figure_registered`]).
    pub(crate) fn stat_unit_created(&mut self, player: u16) {
        if player == 0 || player == 0xFFFF {
            return;
        }
        let s = self.player_stats.of(player);
        s.created_units = s.created_units.saturating_add(1);
        self.stat_figure_registered(player);
    }

    /// A figure was registered for `player` (`0x00727F20`, every placement, spawn and
    /// production): the largest army may grow. It is not a "created" unit.
    pub(crate) fn stat_figure_registered(&mut self, player: u16) {
        if player == 0 || player == 0xFFFF {
            return;
        }
        let army = self.army_size(player);
        let s = self.player_stats.of(player);
        s.largest_army = s.largest_army.max(army);
    }

    /// A figure of `victim_owner` died; `credits` are the owners that share the kill, as
    /// (owner, 16.16 share).
    pub(crate) fn stat_unit_died(&mut self, victim_owner: u16, credits: &[(u16, u64)]) {
        if victim_owner != 0 && victim_owner != 0xFFFF {
            let s = self.player_stats.of(victim_owner);
            s.lost_units = s.lost_units.saturating_add(1);
        }
        for (owner, share) in credits {
            let s = self.player_stats.of(*owner);
            s.defeated_credit = s.defeated_credit.saturating_add(*share);
        }
    }

    /// A figure died (`0x006F4A57`): its owner loses a unit and each player in its hate table
    /// gets a share of the kill. With an empty table the killer's owner gets it whole (ours: the
    /// engine's table is never empty for a damaged figure).
    pub(crate) fn stat_death(&mut self, index: u16, killer: u16) {
        let Some(dead) = self.figure(index) else {
            return;
        };
        let owner = dead.owner;
        let entries: Vec<(u16, u32)> = dead
            .hate
            .iter()
            .filter(|e| e.figure != 0 && e.hate != 0)
            .map(|e| (e.figure, u32::from(e.hate)))
            .collect();
        let total: u64 = entries.iter().map(|(_, h)| u64::from(*h)).sum();
        let is_player = |o: u16| o != 0 && o != 0xFFFF;
        let owner_of = |i: u16| self.figure(i).map_or(0, |f| f.owner);
        let mut credits: Vec<(u16, u64)> = Vec::new();
        let mut add = |o: u16, share: u64| match credits.iter_mut().find(|c| c.0 == o) {
            Some(c) => c.1 += share,
            None => credits.push((o, share)),
        };
        if total > 0 {
            for (figure, hate) in &entries {
                let o = owner_of(*figure);
                if is_player(o) {
                    let share = (u64::from(*hate) * CREDIT_ONE)
                        .checked_div(total)
                        .unwrap_or(0);
                    add(o, share);
                }
            }
        } else if is_player(owner_of(killer)) {
            add(owner_of(killer), CREDIT_ONE);
        }
        self.stat_unit_died(owner, &credits);
    }
    /// A building of `player` was started.
    pub(crate) fn stat_building_produced(&mut self, player: u16) {
        if player != 0 {
            let s = self.player_stats.of(player);
            s.buildings_produced = s.buildings_produced.saturating_add(1);
        }
    }

    /// A building of `owner` fell; the attacker whose blow did it (if known) gets the credit.
    pub(crate) fn stat_building_fell(&mut self, owner: u16) {
        if owner != 0 {
            let s = self.player_stats.of(owner);
            s.buildings_lost = s.buildings_lost.saturating_add(1);
        }
        let attacker = self.player_stats.building_attacker;
        if attacker != 0 && attacker != owner {
            let s = self.player_stats.of(attacker);
            s.buildings_destroyed = s.buildings_destroyed.saturating_add(1);
        }
    }

    /// The player's army now: both sides' army counts together (`0x006A2BF0`).
    fn army_size(&self, player: u16) -> u32 {
        u32::from(self.army_count(player, 0)) + u32::from(self.army_count(player, 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_kill_is_split_and_rounds() {
        let s = PlayerStats {
            defeated_credit: CREDIT_ONE / 2 + CREDIT_ONE / 2 + CREDIT_ONE,
            ..PlayerStats::default()
        };
        assert_eq!(s.defeated_units(), 2);
    }

    /// SAVE-01-T27: a player's start creates the statistics record with the engine's lobby team
    /// (the player's global id: 100 for the human, `100 * owner` for our seats) and the counters
    /// of a record that already exists are kept when the team is written again.
    #[test]
    fn the_start_writes_the_lobby_team_and_keeps_the_counters() {
        let mut w = world();
        assert_eq!(
            w.player_stats.iter().count(),
            0,
            "a world has no record yet"
        );
        w.start_player_stats(1);
        let human = w.player_stats.get(1).cloned().unwrap_or_default();
        assert_eq!(human.lobby_team, 100, "the human's global player id");
        assert_eq!(human.lobby_slot, 0);
        assert_eq!(human.created_units, 0);
        w.start_player_stats(2);
        assert_eq!(
            w.player_stats.get(2).map(|s| s.lobby_team),
            Some(200),
            "a seat's global id is 100 * owner (ours, SAVE-01-T16)"
        );
        // A return visit writes the team again and nothing else.
        w.player_stats.set(
            1,
            PlayerStats {
                created_units: 7,
                largest_army: 12,
                ..PlayerStats::default()
            },
        );
        w.start_player_stats(1);
        let again = w.player_stats.get(1).cloned().unwrap_or_default();
        assert_eq!(
            (again.lobby_team, again.created_units, again.largest_army),
            (100, 7, 12)
        );
        // A free game's seat takes the same start through its seat record.
        w.set_free_game(true);
        assert!(w.add_computer_seat(3, 1, crate::Cell::new(4, 4), 1));
        assert_eq!(
            w.player_stats.get(3).map(|s| s.lobby_team),
            Some(300),
            "the seat's start writes its team too"
        );
    }

    fn world() -> World {
        World::new(
            crate::MapGrid::flat(32),
            crate::job::JobTable::from_millis(&[]),
        )
    }

    /// A living army figure (kind 9) of `race` and unit `unit`.
    fn soldier(w: &mut World, slot: u16, owner: u16, race: u8, unit: u16) {
        let mut f = crate::Figure {
            owner,
            race,
            unit_id: unit,
            ..crate::Figure::default()
        };
        f.job.task = 9;
        w.insert(slot, f);
    }

    #[test]
    fn the_largest_army_is_the_highest_count_at_a_registration() {
        // 0x006A2BF0: both sides together, a large unit (0x8BC) counts three.
        let mut w = world();
        soldier(&mut w, 1, 1, 1, 100);
        w.stat_unit_created(1);
        assert_eq!(w.player_stats.get(1).map(|s| s.largest_army), Some(1));
        soldier(&mut w, 2, 1, 4, 0x8BC);
        w.stat_unit_created(1);
        assert_eq!(w.player_stats.get(1).map(|s| s.largest_army), Some(4));
        // A death lowers the live count but never the stored maximum.
        if let Some(f) = w.figure_mut(2) {
            f.flags |= crate::figure::figure_flags::DEAD;
        }
        soldier(&mut w, 3, 1, 2, 100);
        w.stat_unit_created(1);
        let s = w.player_stats.get(1).cloned().unwrap_or_default();
        assert_eq!(s.largest_army, 4);
        assert_eq!(s.created_units, 3);
    }

    #[test]
    fn placed_units_are_not_created_but_produced_ones_are() {
        let mut w = world();
        // A map placement / script spawn: registered (army), not "created".
        w.spawn_figure(100, crate::Cell::new(5, 5), 1);
        assert_eq!(w.player_stats.get(1).map_or(0, |s| s.created_units), 0);
        // A production spawn counts.
        soldier(&mut w, 4, 1, 1, 100);
        w.stat_unit_created(1);
        let s = w.player_stats.get(1).cloned().unwrap_or_default();
        assert_eq!(s.created_units, 1);
        assert_eq!(s.largest_army, 1);
    }

    #[test]
    fn workers_and_other_players_are_not_in_the_army() {
        let mut w = world();
        let mut worker = crate::Figure {
            owner: 1,
            race: 1,
            ..crate::Figure::default()
        };
        worker.job.task = 1;
        w.insert(1, worker);
        soldier(&mut w, 2, 2, 1, 100);
        w.stat_unit_created(1);
        assert_eq!(w.player_stats.get(1).map(|s| s.largest_army), Some(0));
    }

    #[test]
    fn the_score_adds_its_parts() {
        let s = PlayerStats {
            defeated_credit: 2 * CREDIT_ONE,
            buildings_destroyed: 1,
            created_units: 10,
            buildings_produced: 2,
            resources: [100, 50, 0, 0, 0, 0, 30],
            ..PlayerStats::default()
        };
        // 2 x 10 + 1 x 50 + 10 x 5 + 2 x 20 + 180 / 10
        assert_eq!(s.score(), 20 + 50 + 50 + 40 + 18);
        assert_eq!(PlayerStats::default().score(), 0);
    }

    #[test]
    fn efficiency_is_the_share_won() {
        let s = PlayerStats {
            defeated_credit: 3 * CREDIT_ONE,
            lost_units: 1,
            ..PlayerStats::default()
        };
        assert_eq!(s.efficiency(), 75);
        assert_eq!(PlayerStats::default().efficiency(), 0);
    }
}

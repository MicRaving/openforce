// SPDX-License-Identifier: GPL-3.0-or-later
//! When the minimap pings (UI-01-85): the throttle of the engine's ping list.
//!
//! The original keeps a list of minimap pings (`0x00A2DF70` takes a kind, a packed cell and the
//! sound id). An attack ping (kinds 0 and 1: one's own side, an ally) is dropped while any ping of
//! any kind lies within the octagon distance of [`ATTACK_RADIUS`] and is younger than
//! [`ATTACK_WINDOW_SECONDS`]; an enemy scout's report (kind 3) is dropped while another one is less
//! than a second old or within [`SIGHTING_RADIUS`]. That is why the pings are scarce in a fight: a
//! contact that moves through one area rings once a minute, not on every blow.
//!
//! The engine sends kind 3 only for an enemy **scout** that sees the player (`0x006CB474` ->
//! `0x006C3780`, event 0x18). The ring for what the player's own figures see is ours, so it is kept
//! apart: it holds back no ping of the engine's (SOUND-01-56).

use super::*;

/// The engine's octagon radius for attack pings (kind 0 and 1, `< 0x1F`), in cells.
pub const ATTACK_RADIUS: u32 = 31;
/// How long a ping keeps an attack in its area from ringing: 60 seconds (`0xEA60` ms).
pub const ATTACK_WINDOW_SECONDS: u64 = 60;
/// The sighting radius (kind 3, `< 8`), in cells.
pub const SIGHTING_RADIUS: u32 = 8;
/// A sighting is dropped while another one is younger than this many ticks (1000 ms).
pub const SIGHTING_WINDOW_TICKS: u64 = 10;

/// The kinds of minimap ping the throttle tells apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PingKind {
    /// An engagement: the fight against the player (the engine's kind 0).
    Attack,
    /// An enemy scout's report (the engine's kind 3).
    Scout,
    /// A player figure spotted an enemy (ours; the engine has no such ping).
    Sighting,
}

/// One ping the throttle remembers: what it was, where, and the sim tick it was made on.
#[derive(Clone, Copy, Debug)]
struct RecentPing {
    kind: PingKind,
    cell: Cell,
    tick: u64,
}

/// The pings made in the last [`ATTACK_WINDOW_SECONDS`]; older ones cannot block anything.
#[derive(Clone, Debug, Default)]
pub struct PingLog {
    recent: Vec<RecentPing>,
}

/// The octagon distance the engine uses: the larger axis plus 13/32 of the smaller one.
pub fn ping_distance(a: Cell, b: Cell) -> u32 {
    let dx = u32::from(a.x.abs_diff(b.x));
    let dy = u32::from(a.y.abs_diff(b.y));
    let (major, minor) = if dx >= dy { (dx, dy) } else { (dy, dx) };
    major + minor * 13 / 32
}

impl PingLog {
    pub fn last_attack(&self, now: u64, ticks_per_second: u64) -> Option<Cell> {
        let window = ATTACK_WINDOW_SECONDS * ticks_per_second;
        self.recent
            .iter()
            .rev()
            .find(|p| p.kind == PingKind::Attack && now.saturating_sub(p.tick) < window)
            .map(|p| p.cell)
    }

    /// Whether a ping of `kind` on `cell` at `now` (a sim tick) goes out, and if so remember it.
    pub fn admit(&mut self, kind: PingKind, cell: Cell, now: u64, ticks_per_second: u64) -> bool {
        let window = ATTACK_WINDOW_SECONDS * ticks_per_second;
        self.recent.retain(|p| now.saturating_sub(p.tick) < window);
        let blocked = match kind {
            PingKind::Attack => self.recent.iter().any(|p| {
                p.kind != PingKind::Sighting && ping_distance(p.cell, cell) < ATTACK_RADIUS
            }),
            PingKind::Scout | PingKind::Sighting => self.recent.iter().any(|p| {
                p.kind == kind
                    && (now.saturating_sub(p.tick) < SIGHTING_WINDOW_TICKS
                        || ping_distance(p.cell, cell) < SIGHTING_RADIUS)
            }),
        };
        if blocked {
            return false;
        }
        self.recent.push(RecentPing {
            kind,
            cell,
            tick: now,
        });
        true
    }
}

impl GameUi {
    /// Ring `cell` on the minimap in `colour` if the engine's throttle lets a ping of `kind` out
    /// at sim tick `now` (UI-01-85). Returns whether it did, so a caller plays its cue only then.
    pub fn ping(&mut self, kind: PingKind, cell: Cell, colour: [u8; 3], now: u64) -> bool {
        if !self
            .pings
            .admit(kind, cell, now, u64::from(sf_game::TICKS_PER_SECOND))
        {
            return false;
        }
        self.add_map_alert(cell, colour);
        true
    }

    /// The cell of the newest attack ping still in the 60 s window (`0x00A2EED0`, asked by the
    /// Space shortcut `0x009EFF30` through the minimap's kind-0 records).
    pub fn last_attack_ping(&self, now: u64) -> Option<Cell> {
        self.pings
            .last_attack(now, u64::from(sf_game::TICKS_PER_SECOND))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(x: u16, y: u16) -> Cell {
        Cell::new(x, y)
    }

    const TPS: u64 = 10;

    #[test]
    fn the_newest_attack_ping_is_the_space_target_for_a_minute() {
        let mut log = PingLog::default();
        assert_eq!(log.last_attack(0, TPS), None);
        assert!(log.admit(PingKind::Attack, cell(10, 10), 0, TPS));
        assert!(log.admit(PingKind::Attack, cell(100, 100), 3 * TPS, TPS));
        assert!(log.admit(PingKind::Scout, cell(200, 200), 4 * TPS, TPS));
        assert!(log.admit(PingKind::Sighting, cell(220, 220), 5 * TPS, TPS));
        assert_eq!(log.last_attack(5 * TPS, TPS), Some(cell(100, 100)));
        assert_eq!(
            log.last_attack(3 * TPS + ATTACK_WINDOW_SECONDS * TPS - 1, TPS),
            Some(cell(100, 100))
        );
        assert_eq!(
            log.last_attack(3 * TPS + ATTACK_WINDOW_SECONDS * TPS, TPS),
            None
        );
    }

    #[test]
    fn the_octagon_distance_is_the_engine_metric() {
        assert_eq!(ping_distance(cell(0, 0), cell(10, 0)), 10);
        // 10 along x and 10 along y: 10 + 10 * 13 / 32 = 14.
        assert_eq!(ping_distance(cell(0, 0), cell(10, 10)), 14);
    }

    #[test]
    fn a_second_attack_in_the_same_area_within_a_minute_is_dropped() {
        let mut log = PingLog::default();
        assert!(log.admit(PingKind::Attack, cell(100, 100), 0, TPS));
        // Re-entering the fight a tick later, five cells away: blocked.
        assert!(!log.admit(PingKind::Attack, cell(105, 100), 1, TPS));
        // Outside the octagon: allowed.
        assert!(log.admit(PingKind::Attack, cell(140, 100), 3, TPS));
        // A scout's report has its own rule and rings in the same place, and then holds back the
        // attacks near it for a minute like any other ping of the engine's.
        assert!(log.admit(PingKind::Scout, cell(200, 200), 4, TPS));
        assert!(!log.admit(PingKind::Attack, cell(205, 200), 5, TPS));
    }

    #[test]
    fn an_attack_is_allowed_again_after_the_window() {
        let mut log = PingLog::default();
        assert!(log.admit(PingKind::Attack, cell(100, 100), 0, TPS));
        assert!(!log.admit(PingKind::Attack, cell(100, 100), 59 * TPS, TPS));
        assert!(log.admit(PingKind::Attack, cell(100, 100), 60 * TPS, TPS));
    }

    #[test]
    fn sightings_are_throttled_by_time_and_by_radius() {
        let mut log = PingLog::default();
        assert!(log.admit(PingKind::Sighting, cell(50, 50), 0, TPS));
        // Less than a second later: dropped even far away.
        assert!(!log.admit(PingKind::Sighting, cell(200, 200), 5, TPS));
        // A second later but within 8 cells: dropped.
        assert!(!log.admit(PingKind::Sighting, cell(55, 50), 20, TPS));
        // A second later and 9 cells away: allowed.
        assert!(log.admit(PingKind::Sighting, cell(59, 50), 20, TPS));
    }

    #[test]
    fn a_scout_report_does_not_count_as_a_sighting_for_the_one_second_rule() {
        let mut log = PingLog::default();
        assert!(log.admit(PingKind::Scout, cell(10, 10), 0, TPS));
        assert!(log.admit(PingKind::Sighting, cell(10, 10), 0, TPS));
    }

    /// SOUND-01-56: what the player's own figures see is our ring; it must not swallow the
    /// attack's ring and jingle, which the engine would let out.
    #[test]
    fn an_own_sighting_does_not_hold_back_the_attack() {
        let mut log = PingLog::default();
        assert!(log.admit(PingKind::Sighting, cell(100, 100), 0, TPS));
        assert!(log.admit(PingKind::Attack, cell(101, 100), 20, TPS));
        assert!(log.admit(PingKind::Scout, cell(102, 100), 21, TPS));
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Command modes and follower roles (owner findings H10 and H11). **Ours, not the original's.**
//!
//! What the original does, read for the Auto path: a walk order is the walk job (38) with the
//! manual-change flag only, which carries no battle-check flag, so a figure ordered to walk does
//! not fight on the way (`order_record`, INPUT-01-03); an idle figure (job 42) carries the
//! battle-check flag (0x0075AECF) and picks an enemy by hate and reach (0x0075C5C1); only
//! monsters and rune heroes run after an enemy (0x0075BB20, 0x007607A7); a follower (`master` set)
//! walks to its master when farther than the slack (0x006DF040). None of that changes while
//! [`FollowerRole::Auto`] is set and Hold is off.
//!
//! Ours:
//! * **Move** is the plain walk order. **Attack** (`Order::AttackMove`) walks the same way but
//!   the figure engages the best enemy it sees on the route, chases it, and goes on afterwards.
//!   **Patrol** (`Order::Patrol`, Shift adds waypoints) attack-walks the points and back to
//!   where it started, forever.
//! * **Hold** (`Figure::hold`): in reach it fights as always; it never hunts, never falls back
//!   and never walks to its master.
//! * **Follower roles**: `Aggressive` makes a follower seek every enemy in sight as an attack
//!   move does; `Defensive` lets it fight only enemies engaged with it (aggro above 10,000,
//!   `combat.engaged_aggro`) or hunting or hitting it. Both are read only for figures with a
//!   master; `Auto` is the engine's path, untouched.
//!
//! The route is driven once per figure turn from `World::step_figure`, before the battle hook,
//! so it is as deterministic as every other order.

use crate::battle::AttackKind;
use crate::figure::{figure_flags, Cell};
use crate::handlers::chebyshev;
use crate::job::{job_flags, JobId};
use crate::world::World;

/// How a follower behaves toward enemies (H11).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FollowerRole {
    /// The game's standard behaviour.
    #[default]
    Auto,
    /// Attack everything in sight.
    Aggressive,
    /// Engage only when attacked.
    Defensive,
}

impl FollowerRole {
    /// The next role of the switch button: Auto, Aggressive, Defensive, Auto.
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Aggressive,
            Self::Aggressive => Self::Defensive,
            Self::Defensive => Self::Auto,
        }
    }
}

/// Waypoints a figure attack-walks (H10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    /// The cells, in order. A patrol keeps its start cell as the last leg.
    pub points: Vec<Cell>,
    /// The leg walked now.
    pub next: usize,
    /// A patrol starts again after its last leg; an attack move ends.
    pub patrol: bool,
}

/// How many waypoints a route holds (no unbounded growth).
pub const MAX_ROUTE_POINTS: usize = 16;

impl World {
    /// Set or clear Hold position (H10) on a figure.
    pub fn set_hold(&mut self, index: u16, hold: bool) {
        if let Some(f) = self.figure_mut(index) {
            f.hold = hold;
        }
    }

    /// Set a figure's follower role (H11).
    pub fn set_follower_role(&mut self, index: u16, role: FollowerRole) {
        if let Some(f) = self.figure_mut(index) {
            f.role = role;
        }
    }

    /// Start a route (`add` false) or add a leg to the one in force (`add` true).
    pub(crate) fn route_order(&mut self, index: u16, to: Cell, patrol: bool, add: bool) -> bool {
        let Some(f) = self.figure_mut(index) else {
            return false;
        };
        match f.route.as_mut() {
            Some(route) if add && route.patrol == patrol => {
                if route.points.len() >= MAX_ROUTE_POINTS {
                    return false;
                }
                // The start cell stays the last leg of a patrol.
                let at = if patrol {
                    route.points.len().saturating_sub(1)
                } else {
                    route.points.len()
                };
                route.points.insert(at, to);
                true
            }
            _ => {
                let start = f.cell;
                let points = if patrol { vec![to, start] } else { vec![to] };
                f.route = Some(Route {
                    points,
                    next: 0,
                    patrol,
                });
                self.start_leg(index);
                true
            }
        }
    }

    /// Order the walk to the route's current leg (the route itself stays).
    fn start_leg(&mut self, index: u16) {
        let Some(to) = self
            .figure(index)
            .and_then(|f| f.route.as_ref())
            .and_then(|r| r.points.get(r.next).copied())
        else {
            return;
        };
        let record = self.order_record(crate::orders::Order::Walk { to, run: true }, to, index);
        if let Some(f) = self.figure_mut(index) {
            f.order_queue.clear();
            f.manual = None;
            f.next_job = record;
        }
    }

    /// The route's turn (H10): engage an enemy in sight while walking, and walk the next leg
    /// when the figure stands idle. Runs from `World::step_figure` before the battle hook.
    pub(crate) fn route_turn(&mut self, index: u16) {
        let Some(f) = self.figure(index) else {
            return;
        };
        let Some(route) = f.route.as_ref() else {
            return;
        };
        let pending = f.next_job.flags & job_flags::MANUAL_JOB_CHANGE != 0;
        let walking = f.job.id == JobId::GOTO && !pending;
        let idle = matches!(f.job.id, JobId::NOTHING | JobId::WARRIOR_NOTHING) && !pending;
        let leg = route.points.get(route.next).copied();
        let here = f.cell;
        let hold = f.hold;
        if walking && !hold && self.engage_in_sight(index) {
            return;
        }
        if !idle {
            return;
        }
        let Some(leg) = leg else {
            if let Some(f) = self.figure_mut(index) {
                f.route = None;
            }
            return;
        };
        // Idle at the leg: the next leg starts. Idle elsewhere (a fight ended): the leg is walked on.
        if chebyshev(here, leg) <= 1 {
            let next = self
                .figure(index)
                .and_then(|f| f.route.as_ref())
                .and_then(|r| {
                    if r.next + 1 < r.points.len() {
                        Some(r.next + 1)
                    } else if r.patrol {
                        Some(0)
                    } else {
                        None
                    }
                });
            let Some(next) = next else {
                if let Some(f) = self.figure_mut(index) {
                    f.route = None;
                }
                return;
            };
            if let Some(r) = self.figure_mut(index).and_then(|f| f.route.as_mut()) {
                r.next = next;
            }
        }
        self.start_leg(index);
    }

    /// Pick the best enemy in sight and start the fight: a blow or shot in reach, a run after it
    /// otherwise. Returns whether a fight started.
    pub(crate) fn engage_in_sight(&mut self, index: u16) -> bool {
        let Some((target, kind)) = self.battle_pick_action(index) else {
            return false;
        };
        let (Some(me), Some(t)) = (self.figure(index), self.figure(target)) else {
            return false;
        };
        let (mine, theirs) = (me.cell, t.cell);
        let in_reach = match kind {
            AttackKind::Melee => {
                crate::battle::in_blow_reach(me, crate::handlers::distance_squared(mine, theirs))
            }
            AttackKind::Ranged => self
                .ranged_reach(me)
                .is_some_and(|(min, max)| !self.out_of_ranged_reach(mine, theirs, min, max)),
        };
        match (in_reach, kind) {
            (true, AttackKind::Melee) => self.begin_auto_attack(index, target),
            (true, AttackKind::Ranged) => self.begin_ranged(index, target),
            (false, AttackKind::Melee) => self.begin_auto_hunt(index, target, theirs),
            (false, AttackKind::Ranged) => self.begin_auto_hunt_ranged(index, target, theirs),
        }
        if let Some(f) = self.figure_mut(index) {
            f.flags |= figure_flags::GOT_AGGRO;
            f.job.flags |= job_flags::RUN_MODE;
            f.flags &= !figure_flags::REDO;
        }
        true
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::figure::Figure;
    use crate::job::JobTable;
    use crate::map::MapGrid;
    use crate::orders::{Order, OrderMode};

    fn world() -> World {
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let f = Figure {
            cell: Cell::new(10, 10),
            ..Figure::default()
        };
        w.insert(1, f);
        w
    }

    #[test]
    fn attack_move_and_patrol_make_routes_and_a_plain_order_ends_them() {
        let mut w = world();
        assert!(w.issue(
            1,
            Order::AttackMove {
                to: Cell::new(20, 10)
            },
            OrderMode::Now
        ));
        let f = w.figure(1).unwrap();
        assert_eq!(f.next_job.id, JobId::GOTO);
        assert_eq!(f.route.as_ref().unwrap().points, vec![Cell::new(20, 10)]);
        // A patrol keeps the start as its last leg; Shift inserts waypoints before it.
        assert!(w.issue(
            1,
            Order::Patrol {
                to: Cell::new(20, 10)
            },
            OrderMode::Now
        ));
        assert!(w.issue(
            1,
            Order::Patrol {
                to: Cell::new(20, 20)
            },
            OrderMode::Queue
        ));
        let route = w.figure(1).unwrap().route.clone().unwrap();
        assert_eq!(
            route.points,
            vec![Cell::new(20, 10), Cell::new(20, 20), Cell::new(10, 10)]
        );
        assert!(route.patrol);
        assert!(w.issue(
            1,
            Order::Walk {
                to: Cell::new(3, 3),
                run: false
            },
            OrderMode::Now
        ));
        assert!(w.figure(1).unwrap().route.is_none());
    }

    #[test]
    fn the_role_switch_cycles_and_hold_is_a_flag() {
        assert_eq!(FollowerRole::Auto.next(), FollowerRole::Aggressive);
        assert_eq!(FollowerRole::Aggressive.next(), FollowerRole::Defensive);
        assert_eq!(FollowerRole::Defensive.next(), FollowerRole::Auto);
        let mut w = world();
        w.set_hold(1, true);
        assert!(w.figure(1).unwrap().hold);
    }
}

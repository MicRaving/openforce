// SPDX-License-Identifier: GPL-3.0-or-later
//! Figures in each other's way (PATH-01-08, PATH-01-T5) and what the walk-step handler does about
//! it (FIG-JOB-07, FIG-JOB-T7).
//!
//! The grid's path bits keep walkers off blocked cells; other figures are not in the bits. Every
//! step a walker is about to take is checked against the cell it steps into (0x006D26FB):
//!
//! - nobody there and the path bit open: the step is taken;
//! - nobody there but the bit closed (something was built since the plan was made): the plan is
//!   dropped and the walker waits;
//! - a friend there that may be pushed (an idle figure, or a walker that waits to come the other
//!   way): the two swap cells, and an idle one steps aside for one step;
//! - a friend there that is walking: the walker waits, up to five times, then plans afresh (the
//!   search then charges the occupied cell);
//! - a friend that stays put (works, fights, casts): the plan is dropped and the walker waits;
//! - an enemy or the avatar: the plan is dropped and the walker waits, ten times, then gives up.
//!
//! A wait is four ticks (0x007693A0). The renderer's guess of a walker's next step (0x006FE262)
//! is here too: the stored plan, else the greedy probe of PATH-01-10.

use crate::direction::{Direction, PathCode};
use crate::figure::{figure_flags, Cell, Figure, KIND_AVATAR};
use crate::job::{job_flags, JobId};
use crate::path::heuristic;
use crate::world::World;

/// The countdown (and step length) of a walker whose step was refused (0x007693A0): the
/// `sim.collision_wait_ticks` rule.
/// How often a walker waits for a walking friend before it plans afresh (0x006D26FB: `< 5`).
pub const MOBILE_PATIENCE: u8 = 5;

/// How often a walker waits for an enemy or the avatar before it gives up (0x006D26FB: `< 10`).
pub const ENEMY_PATIENCE: u8 = 10;

/// The jobs of figures that walk (0x006E3B00). A walker of one of these that is waiting to step
/// back toward the checking walker is swapped with it.
const MOVING_JOBS: [u16; 58] = [
    1, 2, 6, 8, 9, 13, 15, 16, 17, 22, 23, 24, 27, 29, 32, 33, 36, 38, 39, 42, 44, 45, 49, 52, 53,
    55, 56, 58, 61, 66, 72, 73, 76, 77, 79, 80, 84, 86, 88, 89, 91, 93, 96, 99, 100, 102, 104, 106,
    107, 110, 125, 127, 129, 132, 133, 139, 140, 141,
];

/// The jobs whose figures a walker pushes out of its way (0x006E3D30): idling and searching.
const PUSHABLE_JOBS: [u16; 21] = [
    1, 19, 23, 28, 32, 42, 44, 47, 51, 52, 56, 76, 82, 95, 104, 106, 112, 119, 126, 134, 140,
];

/// The idle jobs whose figure, swapped out of its cell, walks one step aside (0x006E3A90).
const STEPS_ASIDE: [u16; 4] = [1, 42, 106, 140];

/// Job 2, StepAside.
pub const STEP_ASIDE: JobId = JobId(2);

/// Job 106, PetIdle.
const PET_IDLE: JobId = JobId(106);

/// What the step check decided (the return code of 0x006D26FB).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepVerdict {
    /// Step in this direction (codes 0..7).
    Step(Direction),
    /// Wait, facing this way (codes 8..15; 8 alone faces direction 0).
    Wait(Direction),
    /// Swap cells with the figure in the way (codes 16..23).
    Swap(Direction, u16),
    /// Give up (0xFF).
    NoWay,
}

/// What one run of the walk-step handler did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Walked {
    /// Stepped, swapped or waits: the countdown is armed.
    Moving,
    /// At the target: the caller's arrival rule runs.
    Arrived,
    /// No way there.
    NoWay,
}

/// Whether the figure counts for the cell it stands on (0x005BE4D0: a used slot, not dead and not
/// reserved-only). A dead figure does not hold its cell (0x0074F010 skips it).
pub(crate) fn holds_cell(f: &Figure) -> bool {
    !f.is_free() && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
}

impl World {
    /// The figure standing on `cell`, other than `except` (the cell's Figure flag and its figure,
    /// 0x006790E0 / 0x0074F010). The lowest index wins when several stand there.
    pub fn figure_at(&self, cell: Cell, except: u16) -> Option<u16> {
        self.figures()
            .find(|(i, f)| *i != except && f.cell == cell && holds_cell(f))
            .map(|(i, _)| i)
    }

    /// Whether `a` and `b` are enemies for the step check (0x006FE7B9): both owned by players of
    /// different clans, or their factions' relation (from `a`'s side) below zero - each read by
    /// its relation race (a summoned pet by its master's, `World::relation_race_of`).
    fn walk_enemies(&self, a: &Figure, b: &Figure) -> bool {
        match self.battle.as_ref() {
            Some(_) => self.enemies(a, b),
            None => a.owner != 0 && b.owner != 0 && self.clan_of(a.owner) != self.clan_of(b.owner),
        }
    }

    /// Whether a walker stepping in direction `d` may swap with `other` (0x006D3117): not frozen,
    /// not in a dialog, no order pending; and either a walker waiting to step back toward the
    /// walker's side (its wish is `d + 4`, `d + 3` or `d + 5`) or an idle or searching figure.
    fn may_swap(&self, d: Direction, other: &Figure) -> bool {
        if other.has_flag(figure_flags::FREEZED | figure_flags::IN_DIALOG)
            || other.next_job.flags & job_flags::MANUAL_JOB_CHANGE != 0
            // A tower's shooter is never swapped off its tower (RTS-01-13): its 142 is in
            // neither list, and the 42 between two shots must not open the door.
            || other.is_immobile()
        {
            return false;
        }
        let wish = Direction::new(other.path_wish);
        let head_on = MOVING_JOBS.contains(&other.job.id.0)
            && other.path_wish & 8 != 0
            && [4, 5, 3].iter().any(|&t| d == wish.turned(t));
        head_on || PUSHABLE_JOBS.contains(&other.job.id.0)
    }

    /// Whether `them` would give way to the avatar `me` (ours, `Occupancy::build`): an idle or
    /// searching figure of the swappable jobs (0x006E3D30) that is no enemy, not frozen, in no
    /// dialog and holding no order - the figures the avatar's step swaps out of its way
    /// (0x006D3117).
    pub(crate) fn gives_way(&self, them: &Figure, me: &Figure) -> bool {
        PUSHABLE_JOBS.contains(&them.job.id.0)
            && !them.is_immobile()
            && !them.has_flag(figure_flags::FREEZED | figure_flags::IN_DIALOG)
            && them.next_job.flags & job_flags::MANUAL_JOB_CHANGE == 0
            && !self.walk_enemies(them, me)
            && !crate::world::STATIONARY_JOBS.contains(&them.job.id.0)
    }

    /// The step check (0x006D26FB) for walker `index` about to step in `d`. `code` is the plan as
    /// it stands after this step; `decoded` says the step was read from the stored plan (which is
    /// then consumed). Writes the walker's plan, wish and wait counter as the engine does.
    pub fn check_step(
        &mut self,
        index: u16,
        d: Direction,
        code: PathCode,
        decoded: bool,
    ) -> StepVerdict {
        let Some(me) = self.figure(index).cloned() else {
            return StepVerdict::NoWay;
        };
        if let Some(f) = self.figure_mut(index) {
            f.path_code = code;
            f.path_direction = d;
        }
        let Some(to) = me.cell.step(d) else {
            return StepVerdict::NoWay;
        };
        let open = self.grid.can_step(me.cell, d);
        let verdict = match self.figure_at(to, index) {
            None if open => {
                if let Some(f) = self.figure_mut(index) {
                    f.path_wish = 0;
                }
                StepVerdict::Step(d)
            }
            None => {
                // The way closed since the plan was made: plan again after a wait.
                self.drop_plan(index, true);
                StepVerdict::Wait(Direction::new(0))
            }
            Some(other) => {
                let them = self.figure(other).cloned().unwrap_or_default();
                let blocked_hard = self.walk_enemies(&them, &me) || them.job.task == KIND_AVATAR;
                if blocked_hard {
                    if me.path_wait < ENEMY_PATIENCE {
                        if let Some(f) = self.figure_mut(index) {
                            f.path_code = PathCode::default();
                            f.path_direction = Direction::default();
                            f.path_wish = 0;
                            f.path_wait += 1;
                        }
                        StepVerdict::Wait(Direction::new(0))
                    } else if me.job.flags & job_flags::SCRIPT_GOTO != 0 {
                        // Ours (CUTSCENE-01-18): a script's walk re-plans after the ten waits
                        // rather than giving up; the route is dropped, so the next step plans
                        // round the blocker, or waits again if there is none.
                        self.drop_plan(index, false);
                        if let Some(f) = self.figure_mut(index) {
                            f.path_wait = 0;
                        }
                        StepVerdict::Wait(Direction::new(0))
                    } else {
                        self.drop_plan(index, false);
                        if let Some(f) = self.figure_mut(index) {
                            f.path_wait = 0;
                        }
                        StepVerdict::NoWay
                    }
                } else if self.may_swap(d, &them) {
                    if let Some(f) = self.figure_mut(index) {
                        f.path_wish = 0;
                        f.path_direction = d;
                    }
                    if let Some(g) = self.figure_mut(other) {
                        g.path_code = PathCode::default();
                        g.path_wish = 0;
                        g.path_direction = Direction::default();
                    }
                    StepVerdict::Swap(d, other)
                } else if !crate::world::STATIONARY_JOBS.contains(&them.job.id.0)
                    && !them.is_immobile()
                {
                    if me.path_wait < MOBILE_PATIENCE {
                        if let Some(f) = self.figure_mut(index) {
                            f.path_wish = d.index() + 8;
                            f.path_wait += 1;
                        }
                    } else {
                        self.drop_plan(index, true);
                    }
                    StepVerdict::Wait(d)
                } else {
                    // It stays put: plan around it (the search charges its cell).
                    self.drop_plan(index, true);
                    StepVerdict::Wait(d)
                }
            }
        };
        // A plan used up to its terminating bit is no plan (the end of 0x006D26FB); a branch that
        // dropped the plan left no terminator to find.
        let kept = match verdict {
            StepVerdict::Step(_) | StepVerdict::Swap(..) => true,
            StepVerdict::Wait(_) => self.figure(index).is_some_and(|f| f.path_wish & 8 != 0),
            StepVerdict::NoWay => false,
        };
        if decoded && kept && code.is_empty() {
            if let Some(f) = self.figure_mut(index) {
                f.path_direction = Direction::default();
                f.path_wait = 0;
            }
        }
        verdict
    }

    /// Forget the plan, the wish and the wait count; with `route` also the coarse route and the
    /// superior-pathing flag (0x006AE920, 0x006AE8D0).
    fn drop_plan(&mut self, index: u16, route: bool) {
        if let Some(f) = self.figure_mut(index) {
            f.path_code = PathCode::default();
            f.path_direction = Direction::default();
            f.path_wish = 0;
            f.path_wait = 0;
        }
        if route {
            self.clear_route(index);
        } else {
            self.set_route(index, Vec::new());
        }
    }

    /// One run of the walk-step handler after the arrival test (0x007693A0): clear the wait and
    /// swap marks, ask for the next step, check it, and step, wait or swap.
    pub fn walk_step(&mut self, index: u16, planner: &mut dyn crate::world::Planner) -> Walked {
        let (d, code, decoded) = match self.plan_walk(index, planner) {
            crate::world::WalkPlan::Arrived => return Walked::Arrived,
            crate::world::WalkPlan::NoWay => return Walked::NoWay,
            // The tick's plan budget is spent (the option is on): the figure stands this tick
            // and its walk goes on when its turn comes (ours, PERF-01-STAGGER-18).
            crate::world::WalkPlan::Stand => return Walked::Moving,
            crate::world::WalkPlan::Step(d, code) => {
                let decoded = self
                    .figure(index)
                    .is_some_and(|f| !f.path_code.is_empty() && f.path_wish & 8 == 0);
                (d, code, decoded)
            }
        };
        if let Some(f) = self.figure_mut(index) {
            f.flags &= !(figure_flags::WALK_JOB_WAIT | figure_flags::IS_SWAPPING);
        }
        match self.check_step(index, d, code, decoded) {
            StepVerdict::Step(d) => {
                let code = self.figure(index).map_or(code, |f| f.path_code);
                self.take_step(index, d, code);
                Walked::Moving
            }
            StepVerdict::Wait(facing) => {
                let wait = self.rules.collision_wait_ticks;
                if let Some(f) = self.figure_mut(index) {
                    f.direction = facing;
                    f.countdown = wait;
                    f.countdown_carry = 0;
                    f.anim_length = wait;
                    f.anim_carry = 0;
                    f.flags |= figure_flags::WALK_JOB_WAIT;
                }
                Walked::Moving
            }
            StepVerdict::Swap(d, other) => {
                self.swap(index, other, d);
                Walked::Moving
            }
            StepVerdict::NoWay => Walked::NoWay,
        }
    }

    /// Swap walker `index` (stepping in `d`) with `other` (0x007693A0, codes 16..23): the cells are
    /// exchanged, each turns toward its new cell, an idle `other` steps aside for that one step
    /// (job 2 to the cell it now walks into), and both arm the step's time. The later figure in the
    /// pass skips its next turn so that the two stay in step.
    fn swap(&mut self, index: u16, other: u16, d: Direction) {
        if self.rooted(index) {
            return;
        }
        // Neither side of a swap may be a tower's shooter (RTS-01-13).
        if [index, other]
            .iter()
            .any(|i| self.figure(*i).is_some_and(Figure::is_immobile))
        {
            return;
        }
        let (Some(a), Some(b)) = (
            self.figure(index).map(|f| f.cell),
            self.figure(other).map(|f| f.cell),
        ) else {
            return;
        };
        if let Some(f) = self.figure_mut(index) {
            f.job.flags &= !job_flags::START_WALK;
            f.cell = b;
            f.direction = d;
        }
        let back = d.opposite();
        let mut aside = false;
        if let Some(g) = self.figure_mut(other) {
            g.cell = a;
            g.direction = back;
            g.flags &= !figure_flags::WALK_JOB_WAIT;
            aside = STEPS_ASIDE.contains(&g.job.id.0);
        }
        if aside {
            self.begin_step_aside(other, a);
        }
        self.arm_step(index);
        self.arm_step(other);
        for i in [index, other] {
            if let Some(f) = self.figure_mut(i) {
                f.flags |= figure_flags::IS_SWAPPING;
            }
        }
        if index < other {
            if let Some(g) = self.figure_mut(other) {
                g.flags |= figure_flags::REDO;
                g.job.flags |= job_flags::SKIP_ONCE;
            }
        }
    }

    /// Job 2 StepAside toward `to` (0x006DEE90 with 2, then the walk order 0x006E3660): pathing
    /// mode 1, walking mode 0, the plan, route and carries cleared, START_WALK set.
    fn begin_step_aside(&mut self, index: u16, to: Cell) {
        self.clear_route(index);
        if let Some(g) = self.figure_mut(index) {
            g.job.id = STEP_ASIDE;
            crate::world::enter_job_flags(g, STEP_ASIDE);
            g.job.walk_to = (to.x, to.y);
            g.job.pathing_mode = 1;
            g.job.walking_mode = 0;
            g.job.flags |= job_flags::START_WALK;
            g.path_code = PathCode::default();
            g.path_direction = Direction::default();
            g.path_wish = 0;
            g.path_wait = 0;
            g.countdown_carry = 0;
            g.anim_carry = 0;
        }
    }

    /// The end of job 2 (0x007693A0, case 2): a worker (kind 2) goes to job 1, a pet (kind 12) to
    /// 106, anyone else to 42.
    pub(crate) fn end_step_aside(&mut self, index: u16) {
        match self.figure(index).map(|f| f.job.task) {
            Some(2) => self.civilian_idle(index),
            Some(12) => {
                let dwell = self.jobs.dwell(PET_IDLE);
                if let Some(f) = self.figure_mut(index) {
                    f.job.id = PET_IDLE;
                    crate::world::enter_job_flags(f, PET_IDLE);
                    f.job.flags |= job_flags::CHECK_BATTLE;
                    f.countdown = dwell;
                    f.anim_length = dwell;
                    f.path_code = PathCode::default();
                }
            }
            _ => self.enter_idle(index),
        }
    }

    /// The renderer's guess of the step after the one in progress (0x006FE262): the next step of
    /// the stored plan; without one, for a walk to a point, the greedy probe toward the target
    /// (PATH-01-10); else the figure's facing.
    pub fn peek_next_direction(&self, index: u16) -> Direction {
        let Some(f) = self.figure(index) else {
            return Direction::default();
        };
        if !f.path_code.is_empty() {
            return f.path_code.next(f.path_direction).0;
        }
        let target = if matches!(f.job.pathing_mode, 2 | 3) && f.job.target.kind == 1 {
            self.figure(f.job.target.index).map(|t| t.cell)
        } else {
            Some(Cell::new(f.job.walk_to.0, f.job.walk_to.1))
        };
        target
            .and_then(|to| self.greedy_step(index, f.cell, to))
            .unwrap_or(f.direction)
    }

    /// The greedy first step from `from` toward `to` (0x006D4D76): by the octant of the target,
    /// up to three directions in order of preference; each must be open in the path bits and lead
    /// to a free searchable cell, and all but the first need the target at distance 2 or more.
    pub fn greedy_step(&self, index: u16, from: Cell, to: Cell) -> Option<Direction> {
        let candidates = greedy_order(from, to)?;
        let far = heuristic(from, to) >= 2;
        candidates
            .iter()
            .enumerate()
            .map(|(n, &d)| (n, Direction::new(d)))
            .find(|&(n, d)| {
                (n == 0 || far)
                    && self.grid.can_step(from, d)
                    && from.step(d).is_some_and(|c| {
                        let s = self.grid.size();
                        c.x > 0
                            && c.y > 0
                            && c.x < s.saturating_sub(1)
                            && c.y < s.saturating_sub(1)
                            && self.figure_at(c, index).is_none()
                    })
            })
            .map(|(_, d)| d)
    }
}

/// The preference order of the greedy probe (0x006D4D76): along an axis the axis direction, then
/// its two neighbours (`a`, `a - 1`, `a + 1`); in a quadrant the diagonal and the two axes, the
/// dominant axis first when it is more than twice the other.
fn greedy_order(from: Cell, to: Cell) -> Option<[u8; 3]> {
    use std::cmp::Ordering::{Equal, Greater, Less};
    let dx = i32::from(to.x) - i32::from(from.x);
    let dy = i32::from(to.y) - i32::from(from.y);
    // (axis along x, axis along y, diagonal) per quadrant.
    let quadrant = |x_axis: u8, y_axis: u8, diagonal: u8| {
        let (ax, ay) = (dx.abs(), dy.abs());
        if ax < ay {
            if 2 * ax < ay {
                [y_axis, diagonal, x_axis]
            } else {
                [diagonal, y_axis, x_axis]
            }
        } else if 2 * ay < ax {
            [x_axis, diagonal, y_axis]
        } else {
            [diagonal, x_axis, y_axis]
        }
    };
    let axis = |a: u8| [a, (a + 7) & 7, (a + 1) & 7];
    Some(match (dx.cmp(&0), dy.cmp(&0)) {
        (Greater, Greater) => quadrant(0, 6, 7),
        (Greater, Less) => quadrant(0, 2, 1),
        (Less, Less) => quadrant(4, 2, 3),
        (Less, Greater) => quadrant(4, 6, 5),
        (Equal, Greater) => axis(6),
        (Greater, Equal) => axis(0),
        (Equal, Less) => axis(2),
        (Less, Equal) => axis(4),
        (Equal, Equal) => return None,
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::job::JobTable;
    use crate::map::{cell_flags, MapGrid};
    use crate::stats::AttributeId;
    use crate::world::GridPlanner;

    fn world() -> World {
        let jobs = JobTable::from_millis(&[
            (JobId::WARRIOR_NOTHING, 500),
            (JobId::GOTO, 790),
            (STEP_ASIDE, 790),
        ]);
        World::new(MapGrid::flat(48), jobs)
    }

    fn figure(owner: u16, x: u16, y: u16) -> Figure {
        let mut f = Figure {
            owner,
            unit_id: 1,
            cell: Cell::new(x, y),
            ..Figure::default()
        };
        f.stats.get_mut(AttributeId::WalkSpeed).base = 100;
        f.stats.get_mut(AttributeId::Life).base = 50;
        f.stats.get_mut(AttributeId::Stamina).base = 50;
        f.job.id = JobId::WARRIOR_NOTHING;
        f.countdown = 3;
        f
    }

    fn run(w: &mut World, ticks: u32) {
        for _ in 0..ticks {
            w.step(&mut GridPlanner);
        }
    }

    /// No two standing figures ever share a cell.
    fn apart(w: &World) -> bool {
        let cells: Vec<Cell> = w
            .figures()
            .filter(|(_, f)| holds_cell(f))
            .map(|(_, f)| f.cell)
            .collect();
        let mut sorted = cells.clone();
        sorted.sort_unstable_by_key(|c| (c.x, c.y));
        sorted.dedup();
        sorted.len() == cells.len()
    }

    #[test]
    fn walkers_coming_head_on_swap_cells() {
        let mut w = world();
        w.insert(1, figure(1, 10, 20));
        w.insert(2, figure(1, 20, 20));
        w.order_walk(1, Cell::new(20, 20), false);
        w.order_walk(2, Cell::new(10, 20), false);
        let mut swapped = false;
        for _ in 0..200 {
            run(&mut w, 1);
            assert!(apart(&w), "two figures on one cell at tick {}", w.tick);
            swapped |= w
                .figures()
                .any(|(_, f)| f.has_flag(figure_flags::IS_SWAPPING));
        }
        assert!(swapped, "the two met and swapped");
        assert_eq!(w.figure(1).unwrap().cell, Cell::new(20, 20));
        assert_eq!(w.figure(2).unwrap().cell, Cell::new(10, 20));
    }

    #[test]
    fn an_idle_figure_in_the_way_steps_aside_and_idles_again() {
        let mut w = world();
        // A corridor one cell wide (the search walks around a figure when it can).
        for x in 8..=18 {
            w.grid.or_flags(Cell::new(x, 19), cell_flags::BLOCKED);
            w.grid.or_flags(Cell::new(x, 21), cell_flags::BLOCKED);
        }
        w.blocking_changed(Cell::new(8, 19), Cell::new(18, 21));
        w.insert(1, figure(1, 10, 20));
        let mut idle = figure(1, 13, 20);
        idle.countdown = 50;
        w.insert(2, idle);
        w.order_walk(1, Cell::new(16, 20), false);
        let mut aside = false;
        for _ in 0..120 {
            run(&mut w, 1);
            assert!(apart(&w));
            aside |= w.figure(2).unwrap().job.id == STEP_ASIDE;
        }
        assert!(aside, "the idle figure was swapped and stepped aside");
        assert_eq!(w.figure(1).unwrap().cell, Cell::new(16, 20));
        let other = w.figure(2).unwrap();
        assert_eq!(other.job.id, JobId::WARRIOR_NOTHING, "back to idle");
        assert_eq!(other.cell, Cell::new(12, 20), "it took the walker's cell");
    }

    #[test]
    fn a_figure_that_stays_put_is_walked_around() {
        let mut w = world();
        w.insert(1, figure(1, 10, 20));
        let mut worker = figure(1, 13, 20);
        worker.job.id = JobId::HIT_TARGET;
        worker.countdown = 1000;
        w.insert(2, worker);
        w.order_walk(1, Cell::new(16, 20), false);
        let mut visited = Vec::new();
        for _ in 0..120 {
            run(&mut w, 1);
            assert!(apart(&w));
            visited.push(w.figure(1).unwrap().cell);
        }
        assert_eq!(w.figure(1).unwrap().cell, Cell::new(16, 20));
        assert!(!visited.contains(&Cell::new(13, 20)));
        assert_eq!(w.figure(2).unwrap().cell, Cell::new(13, 20), "never pushed");
    }

    #[test]
    fn an_enemy_in_the_way_is_not_pushed() {
        let mut w = world();
        w.insert(1, figure(1, 10, 20));
        let mut foe = figure(2, 11, 20);
        foe.countdown = 1000;
        w.insert(2, foe);
        w.order_walk(1, Cell::new(11, 20), false);
        run(&mut w, 2);
        let me = w.figure(1).unwrap();
        assert_eq!(me.cell, Cell::new(10, 20));
        assert!(me.has_flag(figure_flags::WALK_JOB_WAIT));
        assert_eq!(me.countdown, w.rules.collision_wait_ticks - 1);
        assert_eq!(me.path_wait, 1);
        assert_eq!(me.direction, Direction::new(0));
        assert_eq!(w.figure(2).unwrap().cell, Cell::new(11, 20));
    }

    /// 0x006D26FB (round 2 rest239): an ordinary walker held by a hard blocker (an enemy or
    /// the avatar) waits ten times and then answers 0xFF: the walk fails, the figure stays on
    /// its cell and goes idle with the no-way flag. (The scripted Goto re-plan at the tenth
    /// wait is the documented CUTSCENE-01-18 extension below.)
    #[test]
    fn an_ordinary_walk_gives_up_after_ten_hard_blocker_waits() {
        let mut w = world();
        for x in 8..=18 {
            w.grid.or_flags(Cell::new(x, 19), cell_flags::BLOCKED);
            w.grid.or_flags(Cell::new(x, 21), cell_flags::BLOCKED);
        }
        w.blocking_changed(Cell::new(8, 19), Cell::new(18, 21));
        w.insert(1, figure(1, 10, 20));
        let mut foe = figure(2, 11, 20);
        foe.countdown = 60_000;
        w.insert(2, foe);
        w.order_walk(1, Cell::new(16, 20), false);
        run(&mut w, 80);
        let me = w.figure(1).unwrap();
        assert_eq!(
            me.cell,
            Cell::new(10, 20),
            "it never stepped onto the enemy"
        );
        assert_eq!(me.job.id, JobId::WARRIOR_NOTHING, "the walk ended");
        assert!(
            me.has_flag(figure_flags::NO_WAY_TO_TARGET),
            "the engine's 0xFF leaves the no-way flag on the failed walk"
        );
    }

    /// CUTSCENE-01-18: a script's `Goto` that an avatar holds up for the ten waits re-plans
    /// instead of giving up, and the mark survives the switch from the pending record to the
    /// running job (it sits outside the entering job's clear mask).
    #[test]
    fn a_script_goto_re_plans_after_the_ten_waits_instead_of_giving_up() {
        let mut w = world();
        // A corridor one cell wide, so no route goes round the blocker.
        for x in 8..=18 {
            w.grid.or_flags(Cell::new(x, 19), cell_flags::BLOCKED);
            w.grid.or_flags(Cell::new(x, 21), cell_flags::BLOCKED);
        }
        w.blocking_changed(Cell::new(8, 19), Cell::new(18, 21));
        w.insert(1, figure(1, 10, 20));
        let mut avatar = figure(1, 11, 20);
        avatar.job.task = KIND_AVATAR;
        avatar.countdown = 60_000;
        w.insert(2, avatar);
        w.order_walk(1, Cell::new(16, 20), false);
        if let Some(f) = w.figure_mut(1) {
            f.next_job.flags |= job_flags::SCRIPT_GOTO;
        }
        // Ten waits of four ticks: the engine gives up here (0x006D26FB, 0xFF).
        run(&mut w, 60);
        let me = w.figure(1).unwrap();
        assert_eq!(me.cell, Cell::new(10, 20), "still held up by the avatar");
        assert_ne!(
            me.job.id,
            JobId::WARRIOR_NOTHING,
            "the script walk went idle instead of re-planning"
        );
        assert!(
            me.job.flags & job_flags::SCRIPT_GOTO != 0,
            "the script mark outlived the job switch"
        );
        // The avatar steps out of the corridor; the walk carries on to its cell.
        w.figure_mut(2).unwrap().cell = Cell::new(20, 20);
        run(&mut w, 200);
        let me = w.figure(1).unwrap();
        assert_eq!(me.cell, Cell::new(16, 20), "the script walk arrived");
        assert_eq!(me.job.id, JobId::WARRIOR_NOTHING, "and idled");
    }

    /// The avatar is a hard blocker (CUTSCENE-01-18: the avatar is one; PATH-01-T5, 0x006D26FB
    /// line 62: an occupant that is an enemy or whose job kind is 10 (0x00679DA0, the current job
    /// record's kind byte) is waited for ten times - answer 8, a wait - and at the tenth the plan
    /// and the route are dropped and the answer is 0xFF; it is never swapped). The engine gives the
    /// avatar that kind at creation (FIG-STAT.md:476). A **fresh** avatar used to be built with
    /// kind 0 (only a loaded one got it from its record), so the step check took it for an idle
    /// friend of a pushable job (0x006E3D30) and swapped cells with it: the NPC walked onto the
    /// avatar's cell and pushed the avatar onto its own. On the base this test fails first at
    /// `avatar.job.task` (it reads 0); with that assert commented out the base run shows the NPC on
    /// the avatar's cell (11, 20) and the avatar on (10, 20) with job 2 (StepAside).
    #[test]
    fn an_npc_never_pushes_the_avatar_off_its_cell() {
        let mut w = world();
        // A corridor one cell wide: no route round the avatar.
        for x in 8..=18 {
            w.grid.or_flags(Cell::new(x, 19), cell_flags::BLOCKED);
            w.grid.or_flags(Cell::new(x, 21), cell_flags::BLOCKED);
        }
        w.blocking_changed(Cell::new(8, 19), Cell::new(18, 21));
        // The player's avatar exactly as the game creates one.
        let avatar = crate::units::UnitCatalog::default().build_avatar(
            &crate::avatar::AvatarChoice::default(),
            &crate::avatar::StarterKit::default(),
            Cell::new(11, 20),
        );
        assert_eq!(
            avatar.job.task, KIND_AVATAR,
            "creation marks the avatar with kind 10"
        );
        let home = avatar.cell;
        w.insert(2, avatar);
        w.start_idle(2);
        w.insert(1, figure(1, 10, 20));
        w.order_walk(1, Cell::new(16, 20), false);
        for _ in 0..120 {
            run(&mut w, 1);
            assert_ne!(
                w.figure(1).unwrap().cell,
                home,
                "the NPC stood on the avatar's cell"
            );
        }
        assert_eq!(
            w.figure(2).unwrap().cell,
            home,
            "the avatar stands where it was - it is not pushed aside"
        );
        assert_ne!(
            w.figure(2).unwrap().job.id,
            STEP_ASIDE,
            "the avatar stepped aside"
        );
        assert_ne!(
            w.figure(1).unwrap().cell,
            Cell::new(16, 20),
            "the NPC walked through the avatar to its target"
        );
    }

    /// The other half of the owner's report (r65): a **standing** avatar is never pushed, but the
    /// avatar **walking** into an idle friend of a pushable job (0x006E3D30) swaps cells with it
    /// (0x006D3117 + the handler's code `d + 0x10`): the friend takes the avatar's cell and steps
    /// aside, the avatar carries on to its target. That is "the other figures evading them"; the
    /// step check has no branch that moves the avatar out of a walker's way (PATH-01-T5).
    #[test]
    fn the_avatar_walking_pushes_an_idle_friend_aside() {
        let mut w = world();
        // A corridor one cell wide, so the walk cannot go round the friend.
        for x in 8..=18 {
            w.grid.or_flags(Cell::new(x, 19), cell_flags::BLOCKED);
            w.grid.or_flags(Cell::new(x, 21), cell_flags::BLOCKED);
        }
        w.blocking_changed(Cell::new(8, 19), Cell::new(18, 21));
        let mut avatar = crate::units::UnitCatalog::default().build_avatar(
            &crate::avatar::AvatarChoice::default(),
            &crate::avatar::StarterKit::default(),
            Cell::new(10, 20),
        );
        avatar.cell = Cell::new(10, 20);
        w.insert(1, avatar);
        w.start_idle(1);
        let mut friend = figure(1, 13, 20);
        friend.countdown = 50;
        w.insert(2, friend);
        w.order_walk(1, Cell::new(16, 20), false);
        let mut moved = false;
        for _ in 0..120 {
            run(&mut w, 1);
            assert!(apart(&w), "two figures on one cell at tick {}", w.tick);
            moved |= w.figure(2).unwrap().cell != Cell::new(13, 20);
        }
        assert!(moved, "the idle friend gave way");
        assert_eq!(
            w.figure(1).unwrap().cell,
            Cell::new(16, 20),
            "the avatar arrived"
        );
        let friend = w.figure(2).unwrap();
        assert_eq!(friend.cell, Cell::new(12, 20), "it took the avatar's cell");
        assert_eq!(friend.job.id, JobId::WARRIOR_NOTHING, "and idled again");
    }

    /// r66 (owner 11-15): the avatar walking through a crowd of idle owned units reaches its
    /// goal without ever being displaced off its path - each tick it is on the same cell or one
    /// step nearer the goal, and the crowd gives way (0x006D3117 swap, 0x006E3A90 step aside).
    #[test]
    fn a_walking_avatar_goes_through_a_crowd_of_idle_owned_units() {
        let mut w = world();
        let avatar = crate::units::UnitCatalog::default().build_avatar(
            &crate::avatar::AvatarChoice::default(),
            &crate::avatar::StarterKit::default(),
            Cell::new(10, 20),
        );
        w.insert(1, avatar);
        w.start_idle(1);
        let mut n = 2u16;
        for x in 14..18 {
            for y in 19..22 {
                let mut friend = figure(1, x, y);
                friend.countdown = 5000;
                w.insert(n, friend);
                n += 1;
            }
        }
        let goal = Cell::new(24, 20);
        w.order_walk(1, goal, false);
        let mut last = w.figure(1).unwrap().cell;
        for _ in 0..400 {
            run(&mut w, 1);
            assert!(apart(&w), "two figures on one cell at tick {}", w.tick);
            let now = w.figure(1).unwrap().cell;
            assert!(
                heuristic(now, goal) <= heuristic(last, goal),
                "the avatar went from {last:?} to {now:?}, away from its goal"
            );
            assert_ne!(
                w.figure(1).unwrap().job.id,
                STEP_ASIDE,
                "the avatar was pushed aside"
            );
            last = now;
        }
        assert_eq!(last, goal, "the avatar arrived");
    }

    /// r66 live repro (scenario `crowd_avatar_r66`, D): a right-click walk through idle
    /// **neutral** townspeople (owner 0) and idle owned units ended after one swap, the avatar
    /// idle in the middle of the crowd with its goal 7 cells on. The headless world must carry
    /// the avatar through the same crowd.
    #[test]
    fn a_walking_avatar_goes_through_idle_neutrals_and_owned_units() {
        let mut w = world();
        let avatar = crate::units::UnitCatalog::default().build_avatar(
            &crate::avatar::AvatarChoice::default(),
            &crate::avatar::StarterKit::default(),
            Cell::new(20, 10),
        );
        w.insert(1, avatar);
        w.start_idle(1);
        let mut n = 2u16;
        // 8 neutrals and 6 owned units in a block on the line, as the scenario spawns them.
        for (owner, count, row) in [(0u16, 4u16, 20u16), (0, 4, 22), (1, 6, 24)] {
            for k in 0..count {
                let mut f = figure(owner, 19 + k % 3, row + k / 3);
                f.countdown = 5000;
                w.insert(n, f);
                n += 1;
            }
        }
        let goal = Cell::new(20, 28);
        w.order_walk(1, goal, false);
        let mut idle_at = None;
        for _ in 0..600 {
            run(&mut w, 1);
            assert!(apart(&w), "two figures on one cell at tick {}", w.tick);
            let me = w.figure(1).unwrap();
            if me.job.id != JobId::GOTO && idle_at.is_none() {
                idle_at = Some((w.tick, me.cell, me.job.id));
            }
        }
        assert_eq!(w.figure(1).unwrap().cell, goal, "stopped: {idle_at:?}");
    }

    /// The exact crowd of scenario `crowd_avatar_r66` D (cells read from its log): a wall of idle
    /// neutrals three wide with a second row behind it, and six idle owned units further on.
    #[test]
    fn the_avatar_crosses_the_scenarios_crowd_wall() {
        let mut w = world();
        let avatar = crate::units::UnitCatalog::default().build_avatar(
            &crate::avatar::AvatarChoice::default(),
            &crate::avatar::StarterKit::default(),
            Cell::new(20, 10),
        );
        w.insert(1, avatar);
        w.start_idle(1);
        let cells = [
            (0u16, 20u16, 20u16),
            (0, 19, 19),
            (0, 20, 19),
            (0, 21, 19),
            (0, 19, 21),
            (0, 20, 21),
            (0, 21, 21),
            (0, 20, 22),
            (1, 21, 24),
            (1, 22, 24),
            (1, 20, 24),
            (1, 21, 25),
            (1, 22, 25),
            (1, 20, 25),
        ];
        for (n, (owner, x, y)) in cells.into_iter().enumerate() {
            let mut f = figure(owner, x, y);
            f.countdown = 5000;
            w.insert(n as u16 + 2, f);
        }
        let goal = Cell::new(20, 26);
        w.order_walk(1, goal, false);
        let mut log = Vec::new();
        for _ in 0..800 {
            run(&mut w, 1);
            let me = w.figure(1).unwrap();
            if log.last() != Some(&(me.cell, me.job.id)) {
                log.push((me.cell, me.job.id));
            }
        }
        assert_eq!(
            w.figure(1).unwrap().cell,
            goal,
            "stopped; the avatar's cells and jobs: {log:?}"
        );
    }

    /// r66 deviation (owner 2026-11-15: "the avatar tried to walk through a crowd and gets pushed
    /// away; the crowd should evade, owned units included"): the avatar's search does not
    /// charge the cells of idle figures that would give way (the swappable jobs, not enemies),
    /// so it keeps its line and the crowd steps aside. On the base the occupant cost of 10..50
    /// bends the avatar's route round every idle figure in front of it (live repro
    /// `crowd_avatar_r66` B: (186,299) -> (185,298) -> (184,299) ...).
    #[test]
    fn the_avatar_keeps_its_line_through_an_idle_crowd() {
        let mut w = world();
        let avatar = crate::units::UnitCatalog::default().build_avatar(
            &crate::avatar::AvatarChoice::default(),
            &crate::avatar::StarterKit::default(),
            Cell::new(10, 20),
        );
        w.insert(1, avatar);
        w.start_idle(1);
        let mut n = 2u16;
        // A block of idle friends and neutrals right on the line, 3 rows of 3.
        for x in 14..17 {
            for (owner, y) in [(1u16, 19u16), (0, 20), (1, 21)] {
                let mut f = figure(owner, x, y);
                f.countdown = 5000;
                w.insert(n, f);
                n += 1;
            }
        }
        let goal = Cell::new(24, 20);
        w.order_walk(1, goal, false);
        let mut off_line = None;
        for _ in 0..400 {
            run(&mut w, 1);
            assert!(apart(&w), "two figures on one cell at tick {}", w.tick);
            let me = w.figure(1).unwrap();
            if me.cell.y != 20 && off_line.is_none() {
                off_line = Some((w.tick, me.cell));
            }
        }
        assert_eq!(w.figure(1).unwrap().cell, goal, "arrived");
        assert_eq!(off_line, None, "the avatar was bent off its line");
    }

    #[test]
    fn a_wall_built_across_a_stored_plan_is_walked_around() {
        let mut w = world();
        w.insert(1, figure(1, 10, 20));
        w.order_walk(1, Cell::new(17, 20), false);
        run(&mut w, 2);
        assert!(
            !w.figure(1).unwrap().path_code.is_empty(),
            "a plan is stored"
        );
        // A wall at x = 13 from y = 15 to 25 (a building placed after the plan was made).
        for y in 15..=25 {
            w.grid.or_flags(Cell::new(13, y), cell_flags::BLOCKED);
        }
        w.blocking_changed(Cell::new(13, 15), Cell::new(13, 25));
        let mut cells = Vec::new();
        for _ in 0..200 {
            run(&mut w, 1);
            cells.push(w.figure(1).unwrap().cell);
        }
        assert!(cells.iter().all(|c| c.x != 13 || !(15..=25).contains(&c.y)));
        assert_eq!(w.figure(1).unwrap().cell, Cell::new(17, 20));
    }

    #[test]
    fn a_closed_wall_splits_the_sector() {
        let mut w = world();
        let (a, b) = (Cell::new(5, 5), Cell::new(40, 5));
        assert_eq!(w.grid.sector(a), w.grid.sector(b));
        for y in 0..48 {
            w.grid.or_flags(Cell::new(20, y), cell_flags::BLOCKED);
        }
        w.blocking_changed(Cell::new(20, 0), Cell::new(20, 47));
        assert_ne!(w.grid.sector(a), w.grid.sector(b), "no way across");
        assert_ne!(w.grid.sector(a), 0);
        assert_ne!(w.grid.sector(b), 0);
        w.insert(1, figure(1, 5, 5));
        w.order_walk(1, b, false);
        run(&mut w, 5);
        assert!(w
            .figure(1)
            .unwrap()
            .has_flag(figure_flags::NO_WAY_TO_TARGET));
        // Opening a gap joins the two again.
        if let Some(c) = w.grid.cell(Cell::new(20, 30)).copied() {
            w.grid.set_dynamic(
                Cell::new(20, 30),
                c.flags & !cell_flags::BLOCKED,
                c.sector,
                0,
            );
        }
        w.blocking_changed(Cell::new(20, 30), Cell::new(20, 30));
        assert_eq!(w.grid.sector(a), w.grid.sector(b));
    }

    /// A cell blocked after the load has no sector, as a blocked cell of the load has none
    /// (0x0074D480 -> 0x0074E250 writes 0 into the blocked cell's own sector): the coarse graph
    /// rebuilt from the grid then holds no live one-cell leaf inside a building's footprint, and
    /// no route runs through one (RTS-01-65).
    #[test]
    fn a_cell_blocked_after_the_load_has_no_sector_and_no_coarse_leaf() {
        let mut w = world();
        let (lo, hi) = (Cell::new(20, 20), Cell::new(22, 22));
        for y in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                w.grid.or_flags(Cell::new(x, y), cell_flags::BLOCKED);
            }
        }
        w.blocking_changed(lo, hi);
        for y in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                assert_eq!(w.grid.sector(Cell::new(x, y)), 0, "blocked ({x},{y})");
            }
        }
        // No one-cell leaf over a blocked cell is a live node of the graph.
        for n in w.quads.nodes() {
            if n.size == 1 && !w.grid.passable(Cell::new(n.x, n.y)) {
                assert_eq!(n.sector, 0, "a live leaf at ({},{})", n.x, n.y);
            }
        }
        // The ring round the footprint keeps the one region of the open ground.
        assert_eq!(
            w.grid.sector(Cell::new(19, 19)),
            w.grid.sector(Cell::new(5, 5))
        );
    }

    #[test]
    fn a_crowd_crossing_paths_never_shares_a_cell() {
        let mut w = world();
        // Two columns of five walk through each other, rows offset.
        for i in 0..5u16 {
            w.insert(1 + i, figure(1, 8, 16 + 2 * i));
            w.insert(10 + i, figure(1, 30, 17 + 2 * i));
        }
        for i in 0..5u16 {
            w.order_walk(1 + i, Cell::new(30, 26 - 2 * i), false);
            w.order_walk(10 + i, Cell::new(8, 25 - 2 * i), false);
        }
        for _ in 0..600 {
            run(&mut w, 1);
            assert!(apart(&w), "two figures on one cell at tick {}", w.tick);
        }
        for i in 0..5u16 {
            assert_eq!(w.figure(1 + i).unwrap().cell, Cell::new(30, 26 - 2 * i));
            assert_eq!(w.figure(10 + i).unwrap().cell, Cell::new(8, 25 - 2 * i));
        }
    }

    #[test]
    fn the_peek_reads_the_stored_plan_then_probes() {
        let mut w = world();
        w.insert(1, figure(1, 10, 20));
        w.order_walk(1, Cell::new(20, 20), false);
        run(&mut w, 1);
        let f = w.figure(1).unwrap().clone();
        assert_eq!(
            w.peek_next_direction(1),
            f.path_code.next(f.path_direction).0
        );
        // Without a plan the greedy probe aims at the target.
        if let Some(f) = w.figure_mut(1) {
            f.path_code = PathCode::default();
        }
        assert_eq!(w.peek_next_direction(1), Direction::new(0));
    }

    #[test]
    fn the_greedy_order_follows_the_octant() {
        let at = Cell::new(10, 10);
        // Steep toward +y: the axis first, then the diagonal, then the other axis.
        assert_eq!(greedy_order(at, Cell::new(11, 15)), Some([6, 7, 0]));
        // Shallow: the diagonal first.
        assert_eq!(greedy_order(at, Cell::new(12, 13)), Some([7, 6, 0]));
        assert_eq!(greedy_order(at, Cell::new(15, 11)), Some([0, 7, 6]));
        assert_eq!(greedy_order(at, Cell::new(13, 12)), Some([7, 0, 6]));
        assert_eq!(greedy_order(at, Cell::new(10, 4)), Some([2, 1, 3]));
        assert_eq!(greedy_order(at, Cell::new(4, 10)), Some([4, 3, 5]));
        assert_eq!(greedy_order(at, Cell::new(10, 14)), Some([6, 5, 7]));
        assert_eq!(greedy_order(at, Cell::new(14, 10)), Some([0, 7, 1]));
        assert_eq!(greedy_order(at, Cell::new(5, 7)), Some([3, 4, 2]));
        assert_eq!(greedy_order(at, at), None);
    }
}

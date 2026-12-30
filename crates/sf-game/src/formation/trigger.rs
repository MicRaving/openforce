// SPDX-License-Identifier: GPL-3.0-or-later
//! The formation object at work (FORMATION-01-02 .. -08): making and leaving a formation, the
//! once-a-tick trigger that lays the slots out and moves the leader, and the turn of a member
//! that steers it to its slot.
//!
//! src: command 0xFC8 -> 0x006FB41E; AddFigure 0x0070A4D6; RemoveFigure 0x00710244; dissolve
//! 0x0070CE65; layout 0x0070A76F; trigger 0x007117E6; pace 0x0070EC6D; member turn 0x00711CB9;
//! the figure pass that calls it 0x006F14B0; the battle check's guard 0x0075AECF [decomp].

use super::shapes::{self, Pool};
use super::{flag, kind, Formation, Member, INITIAL_HEADING};
use crate::direction::Direction;
use crate::figure::{figure_flags, Cell};
use crate::job::{job_flags, JobId, JobRecord};
use crate::path::{heuristic, Search, SearchResult};
use crate::walk::{step_timing, StepInput};
use crate::world::World;

/// The jobs that count as walking when the pace is worked out (the filter 0x006E3DE0).
const WALKING_JOBS: [u16; 50] = [
    2, 6, 8, 9, 13, 15, 16, 17, 22, 24, 27, 29, 33, 36, 38, 39, 45, 49, 53, 55, 58, 61, 66, 72, 73,
    77, 79, 80, 84, 86, 88, 89, 91, 93, 96, 99, 100, 102, 107, 110, 125, 127, 129, 132, 133, 139,
    141, 144, 145, 146,
];

/// The members run while the formation's pace is under this many ticks a step (0x00711CB9).
const RUN_BELOW_PACE: u8 = 8;
/// How far the search for a free cell looks (0x0070C576: rings up to 20).
const SEARCH_RINGS: u16 = 20;
/// The job ids at which a member is left alone: 0x44 and 0x45 (0x006E07F0).
const LEFT_ALONE: [u16; 2] = [0x44, 0x45];
/// Under this distance (the octagonal estimate, 0x0070EE40 to the target) the leader walks
/// straight at its target and the saved quad route is dropped (0x00721B30: `< 0x13`).
const NEAR_TARGET: u32 = 0x13;
/// The fewest nodes a route keeps for a waypoint; a shorter one is dropped and the target
/// itself is walked to (0x007218E0: fewer than four entries).
const ROUTE_MIN: usize = 4;

fn walking_job(job: JobId) -> bool {
    WALKING_JOBS.contains(&job.0)
}

/// The cell `offset` (16.16 cells) from `leader`, each coordinate rounded half away from zero
/// (0x00711CB9), added in 16 bits.
fn slot_cell(leader: (u16, u16), offset: (i32, i32)) -> Cell {
    let round = |v: i32| {
        if v < 0 {
            (v - 0x8000) / 0x1_0000
        } else {
            (v + 0x8000) / 0x1_0000
        }
    };
    Cell::new(
        leader.0.wrapping_add(round(offset.0) as u16),
        leader.1.wrapping_add(round(offset.1) as u16),
    )
}

impl Formation {
    /// The cell a member's slot lies on now: the leader's cell plus the member's turned offset.
    pub fn slot_cell(&self, fig: u16) -> Option<Cell> {
        self.members
            .get(&fig)
            .map(|m| slot_cell(self.leader, m.offset))
    }
}

impl World {
    /// A formation by id.
    pub fn formation(&self, id: u16) -> Option<&Formation> {
        self.formations.get(id)
    }

    /// The unit class byte of a figure (`Units.Type`, 0 without a unit table). The battle AI's
    /// spell filters read it as the small-unit test (`0x006FEB2B`: at most 30, FIG-JOB-T3b).
    pub(crate) fn unit_class(&self, fig: u16) -> u8 {
        let Some(unit) = self.figure(fig).map(|f| f.unit_id) else {
            return 0;
        };
        self.units
            .as_ref()
            .and_then(|u| u.unit(unit))
            .map_or(0, |d| d.unit_type)
    }

    /// The formation all of `group` belong to, when the group is exactly its members
    /// (0x0070F70F / 0x0070F406).
    pub fn group_formation(&self, group: &[u16]) -> Option<u16> {
        let mut found: Option<u16> = None;
        for &fig in group {
            let id = self.figure(fig)?.formation;
            if id == 0 || found.is_some_and(|f| f != id) {
                return None;
            }
            if !self.formations.get(id)?.members.contains_key(&fig) {
                return None;
            }
            found = Some(id);
        }
        let id = found?;
        (self.formations.get(id)?.members.len() == group.len()).then_some(id)
    }

    /// The kind of the formation a selection is, for the buttons (0x0096774B): `None` unless the
    /// group is one whole formation that walks as one.
    pub fn group_formation_kind(&self, group: &[u16]) -> Option<u8> {
        let f = self.formations.get(self.group_formation(group)?)?;
        (!f.has_flag(flag::TEMPORARY)).then_some(f.kind)
    }

    /// Whether the figure's formation has reached its target (0x0070FA4C); true for a figure in
    /// none.
    pub fn formation_arrived(&self, id: u16) -> bool {
        self.formations.get(id).is_none_or(Formation::arrived)
    }

    /// Command 0xFC8 (0x006FB41E), the formation buttons: a selection that is not a formation
    /// becomes one of `kind`; one that is changes its kind and lays the slots out again. Returns
    /// whether anything was done.
    ///
    /// The figures that join are the group's, except those on tasks 10 (the avatar) and 12; a
    /// figure that is not hero-like (tasks 9..=12) is stopped. Fewer than two joiners make no
    /// formation (the engine would make a one-member formation of an avatar and a unit; the
    /// buttons are only offered for more than one figure).
    pub fn toggle_formation(&mut self, group: &[u16], shape: u8) -> bool {
        if !(kind::LOOSE..=kind::BLOCK).contains(&shape) {
            return false;
        }
        if let Some(id) = self.group_formation(group) {
            // ClearFlag: the kind changes, the formation lays itself out again (0x0070C156).
            if let Some(f) = self.formations.get_mut(id) {
                f.kind = shape;
                f.flags &= !flag::ACTIVE;
                f.flags |= flag::RESHAPE;
            }
            return true;
        }
        let joiners: Vec<u16> = group
            .iter()
            .copied()
            .filter(|&i| {
                self.figure(i).is_some_and(|f| {
                    !f.is_free()
                        && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                        && f.job.task != 12
                        && f.job.task != 10
                        && !f.is_immobile()
                })
            })
            .collect();
        if joiners.len() < 2 {
            return false;
        }
        let Some(id) = self.formations.create(shape) else {
            return false;
        };
        for fig in joiners {
            let hero_like = self
                .figure(fig)
                .is_some_and(|f| (9..=12).contains(&f.job.task));
            if !hero_like {
                self.stop_figure(fig);
            }
            if self.figure(fig).is_some_and(|f| f.formation != 0) {
                self.leave_formation(fig);
            }
            self.add_to_formation(fig, id);
        }
        true
    }

    /// Stop a figure that walks or idles (job 3 in the engine: the order is dropped, the figure
    /// stands).
    fn stop_figure(&mut self, fig: u16) {
        let Some(f) = self.figure_mut(fig) else {
            return;
        };
        f.next_job = JobRecord::default();
        let walking = walking_job(f.job.id) && f.job.id != JobId::WARRIOR_NOTHING;
        if walking {
            self.enter_idle(fig);
        }
    }

    /// AddFigure (0x0070A4D6): a member with no slot yet; its next job no longer runs.
    pub(crate) fn add_to_formation(&mut self, fig: u16, id: u16) {
        // A tower's shooter joins no formation, whoever asks (RTS-01-13).
        if self
            .figure(fig)
            .is_some_and(crate::figure::Figure::is_immobile)
        {
            return;
        }
        if let Some(f) = self.formations.get_mut(id) {
            f.members.insert(fig, Member::default());
        }
        if let Some(f) = self.figure_mut(fig) {
            f.formation = id;
        }
        // AddFigure clears the run flag (0x0070A4D6 -> 0x006B6F80 with 0): the figure's own job.
        self.set_run(fig, false);
    }

    /// A figure left to itself (0x00710244 for one, the rest of 0x0070CE65): no formation, the
    /// walk modifier at -10, the run flag set (0x006B6F80 with 1, on the figure's own job).
    fn release_figure(&mut self, fig: u16) {
        if let Some(f) = self.figure_mut(fig) {
            f.formation = 0;
            f.formation_walk_modifier = -10;
        }
        self.set_run(fig, true);
    }

    /// RemoveFigure (0x00710244): a figure leaves its formation. The last two leave together; a
    /// kind other than the loose one lays out again for the rest.
    pub fn leave_formation(&mut self, fig: u16) {
        let Some(id) = self.figure(fig).map(|f| f.formation).filter(|&i| i != 0) else {
            return;
        };
        let Some(f) = self.formations.get_mut(id) else {
            if let Some(f) = self.figure_mut(fig) {
                f.formation = 0;
            }
            return;
        };
        f.members.remove(&fig);
        let left: Vec<u16> = f.members.keys().copied().collect();
        let (shape, flags) = (f.kind, f.flags);
        self.release_figure(fig);
        match left.len() {
            0 => {
                self.formations.map.remove(&id);
                self.formation_assaults.remove(&id);
            }
            1 => {
                for last in left {
                    self.release_figure(last);
                }
                self.formations.map.remove(&id);
                self.formation_assaults.remove(&id);
            }
            _ => {
                if shape != kind::LOOSE && flags & flag::TEMPORARY == 0 {
                    if let Some(f) = self.formations.get_mut(id) {
                        f.flags &= !flag::ACTIVE;
                    }
                }
            }
        }
    }

    /// FormationWalk (0x0070EACC): the formation walks to `to`; the stored grid plan is cleared
    /// (the next step searches a new leg) and the walking mode kept. The quad node route is not
    /// dropped here: the engine keeps it, and the trigger lets go of it once the leader's leaf is
    /// no longer on it (0x00721B30).
    pub fn formation_walk(&mut self, id: u16, to: Cell, mode: u8) {
        // A plain walk does not fight (FORMATION-01-07); the attack-move marks it again after.
        self.formation_assaults.remove(&id);
        if let Some(f) = self.formations.get_mut(id) {
            f.target = (to.x, to.y);
            f.path = Default::default();
            f.mode = mode;
        }
    }

    /// The cell the formation's leader stands on (0x0070EE40); a formation that has none yet is
    /// given the nearest usable cell to where it would start.
    pub fn formation_leader(&mut self, id: u16) -> Option<Cell> {
        let f = self.formations.get(id)?;
        let leader = Cell::new(f.leader.0, f.leader.1);
        if self.grid.sector(leader) != 0 {
            return Some(leader);
        }
        let first = *f.members.keys().next_back()?;
        let sector = self.figure(first).map_or(0, |m| self.grid.sector(m.cell));
        let found = self.free_cell_near(f.leader, sector, |_| true)?;
        self.formations.get_mut(id)?.leader = found;
        Some(Cell::new(found.0, found.1))
    }

    /// The first cell on `from` or on the rings around it (0x0070C576: up to 20, each ring walked
    /// along its four sides) that lies on the map in `sector` and passes `accept`.
    fn free_cell_near(
        &self,
        from: (u16, u16),
        sector: u16,
        accept: impl Fn(Cell) -> bool,
    ) -> Option<(u16, u16)> {
        let size = self.grid.size();
        let on_map =
            |x: u16, y: u16| x < size && y < size && self.grid.sector(Cell::new(x, y)) == sector;
        // The place asked for is kept when it is on the map in the right sector, whatever stands
        // there; only the cells found around it must also pass `accept`.
        if on_map(from.0, from.1) {
            return Some(from);
        }
        let usable = |x: u16, y: u16| on_map(x, y) && accept(Cell::new(x, y));
        let (cx, cy) = from;
        for r in 1..=SEARCH_RINGS {
            for k in 1..=r * 2 {
                let (x, y) = (cx.wrapping_add(r), cy.wrapping_add(r).wrapping_sub(k));
                if usable(x, y) {
                    return Some((x, y));
                }
            }
            for k in 1..=r * 2 {
                let (x, y) = (cx.wrapping_add(r).wrapping_sub(k), cy.wrapping_sub(r));
                if usable(x, y) {
                    return Some((x, y));
                }
            }
            for k in 1..=r * 2 {
                let (x, y) = (cx.wrapping_sub(r), cy.wrapping_sub(r).wrapping_add(k));
                if usable(x, y) {
                    return Some((x, y));
                }
            }
            for k in 1..=r * 2 {
                let (x, y) = (cx.wrapping_sub(r).wrapping_add(k), cy.wrapping_add(r));
                if usable(x, y) {
                    return Some((x, y));
                }
            }
        }
        None
    }

    // ----- the trigger -------------------------------------------------------------------------

    /// The formation trigger (stage 2 of the tick, 0x007117E6): every formation with members lays
    /// itself out when it is not active, counts its pace down and, at zero, takes the next step
    /// toward its target.
    pub(crate) fn step_formations(&mut self) {
        if self.formations.is_empty() {
            return;
        }
        let ids: Vec<u16> = self.formations.map.keys().copied().collect();
        for id in ids {
            // A member that died or left the world leaves the formation.
            let gone: Vec<u16> = self
                .formations
                .get(id)
                .map(|f| {
                    f.members
                        .keys()
                        .copied()
                        .filter(|&m| {
                            self.figure(m).is_none_or(|fig| {
                                fig.is_free()
                                    || fig.formation != id
                                    || fig.has_flag(figure_flags::DEAD)
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            for m in gone {
                self.leave_formation(m);
            }
            let Some(f) = self.formations.get(id) else {
                continue;
            };
            if f.members.is_empty() {
                continue;
            }
            if !f.has_flag(flag::ACTIVE) && !self.lay_out(id) {
                // A shape that cannot be laid out ends this tick's pass, as the engine's does.
                break;
            }
            // A march that fights (ours, FORMATION-01-11): the leader waits for its members.
            if self.formation_assault_waits(id) {
                continue;
            }
            let Some(f) = self.formations.get_mut(id) else {
                continue;
            };
            f.countdown = f.countdown.saturating_sub(1);
            if f.countdown != 0 || f.target.0 == 0 || f.arrived() {
                continue;
            }
            self.formation_step(id);
        }
    }

    /// One step of the leader toward the target (the body of 0x007117E6).
    fn formation_step(&mut self, id: u16) {
        let Some(dir) = self.formation_direction(id) else {
            // No way: the formation stays where it is.
            if let Some(f) = self.formations.get_mut(id) {
                f.target = f.leader;
            }
            return;
        };
        let Some(mut f) = self.formations.map.remove(&id) else {
            return;
        };
        // The walk history takes the direction, the members' offsets turn with it.
        f.history.pop_front();
        f.history.push_back(dir);
        self.turn_offsets(&mut f);
        f.heading = dir;
        if dir != f.last_step {
            f.last_step = dir;
            f.heading = self.average_facing(&f);
        }
        let (dx, dy) = Direction::new(dir).delta();
        f.leader = (
            f.leader.0.wrapping_add(dx as u16),
            f.leader.1.wrapping_add(dy as u16),
        );
        let pace = self.pace_of(&mut f);
        self.formations.pace = pace as u8;
        f.countdown = u16::from(pace as u8);
        self.formations.map.insert(id, f);
    }

    /// The next direction of the leader's route (CGdAStar::FormationPath, 0x00721B30): the stored
    /// grid plan, else a search toward the route's waypoint — or at the target itself when the
    /// leader is near it or has no route; `None` when no step can be taken.
    fn formation_direction(&mut self, id: u16) -> Option<u8> {
        let f = self.formations.get(id)?;
        let from = Cell::new(f.leader.0, f.leader.1);
        let to = Cell::new(f.target.0, f.target.1);
        let aim = if heuristic(from, to) < NEAR_TARGET {
            // 0x00721B30's direct branch: near the target the saved quad route is dropped with
            // the plan, so the next step searches afresh (0x0070C93F, 0x007112BD, 0x0070C8A4).
            if f.has_flag(flag::ROUTE) {
                let f = self.formations.get_mut(id)?;
                f.route.clear();
                f.path = Default::default();
                f.flags &= !flag::ROUTE;
            }
            to
        } else {
            self.formation_aim(id, from, to)?
        };
        self.formation_grid_direction(id, from, aim)
    }

    /// The cell the leader's grid plan heads for (0x00721B30 with 0x007218E0): the waypoint of
    /// the saved quad route, or the target itself when the route is empty, too short or belongs
    /// to another leaf. `None` when the waypoint has no standing place.
    ///
    /// `0x007225C0` runs the node A\* only while no plan is stored (the leader is between legs);
    /// a route is searched from the leader's leaf to the target's, and both ends are in it.
    fn formation_aim(&mut self, id: u16, from: Cell, to: Cell) -> Option<Cell> {
        let Some(f) = self.formations.get(id) else {
            return Some(to);
        };
        let (route_empty, plan_empty) = (f.route.is_empty(), f.path.is_empty());
        let here = self.quads.leaf_at(from);
        if route_empty {
            if plan_empty && here.is_some() && here != self.quads.leaf_at(to) {
                if let Some(found) = self.quads.route(from, to) {
                    if let Some(f) = self.formations.get_mut(id) {
                        f.route = found;
                        f.flags |= flag::ROUTE;
                    }
                    return self.formation_waypoint(id, to);
                }
            }
            return Some(to);
        }
        // The leader is on its route's first node (or the plan is still running).
        if here.is_some() && here == f.route.first().copied() {
            if plan_empty {
                return self.formation_waypoint(id, to);
            }
            return Some(to);
        }
        // The leader has entered the next node: drop the node it left and aim again.
        if here.is_some() && here == f.route.get(1).copied() {
            if let Some(f) = self.formations.get_mut(id) {
                if !f.route.is_empty() {
                    f.route.remove(0);
                }
            }
            return self.formation_waypoint(id, to);
        }
        // Off the route with no plan in hand: start over from here (0x00721B30's clear).
        if plan_empty {
            if let Some(f) = self.formations.get_mut(id) {
                f.route.clear();
                f.flags &= !flag::ROUTE;
            }
        }
        Some(to)
    }

    /// Aim at the centre of the route's third node (0x007218E0) and keep the shortened route; an
    /// unusable centre is nudged to the nearest standing place (0x0074EAE0). The stored plan is
    /// dropped, so the search runs again. A route shorter than [`ROUTE_MIN`] nodes is dropped and
    /// the target itself is the destination; `None` when no standing place is found.
    fn formation_waypoint(&mut self, id: u16, to: Cell) -> Option<Cell> {
        let Some(route) = self.formations.get(id).map(|f| f.route.clone()) else {
            return Some(to);
        };
        if let Some(f) = self.formations.get_mut(id) {
            f.path = Default::default();
        }
        if route.len() < ROUTE_MIN {
            if let Some(f) = self.formations.get_mut(id) {
                f.route.clear();
                f.flags &= !flag::ROUTE;
            }
            return Some(to);
        }
        let Some(node) = route.get(2).and_then(|&n| self.quads.node(n)) else {
            // A node id the loaded tree does not know (a route from another map): dropped.
            if let Some(f) = self.formations.get_mut(id) {
                f.route.clear();
                f.flags &= !flag::ROUTE;
            }
            return Some(to);
        };
        let (size, centre) = (node.size, Cell::new(node.x, node.y));
        let usable = self.grid.cell(centre).is_some_and(|c| c.path_bits != 0);
        let aim = if usable {
            centre
        } else if size != 0 {
            let sector = self
                .formations
                .get(id)
                .map(|f| self.grid.sector(Cell::new(f.leader.0, f.leader.1)))
                .unwrap_or(0);
            self.nudge_in_sector(sector, centre, size)
        } else {
            Cell::new(0, 0)
        };
        if aim == Cell::new(0, 0) {
            if let Some(f) = self.formations.get_mut(id) {
                f.route.clear();
                f.flags &= !flag::ROUTE;
            }
            return None;
        }
        if let Some(f) = self.formations.get_mut(id) {
            f.route = route;
        }
        Some(aim)
    }

    /// GetPathBits (0x006D1FB5): the stored plan's next code, else the two-sided search to `aim`
    /// that ignores the figures; the first step must have path bits (0x006D262F), else no way.
    fn formation_grid_direction(&mut self, id: u16, from: Cell, aim: Cell) -> Option<u8> {
        let f = self.formations.get(id)?;
        let (dir, rest) = if f.path.is_empty() {
            // 0x006D2340: a destination without path bits is no way (the search is not run).
            if self.grid.cell(aim).is_none_or(|c| c.path_bits == 0) {
                return None;
            }
            let mut search = Search::new(&self.grid, |_| None);
            match search.run(from, aim) {
                SearchResult::Plan(p) => (p.first, p.code),
                SearchResult::AlreadyThere | SearchResult::NoPath => return None,
            }
        } else {
            f.path.next(Direction::new(f.last_step))
        };
        // The first step must be open (0x006D262F); a closed one is no way, and the plan stays
        // as it was (the engine consumes a code only on a step it accepts).
        let next = from.step(dir)?;
        if self.grid.cell(next).is_none_or(|c| c.path_bits == 0) {
            return None;
        }
        self.formations.get_mut(id)?.path = rest;
        Some(dir.index())
    }

    /// Turn every member's slot by the smoothed direction of the walk (0x0070A5E5).
    fn turn_offsets(&self, f: &mut Formation) {
        let history: Vec<u8> = f.history.iter().copied().collect();
        let angle = shapes::blended_angle(&history, self.formations.table);
        for m in f.members.values_mut() {
            m.offset = shapes::rotate(m.slot, angle);
        }
    }

    /// The mean of the members' facing bytes (0x0070C05B).
    fn average_facing(&self, f: &Formation) -> u8 {
        let mut sum = 0u32;
        let mut count = 0u32;
        for &m in f.members.keys() {
            sum += u32::from(self.figure(m).map_or(0, |fig| fig.direction.index()));
            count += 1;
        }
        if count == 0 {
            return f.heading;
        }
        (sum / count) as u8
    }

    /// The ticks a figure takes for one step in direction `dir`, without the formation's own
    /// modifier (0x006F7F20 with the last argument 1).
    fn step_ticks(&self, fig: u16, dir: u8) -> u32 {
        let Some(f) = self.figure(fig) else {
            return 0;
        };
        let stamina = *f.stats.get(crate::stats::AttributeId::Stamina);
        let life = *f.stats.get(crate::stats::AttributeId::Life);
        let timing = step_timing(&StepInput {
            cost_from: 10,
            cost_to: 10,
            job_row: self.jobs.row(f.job.id),
            direction: Direction::new(dir),
            last_direction: f.last_direction,
            stamina_current: stamina.current(),
            stamina_max: i32::from(stamina.max()),
            stamina_percent_left: stamina.percent_left(),
            life_current: life.current(),
            life_max: i32::from(life.max()),
            walk_speed: f.stats.walk_speed().max(),
            carry: f.countdown_carry,
            formation_modifier: 0,
            running: f.job.flags & job_flags::RUN_MODE != 0,
            half_time: f.has_flag(figure_flags::HALF_STEP_TIME),
        });
        u32::from(timing.ticks)
    }

    /// The pace of the leader (0x0070EC6D): the slowest walking member's step time, at least 4,
    /// plus 10 percent, with the fraction carried from step to step. Returns whole ticks.
    fn pace_of(&self, f: &mut Formation) -> u16 {
        let mut slowest = 4u32;
        for &m in f.members.keys() {
            let walking = self.figure(m).is_some_and(|fig| walking_job(fig.job.id));
            if walking {
                slowest = slowest.max(self.step_ticks(m, f.heading));
            }
        }
        let v = (u64::from(f.fraction) + (u64::from(slowest) << 16)) * 110 / 100;
        f.fraction = (v & 0xFFFF) as u16;
        (v >> 16) as u16
    }

    // ----- laying the slots out ----------------------------------------------------------------

    /// Lay the formation out (0x0070A76F): the heading, the slots of the kind, the target; the
    /// formation becomes active. A kind that cannot be built dissolves it.
    fn lay_out(&mut self, id: u16) -> bool {
        let Some(mut f) = self.formations.map.remove(&id) else {
            return false;
        };
        let fresh = !f.has_flag(flag::RESHAPE) && (f.leader.0 == 0 || f.leader.1 == 0);
        f.heading = if fresh {
            INITIAL_HEADING
        } else {
            self.average_facing(&f)
        };
        let built = self.build_slots(&mut f, fresh);
        if !built {
            for fig in f.members.keys() {
                self.release_figure(*fig);
            }
            return false;
        }
        if f.target == (0, 0) {
            f.target = f.leader;
        }
        f.flags |= flag::ACTIVE;
        self.formations.map.insert(id, f);
        true
    }

    /// The slots of the formation's kind; `false` when the leader's place cannot be found.
    fn build_slots(&mut self, f: &mut Formation, fresh: bool) -> bool {
        if f.members.is_empty() {
            return true;
        }
        let n = f.members.len();
        let shape = f.kind;
        if !(kind::LOOSE..=kind::BLOCK).contains(&shape) {
            return false;
        }
        if shape != kind::LOOSE && n < 2 {
            self.formations.table = f.heading;
            return true;
        }
        if shape != kind::LOOSE {
            self.formations.table = INITIAL_HEADING;
        }
        // A new formation takes its leader from where the members stand.
        if fresh && f.leader == (0, 0) {
            let (mut sx, mut sy) = (0u32, 0u32);
            let mut sector = 0;
            for &m in f.members.keys() {
                let cell = self.figure(m).map_or(Cell::default(), |fig| fig.cell);
                sx += u32::from(cell.x);
                sy += u32::from(cell.y);
                sector = self.grid.sector(cell);
            }
            let centre = ((sx / n as u32) as u16, (sy / n as u32) as u16);
            let Some(found) = self.free_cell_near(centre, sector, |_| true) else {
                return false;
            };
            f.leader = found;
        }
        let angle = shapes::table_angle(self.formations.table, f.heading);
        let heading = move |p: (i32, i32)| shapes::rotate(p, angle);
        let slots: Vec<(u16, (i32, i32))> = if shape == kind::LOOSE {
            // Where each member stands now, relative to the leader.
            f.members
                .keys()
                .map(|&m| {
                    let cell = self.figure(m).map_or(Cell::default(), |fig| fig.cell);
                    let dx = i32::from(cell.x) - i32::from(f.leader.0);
                    let dy = i32::from(cell.y) - i32::from(f.leader.1);
                    (m, heading((dx.wrapping_shl(16), dy.wrapping_shl(16))))
                })
                .collect()
        } else {
            let mut pool = Pool::new(f.members.keys().map(|&m| (self.unit_class(m), m)));
            match shape {
                kind::CIRCLE => shapes::circle(&mut pool, &heading),
                kind::SEMICIRCLE => shapes::half_circle(&mut pool, &heading),
                kind::TWO_ROWS => {
                    let (c, r) = shapes::two_rows_shape(n);
                    shapes::rows(&mut pool, c, r, &heading)
                }
                _ => {
                    let (c, r) = shapes::block_shape(n);
                    shapes::rows(&mut pool, c, r, &heading)
                }
            }
        };
        for (m, slot) in slots {
            if let Some(member) = f.members.get_mut(&m) {
                member.slot = slot;
                member.offset = slot;
            }
        }
        self.formations.table = f.heading;
        true
    }

    // ----- a member's turn ---------------------------------------------------------------------

    /// The turn of a member of a formation, in the figure pass before the battle check
    /// (0x00711CB9): a member off its slot is sent to it, a member on it faces the formation's
    /// heading. Returns whether the member was given a walk (the battle check is skipped then).
    pub(crate) fn formation_member_turn(&mut self, fig: u16) -> bool {
        let Some(me) = self.figure(fig) else {
            return false;
        };
        let (id, cell, task_job) = (me.formation, me.cell, me.job.id);
        // A pending switch, an order in force (the engine tests the current job's action word
        // 0x00679FE0 over the job's action copy 0x006C4DB0: 0xFFFF = none — an ordered attack or
        // cast is not steered), or a figure that has been hit and hits back (activity 3 with
        // GOT_AGGRO), is left alone.
        if me.next_job.flags & job_flags::MANUAL_JOB_CHANGE != 0
            || me.manual.is_some()
            || (me.activity == 3 && me.has_flag(figure_flags::GOT_AGGRO))
        {
            return false;
        }
        let Some(form) = self.formations.get(id) else {
            if let Some(f) = self.figure_mut(fig) {
                f.formation = 0;
            }
            return false;
        };
        let Some(&member) = form.members.get(&fig) else {
            if let Some(f) = self.figure_mut(fig) {
                f.formation = 0;
            }
            return false;
        };
        let (leader, heading, mode, arrived, temporary) = (
            form.leader,
            form.heading,
            form.mode,
            form.arrived(),
            form.has_flag(flag::TEMPORARY),
        );
        // A formation that has no leader yet (it lays itself out at the next trigger) has no slots.
        if leader == (0, 0) {
            return false;
        }
        let mut offset = member.offset;
        if member.refresh {
            // The slot was moved: take the offset from where the member stands.
            offset = (
                (i32::from(cell.x) - i32::from(leader.0)).wrapping_shl(16),
                (i32::from(cell.y) - i32::from(leader.1)).wrapping_shl(16),
            );
            if let Some(m) = self
                .formations
                .get_mut(id)
                .and_then(|f| f.members.get_mut(&fig))
            {
                m.offset = offset;
                m.refresh = false;
            }
        }
        let mut slot = slot_cell(leader, offset);
        if slot == cell {
            // On the slot: face the way the formation faces.
            if let Some(f) = self.figure_mut(fig) {
                f.direction = Direction::new(heading);
            }
            if arrived && temporary {
                self.leave_formation(fig);
            }
            return false;
        }
        // A slot that cannot be stood on is replaced by the nearest cell that can.
        let sector = self.grid.sector(cell);
        let usable = |c: Cell| self.cell_is_free_for(c, fig);
        let Some(found) = self.free_cell_near((slot.x, slot.y), sector, usable) else {
            return false;
        };
        if (found.0, found.1) != (slot.x, slot.y) {
            slot = Cell::new(found.0, found.1);
            if let Some(m) = self
                .formations
                .get_mut(id)
                .and_then(|f| f.members.get_mut(&fig))
            {
                m.refresh = true;
            }
        }
        if LEFT_ALONE.contains(&task_job.0) {
            return false;
        }
        // Close to its slot the member slows down, far from it it hurries.
        let distance = heuristic(cell, slot);
        let modifier = match distance {
            0 | 1 => -20,
            2 => -10,
            _ => 0,
        };
        let run = self.formations.pace < RUN_BELOW_PACE;
        let interruptible = self.figure(fig).is_some_and(|f| {
            walking_job(f.job.id)
                || matches!(
                    f.job.id,
                    JobId::WARRIOR_NOTHING | JobId::NOTHING | JobId::HIT_TARGET
                )
        });
        if let Some(f) = self.figure_mut(fig) {
            f.formation_walk_modifier = modifier;
        }
        if !interruptible {
            return false;
        }
        // The engine writes this walk into the figure's current record (0x006E3660 through the
        // job-38 entry, 0x00711CB9), not as a pending order: a pending record would make the
        // step's swap test (0x006D3117) refuse the other member, and two members whose slots are
        // each other's cells would wait for ever (FORMATION-01-09). The run choice is the pace's
        // rule of FIG-JOB-07 and goes on the same record (0x006B6F80).
        self.reenter_walk(fig, slot, mode, run);
        true
    }

    /// Whether a member may be sent to `cell`: it lies on the map's inner part and no other
    /// living figure stands on it (0x0070C20F). A dead figure frees its cell unless it is a
    /// tower's shooter: the death cleanup 0x006FF4DA clears the cell's figure bit 0x10 for
    /// every dead figure but the untargetable one (flag 0x20000, `0x006FED30`), which is the
    /// bit 0x0070C20F reads through 0x006790E0.
    fn cell_is_free_for(&self, cell: Cell, fig: u16) -> bool {
        let size = self.grid.size();
        if cell.x == 0 || cell.y == 0 || cell.x + 1 >= size || cell.y + 1 >= size {
            return false;
        }
        !self.figures().any(|(i, other)| {
            i != fig
                && !other.is_free()
                && other.cell == cell
                && (!other.has_flag(figure_flags::DEAD) || other.has_flag(figure_flags::TOWER))
        })
    }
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
    use crate::figure::Figure;
    use crate::job::JobTable;
    use crate::map::MapGrid;

    #[test]
    fn a_dead_figures_cell_is_free_but_a_towers_keeps_blocking() {
        let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        let at = |cell: Cell, flags: u32, owner: u16| Figure {
            owner,
            cell,
            flags,
            ..Figure::default()
        };
        w.insert(1, at(Cell::new(10, 10), 0, 1));
        let mut dead = at(Cell::new(11, 10), figure_flags::DEAD, 0);
        dead.job.id = JobId::DIE;
        w.insert(2, dead);
        let mut tower = at(
            Cell::new(12, 10),
            figure_flags::DEAD | figure_flags::TOWER,
            0,
        );
        tower.job.id = JobId::DIE;
        w.insert(3, tower);
        assert!(
            !w.cell_is_free_for(Cell::new(10, 10), 50),
            "a live figure blocks"
        );
        assert!(
            w.cell_is_free_for(Cell::new(11, 10), 50),
            "the dead figure no longer blocks (0x006FF4DA clears the cell's 0x10)"
        );
        assert!(
            !w.cell_is_free_for(Cell::new(12, 10), 50),
            "the tower's shooter keeps its cell's 0x10 (0x006FED30)"
        );
    }
}

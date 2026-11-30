// SPDX-License-Identifier: GPL-3.0-or-later
//! The activities a group runs for each of its members (AI-01-08, -09, -11, -13).

use super::goals::{GoalDetail, SCOUT_RADIUS};
use super::{ai_flags, idle_job, status, valid, Area, ClanView, Goal};
use crate::figure::{figure_flags, Cell};
use crate::world::World;

/// Octant offsets of the idle activity's direction roll (0x0077E640 cases 0..7).
const OCTANTS: [(i32, i32); 8] = [
    (-1, -1),
    (-1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
    (1, 0),
    (1, -1),
    (0, -1),
];
/// The rings searched around an idle walk's target.
const IDLE_NUDGE: u16 = 2;
/// The rings searched around a stroll's target.
const STROLL_NUDGE: u16 = 10;
/// The rings searched around a Goto's target.
const GOTO_NUDGE: u16 = 2;
/// Scout cells are this many cells square (0x0077C0E0).
const SCOUT_CELL: i32 = 32;
/// The scout's visit-count grid.
const SCOUT_GRID: usize = 16;
/// A visited scout cell.
const VISITED: u8 = 0xFF;

/// A group's activity and its state.
#[derive(Clone, Debug, PartialEq)]
pub enum Activity {
    None,
    /// The idle activity: the group's wait counter (`+0x50`).
    Idle {
        counter: u8,
    },
    /// The stroll: the last target and the offset the next one continues (`+0x44..+0x54`).
    Stroll {
        last: Cell,
        offset: (i32, i32),
    },
    Attack {
        enemy: u8,
        area: Area,
        target: Cell,
        /// The activity's saved record (`+0x44`, 16 bytes, and `+0x54`, 8): the enemy byte, the
        /// target words, a flag the ctor sets to 1 and the area; the bytes the activity does not
        /// model are kept as they came (SAVE-01-T7).
        record: [u8; ATTACK_RECORD],
    },
    Scout(Box<Scout>),
    Goto {
        target: Cell,
    },
    /// The Defensive goal's lookout (id 7, 0x0077CC15, AI-01-14).
    Lookout(Box<Lookout>),
}

/// The saved size of an Attack activity.
pub const ATTACK_RECORD: usize = 24;

/// A lookout post's watch (`CGdAiActivitiesLookout`, ctor 0x0077CC15, set-up 0x0077D69F,
/// first trigger 0x0077D331, run 0x0077D89D; saved 0x0077D7C3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lookout {
    /// The post (`+0x48`).
    pub post: Cell,
    /// Which of the goal's posts it is (`+0x4C`).
    pub number: u8,
    /// A word the record carries that no code read here uses (`+0x50`, 0 from the ctor).
    pub reserved: u32,
    /// The goal's `AlarmedWaitTime` (`+0x54`).
    pub alarmed_wait: u32,
    /// When the alarm stopped the watch (`+0x58`).
    pub waiting_since: u64,
    /// Standing after an alarm (`+0x5C`).
    pub waiting: bool,
    /// Manned by the decision (the watchers walk there) rather than at the start (they are put
    /// there) (`+0x60`).
    pub walk: bool,
    /// Where the leader last saw a figure of the clan's enemy (`+0x64`; (0, 0) = nowhere).
    pub enemy_at: Cell,
    /// The post's `Fight` (`+0x68`).
    pub fight: i32,
    /// The post's `Spread` (`+0x6C`).
    pub spread: u8,
    /// On the way home to report (`+0x44`).
    pub returning: bool,
}

impl Lookout {
    pub fn new(post: &super::LookoutPost, alarmed_wait: u32, number: u8, walk: bool) -> Lookout {
        Lookout {
            post: post.cell,
            number,
            reserved: 0,
            alarmed_wait,
            waiting_since: 0,
            waiting: false,
            walk,
            enemy_at: Cell::default(),
            fight: post.fight,
            spread: post.spread,
            returning: false,
        }
    }
}

impl Activity {
    pub fn idle() -> Activity {
        Activity::Idle { counter: 0 }
    }

    pub fn stroll() -> Activity {
        Activity::Stroll {
            last: Cell::default(),
            offset: (0, 0),
        }
    }

    pub fn attack(enemy: u8, area: Area) -> Activity {
        // The ctor (0x0077A790) leaves the flag at +0x50 set; the rest is filled on save.
        let mut record = [0u8; ATTACK_RECORD];
        record[12] = 1;
        Activity::Attack {
            enemy,
            area,
            target: Cell::default(),
            record,
        }
    }

    pub fn goto(target: Cell) -> Activity {
        Activity::Goto { target }
    }

    /// The activity id the members' record +16 carries (`kGdActivity*`).
    pub fn id(&self) -> u8 {
        match self {
            Activity::None => 0,
            Activity::Idle { .. } => 1,
            Activity::Stroll { .. } => 2,
            Activity::Attack { .. } => 3,
            Activity::Scout(_) => 4,
            Activity::Goto { .. } => 6,
            Activity::Lookout(_) => 7,
        }
    }
}

/// A scout's state (0x0077B930 / 0x0077C0E0).
#[derive(Clone, Debug, PartialEq)]
pub struct Scout {
    pub quadrant: u8,
    pub area: Area,
    /// Visits per 32-cell square (x, y).
    pub counts: [[u8; SCOUT_GRID]; SCOUT_GRID],
    pub alarmed_wait: u32,
    /// 0 = scouting, 1 = waiting after an alarm.
    pub stage: u8,
    pub stage_since: u64,
    pub returning: bool,
    /// The activity's own generator (`RandomSeed + clan + quadrant`), used when `Random` is 0.
    pub seed: u32,
    pub world_rng: bool,
}

impl Scout {
    pub fn new(
        quadrant: u8,
        area: Area,
        alarmed_wait: u32,
        seed: u16,
        clan: u8,
        world_rng: bool,
    ) -> Scout {
        let (nx, ny) = scout_grid(area);
        let mut counts = [[0u8; SCOUT_GRID]; SCOUT_GRID];
        for (cx, column) in counts.iter_mut().enumerate() {
            for (cy, c) in column.iter_mut().enumerate() {
                if cx > nx || cy > ny {
                    *c = VISITED;
                }
            }
        }
        Scout {
            quadrant,
            area,
            counts,
            alarmed_wait,
            stage: 0,
            stage_since: 0,
            returning: false,
            seed: u32::from(seed) + u32::from(clan) + u32::from(quadrant),
            world_rng,
        }
    }
}

impl Scout {
    fn count(&self, cx: usize, cy: usize) -> u8 {
        self.counts
            .get(cx)
            .and_then(|c| c.get(cy))
            .copied()
            .unwrap_or(VISITED)
    }

    fn set_count(&mut self, cx: usize, cy: usize, v: u8) {
        if let Some(c) = self.counts.get_mut(cx).and_then(|c| c.get_mut(cy)) {
            *c = v;
        }
    }
}

/// The number of 32-cell squares across and down an area (`w / 32 + 1`).
fn scout_grid(a: Area) -> (usize, usize) {
    let w = i32::from(a.max.x) - i32::from(a.min.x);
    let h = i32::from(a.max.y) - i32::from(a.min.y);
    (
        (w / SCOUT_CELL + 1).clamp(0, SCOUT_GRID as i32) as usize,
        (h / SCOUT_CELL + 1).clamp(0, SCOUT_GRID as i32) as usize,
    )
}

/// The scout's own generator: `((seed * 0xC1C64E6D + 0x00BC614E) >> 16) & 0x7FFF`, the result
/// being the next seed (0x0077C573).
fn local_random(seed: u32) -> u32 {
    (seed.wrapping_mul(0xC1C6_4E6D).wrapping_add(0x00BC_614E) >> 16) & 0x7FFF
}

/// Squared-distance range test (0x0077DFE0 with a 0 minimum): beyond `range^2 + 1`.
fn beyond(a: Cell, b: Cell, range: u16) -> bool {
    let (dx, dy) = (
        i32::from(a.x) - i32::from(b.x),
        i32::from(a.y) - i32::from(b.y),
    );
    let r = i32::from(range);
    dx * dx + dy * dy > r * r + 1
}

/// A coordinate mirrored back into `lo..=hi` at the edge it crossed (0x0077E300).
fn mirror(v: i32, lo: u16, hi: u16) -> i32 {
    if v < i32::from(lo) {
        2 * i32::from(lo) - v
    } else if v > i32::from(hi) {
        2 * i32::from(hi) - v
    } else {
        v
    }
}

fn cell_of(x: i32, y: i32) -> Option<Cell> {
    Some(Cell::new(u16::try_from(x).ok()?, u16::try_from(y).ok()?))
}

impl World {
    /// Run group `id`'s activity for one member (slot 5).
    pub(crate) fn run_activity(
        &mut self,
        view: &ClanView,
        goal: &mut Goal,
        id: u8,
        index: u16,
    ) -> u8 {
        let Some(g) = goal.groups.get_mut(&id) else {
            return status::GOING_ON;
        };
        let mut activity = std::mem::replace(&mut g.activity, Activity::None);
        let range = match &goal.detail {
            GoalDetail::Nomadic { range } => *range,
            _ => Area {
                min: Cell::default(),
                max: Cell::new(self.grid.size(), self.grid.size()),
            },
        };
        let result = match &mut activity {
            Activity::None => status::GOING_ON,
            Activity::Lookout(l) => self.lookout(view, l, index),
            Activity::Idle { counter } => self.idle_activity(view, counter, index),
            Activity::Stroll { last, offset } => self.stroll(range, last, offset, index),
            Activity::Scout(s) => self.scout(view, s, index),
            Activity::Attack {
                enemy,
                area,
                target,
                ..
            } => self.attack(view, *enemy, *area, target, index),
            Activity::Goto { target } => self.goto(*target, index),
        };
        if let Some(g) = goal.groups.get_mut(&id) {
            g.activity = activity;
        }
        result
    }

    /// The idle activity (0x0077E640, AI-01-08).
    fn idle_activity(&mut self, view: &ClanView, counter: &mut u8, index: u16) -> u8 {
        let Some(f) = self.figure(index) else {
            return status::GOING_ON;
        };
        if !valid(f) || f.flags & figure_flags::GOT_AGGRO != 0 {
            return status::GOING_ON;
        }
        let (cell, race) = (f.cell, f.race);
        let radius = self
            .battle
            .as_ref()
            .and_then(|r| r.race(race))
            .map_or(0, |r| r.group_chance);
        let step = (self.rng.draw(u16::from(radius)) as u8).wrapping_add(1);
        let home = view.home;
        if home.cell != Cell::default() && beyond(cell, home.cell, u16::from(home.range)) {
            if let Some(goal) = self.ai_nudge(index, home.cell, 0, u16::from(home.range), true) {
                self.ai_order_walk(index, goal, 0, false);
                return status::GOING_ON;
            }
        }
        if *counter != 0 {
            *counter = counter.wrapping_add(1);
            let wrap = self.rng.draw(0x31) + 1;
            *counter = (u16::from(*counter) % wrap) as u8;
            return status::GOING_ON;
        }
        let (dx, dy) = OCTANTS
            .get(usize::from(self.rng.draw(7)))
            .copied()
            .unwrap_or((0, 0));
        let d = i32::from(step);
        let (x, y) = (i32::from(cell.x) + dx * d, i32::from(cell.y) + dy * d);
        let edge = i32::from(self.grid.size()) - 1;
        if x > 0 && x < edge && y > 0 && y < edge {
            if let Some(goal) =
                self.ai_nudge(index, Cell::new(x as u16, y as u16), 0, IDLE_NUDGE, true)
            {
                self.ai_order_walk(index, goal, 0, false);
            }
        }
        *counter = counter.wrapping_add(1);
        status::GOING_ON
    }

    /// The stroll (0x0077E300, AI-01-09): the leader picks the next point, the rest follow.
    fn stroll(&mut self, range: Area, last: &mut Cell, offset: &mut (i32, i32), index: u16) -> u8 {
        let Some(f) = self.figure(index) else {
            return status::GOING_ON;
        };
        if !valid(f) || !idle_job(f.job.id) {
            return status::GOING_ON;
        }
        let (cell, leader) = (f.cell, f.group_leader);
        if leader != index {
            self.ai_follow(index, leader);
            return status::GOING_ON;
        }
        let (x, y) = (i32::from(cell.x), i32::from(cell.y));
        for _ in 0..10 {
            let (tx, ty) = if *offset == (0, 0) {
                let tx = x + 2 * i32::from(self.rng.draw(10)) - 10;
                let ty = y + 2 * i32::from(self.rng.draw(10)) - 10;
                (
                    mirror(tx, range.min.x, range.max.x),
                    mirror(ty, range.min.y, range.max.y),
                )
            } else {
                let tx = x - 2 + i32::from(self.rng.draw(4)) - offset.0;
                let ty = y - 2 + i32::from(self.rng.draw(4)) - offset.1;
                *offset = (-offset.0, -offset.1);
                (
                    mirror(tx, range.min.x, range.max.x),
                    mirror(ty, range.min.y, range.max.y),
                )
            };
            let found =
                cell_of(tx, ty).and_then(|c| self.ai_nudge(index, c, 0, STROLL_NUDGE, false));
            if let Some(goal) = found {
                *last = goal;
                *offset = (x - i32::from(goal.x), y - i32::from(goal.y));
                self.ai_order_walk(index, goal, 0, false);
                return status::GOING_ON;
            }
        }
        // Ten misses: the engine orders a walk to the figure's own cell, which is refused.
        status::GOING_ON
    }

    /// Run home (0x0077E051): 1 once within `radius` of the clan's home point.
    fn go_home(&mut self, view: &ClanView, index: u16, radius: u16, run: bool) -> bool {
        let Some(cell) = self.figure(index).map(|f| f.cell) else {
            return false;
        };
        if let Some(f) = self.figure_mut(index) {
            f.ai_flags |= ai_flags::SCOUT;
        }
        if !beyond(cell, view.home.cell, radius) {
            self.ai_stop(index);
            return true;
        }
        if self.figure(index).is_some_and(|f| idle_job(f.job.id)) {
            if let Some(goal) = self.ai_nudge(index, view.home.cell, 0, radius, false) {
                self.ai_order_walk(index, goal, 2, run);
            }
        }
        false
    }

    /// The scout (0x0077C340, AI-01-11).
    fn scout(&mut self, view: &ClanView, s: &mut Scout, index: u16) -> u8 {
        let Some(f) = self.figure(index) else {
            return status::GOING_ON;
        };
        if !valid(f) {
            return status::GOING_ON;
        }
        let (leader, alarmed, master, job, cell) = (
            f.group_leader,
            f.ai_flags & ai_flags::ALARMED != 0,
            f.master,
            f.job.id,
            f.cell,
        );
        if leader != index {
            if master != 0 {
                self.ai_follow(index, leader);
            }
            if alarmed {
                if let Some(l) = self.figure_mut(leader) {
                    l.ai_flags |= ai_flags::ALARMED;
                }
            }
            return status::GOING_ON;
        }
        let radius = u16::from(SCOUT_RADIUS);
        if alarmed {
            if s.stage == 0 && !s.returning {
                s.stage_since = self.tick;
                s.stage = 1;
                self.ai_stop(index);
            } else if s.stage == 1 && !s.returning {
                if u64::from(s.alarmed_wait) < self.tick.saturating_sub(s.stage_since) {
                    s.stage = 0;
                    s.returning = true;
                }
            } else if s.returning && s.stage == 0 && self.go_home(view, index, radius, true) {
                return status::DONE;
            }
            return status::GOING_ON;
        }
        if !idle_job(job) {
            return status::GOING_ON;
        }
        let (nx, ny) = scout_grid(s.area);
        let mut low = VISITED;
        let mut list: Vec<(usize, usize)> = Vec::new();
        for cx in 0..nx {
            for cy in 0..ny {
                let c = s.count(cx, cy);
                if c < low {
                    low = c;
                    list.clear();
                    list.push((cx, cy));
                } else if c == low {
                    list.push((cx, cy));
                }
            }
        }
        if low == VISITED && list.len() == nx * ny && self.go_home(view, index, radius, true) {
            return status::DONE;
        }
        if list.is_empty() {
            return status::GOING_ON;
        }
        let n = list.len() as u32;
        let pick = if s.world_rng {
            u32::from(self.rng.draw((n - 1).min(u32::from(u16::MAX)) as u16))
        } else {
            s.seed = local_random(s.seed);
            (n - 1) * s.seed / 0x7FFF
        };
        let Some(&(cx, cy)) = list.get(pick as usize) else {
            return status::GOING_ON;
        };
        let span = (16 - i32::from(SCOUT_RADIUS)) * 2;
        let own_sector = self.grid.sector(cell);
        for _ in 0..3 {
            let (ox, oy) = if s.world_rng {
                (
                    i32::from(self.rng.draw(span as u16)),
                    i32::from(self.rng.draw(span as u16)),
                )
            } else {
                let a = local_random(s.seed);
                let ox = (span as u32 * a / 0x7FFF) as i32;
                s.seed = local_random(a);
                let oy = (s.seed * span as u32 / 0x7FFF) as i32;
                (ox, oy)
            };
            let r = i32::from(SCOUT_RADIUS);
            let x = (r + cx as i32 * SCOUT_CELL + i32::from(s.area.min.x) + ox) as u16;
            let y = (r + cy as i32 * SCOUT_CELL + i32::from(s.area.min.y) + oy) as u16;
            let xx = x.clamp(s.area.min.x, s.area.max.x.max(s.area.min.x));
            let yy = y.clamp(s.area.min.y, s.area.max.y.max(s.area.min.y));
            let target = Cell::new(xx, yy);
            // Each NoScoutArea overwrites the flag: only the last one counts (0x0077C5F0).
            let forbidden = view.no_scout.last().is_some_and(|a| a.contains(target));
            if own_sector == 0 {
                continue;
            }
            if s.area.contains(target) && self.grid.sector(target) == own_sector {
                if let Some(goal) = self.ai_nudge(index, target, 0, radius, false) {
                    if !forbidden {
                        self.ai_order_walk(index, goal, 0, false);
                        s.set_count(cx, cy, VISITED);
                        break;
                    }
                }
                s.set_count(cx, cy, s.count(cx, cy).wrapping_add(1));
            }
        }
        status::GOING_ON
    }

    /// The attack (0x0077B200, draft: no formations; AI-01-17).
    fn attack(
        &mut self,
        view: &ClanView,
        enemy: u8,
        area: Area,
        target: &mut Cell,
        index: u16,
    ) -> u8 {
        let Some(f) = self.figure(index) else {
            return status::GOING_ON;
        };
        if !valid(f) {
            return status::GOING_ON;
        }
        let (leader, job, formation) = (f.group_leader, f.job.id, f.formation);
        if let Some(f) = self.figure_mut(index) {
            f.ai_flags &= !ai_flags::SCOUT;
            f.flags |= figure_flags::AGGROED;
        }
        // A player clan names its team's first player (0x00775C80, AI-01-36, MP-02-07).
        if let Some(player) = self.enemy_player(enemy) {
            self.strike_building(index, player);
        }
        if leader != index {
            // A member of the wave's formation walks in its slot (0x0077B200 reads the formation).
            if formation == 0 && idle_job(job) && *target != Cell::default() {
                if let Some(goal) = self.ai_nudge(index, *target, 0, 2, false) {
                    self.ai_order_walk(index, goal, 0, true);
                }
            }
            return status::GOING_ON;
        }
        let here = self.figure(index).map_or(Cell::default(), |f| f.cell);
        if formation != 0 {
            // 0x0077B200 only chooses a new target once the formation's leader has reached the
            // target it walks (`0x0070EE40` leader cell, `0x0070EF9B` target): squared distance
            // below 27 (the engine's `d^2 - 25 != 0` arm is inside that) goes on, anything else
            // answers 5. Before the first layout the leader is (0, 0), so the creation-time
            // climb to the first member's cell (0x0076C700's tail) is never overwritten.
            if let Some(form) = self.formation(formation) {
                let (dx, dy) = (
                    i32::from(form.target.0) - i32::from(form.leader.0),
                    i32::from(form.target.1) - i32::from(form.leader.1),
                );
                if form.target != (0, 0) && dx * dx + dy * dy > 26 {
                    return status::GOING_ON;
                }
            }
        }
        if *target == Cell::default() || !beyond(here, *target, 5) {
            *target = self.attack_target(enemy, area, here);
        }
        if *target == Cell::default() {
            // No target (0x0077B200 after the builder 0x0077A9E0 gave (0, 0)): a wave against a
            // player clan (above 27) keeps waiting and asks again on the next pass - Eloni's
            // bridge camps behind the closed gate (278,166) stand ready until it opens, because
            // the player's influence peak lies in another sector. A wave against an AI clan goes
            // home and ends there (0x0077E051: the figure within 5 cells of the home point,
            // squared distance <= 26, is stopped and the activity answers 6; otherwise the
            // nearest standing place within 5 rings of home is walked to, mode 2 and running).
            if enemy > 27 {
                let _ = view;
                return status::GOING_ON;
            }
            return self.attack_no_way_home(index, view, here);
        }
        if idle_job(job) || formation != 0 {
            if let Some(goal) = self.ai_nudge(index, *target, 0, 2, false) {
                if formation != 0 {
                    // The formation walks as one to the leader's goal (0x0070EACC); the order is
                    // only renewed when the goal changes.
                    let same = self
                        .formation(formation)
                        .is_some_and(|f| f.target == (goal.x, goal.y));
                    if !same {
                        self.formation_walk(formation, goal, 0);
                    }
                } else {
                    self.ai_order_walk(index, goal, 0, true);
                }
            }
        }
        status::GOING_ON
    }

    /// The way home of a wave with no target against an AI clan (0x0077E051, the scout's "NO way
    /// home"): within 5 cells of the home point (squared distance <= 26) the figure is stopped and
    /// the activity answers 6 (done); otherwise the nearest standing place within 5 rings of home
    /// is walked to, walking mode 2, running. Only an idle figure gets the walk.
    fn attack_no_way_home(&mut self, index: u16, view: &ClanView, here: Cell) -> u8 {
        if !beyond(here, view.home.cell, 5) {
            self.order_stop(index);
            return status::DONE;
        }
        let Some(f) = self.figure(index) else {
            return status::GOING_ON;
        };
        if !idle_job(f.job.id) {
            return status::GOING_ON;
        }
        if let Some(goal) = self.ai_nudge(index, view.home.cell, 0, 5, false) {
            self.ai_order_walk(index, goal, 2, true);
        }
        status::GOING_ON
    }

    /// Where a wave goes (0x0077A9E0): the enemy player's buildings and claimed monuments in the
    /// wave's own sector, then the enemy clan's influence peak at weight 5000 (0x0077AD60), one of
    /// the lighter half drawn. `Cell::default()` when the map holds no entry the draw can pick.
    pub(crate) fn attack_target(&mut self, enemy: u8, _area: Area, from: Cell) -> Cell {
        self.draw_attack_target(enemy, from).unwrap_or_default()
    }

    /// A wave member standing idle beside an enemy building hits it (AI-02-14): the target
    /// choice above sends the wave to buildings, and a figure's own battle check only finds
    /// figures, so the blow is ordered here like the player's right click (RTS-01-32). A member
    /// beside the enemy player's **monument or bindstone** orders the stone's attack the same way
    /// (AI-01-17b's target map holds the enemy's monuments; the order is RTS-01-48's).
    fn strike_building(&mut self, index: u16, player: u16) {
        let Some(f) = self.figure(index) else {
            return;
        };
        if !valid(f) || !idle_job(f.job.id) {
            return;
        }
        let cell = f.cell;
        let monument = self
            .rts
            .monuments
            .values()
            .filter(|m| m.owner == player && m.power > 0)
            .map(|m| (crate::path::heuristic(cell, m.cell), m.object))
            .filter(|&(d, _)| d <= STRIKE_REACH)
            .min();
        if let Some((_, object)) = monument {
            self.order_attack_monument(index, object);
            return;
        }
        let hit = self
            .player_buildings(player)
            .into_iter()
            .filter(|(_, r)| r.health != 0)
            .map(|(i, r)| (crate::path::heuristic(cell, r.cell), i))
            .filter(|&(d, _)| d <= STRIKE_REACH)
            .min();
        if let Some((_, building)) = hit {
            self.order_attack_building(index, building);
        }
    }

    /// The Goto (0x0077E9C0): run to the target, done within one cell.
    fn goto(&mut self, target: Cell, index: u16) -> u8 {
        let Some(f) = self.figure(index) else {
            return status::GOING_ON;
        };
        if !valid(f) || !idle_job(f.job.id) {
            return status::GOING_ON;
        }
        let cell = f.cell;
        if let Some(f) = self.figure_mut(index) {
            f.ai_flags &= !ai_flags::SCOUT;
            f.flags |= figure_flags::AGGROED;
        }
        if cell.x.abs_diff(target.x) < 2 && cell.y.abs_diff(target.y) < 2 {
            return status::DONE;
        }
        if let Some(goal) = self.ai_nudge(index, target, 0, GOTO_NUDGE, false) {
            self.ai_order_walk(index, goal, 2, true);
        }
        status::GOING_ON
    }
}

/// Within this many cells (engine distance) of the post a watcher takes its post's fighting
/// mode (0x0077D89D).
const AT_POST: u32 = 5;
/// An idle wave member within this many cells of an enemy building starts hitting it (ours).
const STRIKE_REACH: u32 = 8;
/// The radius of the way home after an alarm (0x0077E051 with 5).
const LOOKOUT_HOME: u16 = 5;

impl World {
    /// The first trigger of an activity for one member (slot 4, run by the group's first trigger
    /// 0x007797B0). Only the lookout has one.
    pub(crate) fn setup_activity(&mut self, goal: &mut Goal, id: u8, index: u16) -> u8 {
        let Some(g) = goal.groups.get_mut(&id) else {
            return 0;
        };
        if let Activity::Lookout(l) = &g.activity {
            let l = (**l).clone();
            self.lookout_setup(&l, index);
        }
        0
    }

    /// Mark a watcher calm (AI bit 0x40: it builds no aggro from sight) unless its post fights.
    fn lookout_mode(&mut self, fight: i32, index: u16) {
        if let Some(f) = self.figure_mut(index) {
            if fight == 0 {
                f.ai_flags |= ai_flags::SCOUT;
            } else {
                f.ai_flags &= !ai_flags::SCOUT;
            }
        }
    }

    /// The lookout's first trigger (0x0077D331): at the start of the map a watcher farther from
    /// the post than its spread is put onto the nearest free place within the spread; manned
    /// later, the leader walks (running) to it and the others follow.
    fn lookout_setup(&mut self, l: &Lookout, index: u16) {
        let Some(f) = self.figure(index) else {
            return;
        };
        if !valid(f) {
            return;
        }
        self.lookout_mode(l.fight, index);
        let Some(f) = self.figure(index) else {
            return;
        };
        let (cell, leader, master) = (f.cell, f.group_leader, f.master);
        let far = crate::path::heuristic(cell, l.post) > u32::from(l.spread);
        if !l.walk {
            if far {
                if let Some(goal) = self.ai_nudge(index, l.post, 0, u16::from(l.spread), true) {
                    self.ai_place(index, goal);
                }
            }
            return;
        }
        if let Some(f) = self.figure_mut(index) {
            f.ai_flags |= ai_flags::SCOUT;
        }
        if leader == index {
            if far {
                if let Some(goal) = self.ai_nudge(index, l.post, 0, u16::from(l.spread), true) {
                    self.ai_order_walk(index, goal, 2, true);
                }
            }
        } else if master != 0 {
            self.ai_follow(index, leader);
        }
    }

    /// The lookout (0x0077D89D, AI-01-14): the watchers stand at the post. When the leader is
    /// alarmed and its post does not fight, it stops, notes where it sees a figure of the clan's
    /// enemy (heard, or in its line of sight), waits `AlarmedWaitTime`, then runs home; at home
    /// the group is done and its watchers rejoin the pool, which the alarm then sets on the enemy.
    fn lookout(&mut self, view: &ClanView, l: &mut Lookout, index: u16) -> u8 {
        let Some(f) = self.figure(index) else {
            return status::GOING_ON;
        };
        if !valid(f) {
            return status::GOING_ON;
        }
        let (cell, leader, master, alarmed) = (
            f.cell,
            f.group_leader,
            f.master,
            f.ai_flags & ai_flags::ALARMED != 0,
        );
        if crate::path::heuristic(cell, l.post) < AT_POST {
            self.lookout_mode(l.fight, index);
        }
        if leader != index {
            if master != 0 {
                self.ai_follow(index, leader);
            }
            if alarmed {
                if let Some(f) = self.figure_mut(leader) {
                    f.ai_flags |= ai_flags::ALARMED;
                }
            }
            return status::GOING_ON;
        }
        if !alarmed || l.fight != 0 {
            return status::GOING_ON;
        }
        if !l.waiting && !l.returning {
            l.waiting_since = self.tick;
            l.waiting = true;
            self.ai_stop(index);
            if let Some(at) = self.lookout_sighting(view, index) {
                l.enemy_at = at;
            }
        } else if l.waiting && !l.returning {
            if u64::from(l.alarmed_wait) < self.tick.saturating_sub(l.waiting_since) {
                l.waiting = false;
                l.returning = true;
            }
        } else if l.returning && !l.waiting && self.go_home(view, index, LOOKOUT_HOME, true) {
            return status::DONE;
        }
        status::GOING_ON
    }

    /// Where the leader sees a figure of its clan's enemy (the last one in figure order), within
    /// its vision, heard or in its line of sight (0x0077D89D with 0x00750C25).
    fn lookout_sighting(&self, view: &ClanView, index: u16) -> Option<Cell> {
        let me = self.figure(index)?;
        let rules = self.battle.as_ref()?;
        let vis = u32::from(rules.vis_range(me.race, self.daylight()));
        let hear = u32::from(rules.race(me.race).map_or(0, |r| r.hear_range));
        let field = self.figure_sight_field(index, vis.min(u32::from(u16::MAX)) as u16)?;
        let mut at = None;
        for (o, t) in self.figures() {
            if o == index || t.is_free() || t.has_flag(figure_flags::DEAD) {
                continue;
            }
            let d = crate::path::heuristic(me.cell, t.cell);
            if d > vis {
                continue;
            }
            if (d <= hear || field.sees(t.cell))
                && super::clan_byte(t) == view.enemy
                && view.enemy != 0
            {
                at = Some(t.cell);
            }
        }
        at
    }
}

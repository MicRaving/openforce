// SPDX-License-Identifier: GPL-3.0-or-later
//! Grid pathfinding (PATH-01): the engine's bidirectional bucketed best-first search and the
//! compressed plan it leaves on the figure.
//!
//! The search runs from the start and from the goal at once over the 8-neighbourhood, inside the
//! goal's sector, and stops when the two sides meet. It returns the first step and a prefix code
//! for the following steps ([`PathCode`]); the figure walks that code until it runs out and then
//! asks again.

use crate::direction::{Direction, PathCode};
use crate::figure::Cell;
use crate::map::{cell_flags, MapGrid};

/// Cost bound used as "infinity" (the engine keeps g in 29 bits).
const INFINITY: u32 = 0x1FFF_FFFF;
/// Capacity of each side's circular node queue.
const QUEUE: usize = 10_000;
/// Start nodes carry this cost.
const START_COST: u32 = 2;

/// The heuristic in cells: the longer axis plus 13/32 of the shorter one.
pub fn heuristic(a: Cell, b: Cell) -> u32 {
    let dx = u32::from(a.x.abs_diff(b.x));
    let dy = u32::from(a.y.abs_diff(b.y));
    let (long, short) = if dx < dy { (dy, dx) } else { (dx, dy) };
    long + ((short * 13) >> 5)
}

/// What stands on a cell, as far as the search cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occupant {
    /// A figure that will not move out of the way (PATH-01-08 list A).
    Stationary,
    /// Any other figure.
    Mobile,
}

/// A plan: the step to take now and the code for the steps after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub first: Direction,
    pub code: PathCode,
}

/// The outcome of a search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchResult {
    Plan(Plan),
    AlreadyThere,
    NoPath,
}

/// A cell's mark on one side. It belongs to the search whose stamp it carries; any other stamp
/// reads as unmarked, so a new search needs no clearing (ours, perf-r38: the grid-sized arrays
/// were allocated and zeroed for every search).
#[derive(Clone, Copy, Default)]
struct Mark {
    stamp: u16,
    dir: u8,
    g: u32,
}

/// The two sides' marks over a grid, kept between the searches of a thread.
struct Marks {
    sides: [Vec<Mark>; 2],
    /// The stamp of the search that holds them (0 is never a search's).
    stamp: u16,
}

impl Marks {
    /// The marks for a new search over `n` cells: the thread's kept arrays under the next
    /// stamp, or fresh ones. When the stamp wraps, the arrays are cleared once.
    fn take(n: usize) -> Marks {
        let kept = MARKS.with(|m| m.borrow_mut().take());
        let mut marks = match kept {
            Some(m) if m.sides.iter().all(|s| s.len() == n) => m,
            _ => Marks {
                sides: [vec![Mark::default(); n], vec![Mark::default(); n]],
                stamp: 0,
            },
        };
        marks.stamp = marks.stamp.wrapping_add(1);
        if marks.stamp == 0 {
            for side in &mut marks.sides {
                side.fill(Mark::default());
            }
            marks.stamp = 1;
        }
        marks
    }
}

thread_local! {
    static MARKS: std::cell::RefCell<Option<Marks>> = const { std::cell::RefCell::new(None) };
}

#[derive(Clone, Copy, Default)]
struct Node {
    g: u32,
    h: u32,
    cell: Cell,
}

impl Node {
    fn f(&self) -> u32 {
        self.g + self.h
    }
}

struct Side {
    queue: Vec<Node>,
    head: usize,
    tail: usize,
    boundary: usize,
    min_current: u32,
    min_next: u32,
}

impl Side {
    fn new(first: Node) -> Self {
        // The ring is kept between the searches of a thread (ours, perf5-r41): it was a 120 KB
        // allocation, zeroed, per side per search. A slot is only read after the search wrote
        // it (`head` trails `tail`), so stale contents are never seen.
        let mut queue = QUEUES
            .with(|q| q.borrow_mut().pop())
            .filter(|q| q.len() == QUEUE)
            .unwrap_or_else(|| vec![Node::default(); QUEUE]);
        if let Some(slot) = queue.first_mut() {
            *slot = first;
        }
        Side {
            queue,
            head: 0,
            tail: 1,
            boundary: 1,
            min_current: first.f(),
            min_next: INFINITY,
        }
    }

    fn is_empty(&self) -> bool {
        self.head == self.tail
    }

    fn push(&mut self, node: Node) {
        if let Some(slot) = self.queue.get_mut(self.tail) {
            *slot = node;
        }
        self.tail += 1;
        if self.tail == QUEUE {
            self.tail = 0;
        }
    }
}

impl Drop for Side {
    fn drop(&mut self) {
        let queue = std::mem::take(&mut self.queue);
        if queue.len() == QUEUE {
            QUEUES.with(|q| {
                let mut q = q.borrow_mut();
                if q.len() < 4 {
                    q.push(queue);
                }
            });
        }
    }
}

thread_local! {
    /// The queue rings of finished searches, for the next ones.
    static QUEUES: std::cell::RefCell<Vec<Vec<Node>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Where the two sides met: the meeting cell, the direction the expanding side used to reach it,
/// and which side expanded.
struct Meeting {
    cell: Cell,
    dir: Direction,
    from: Cell,
    side: usize,
}

/// The search over one grid. `occupant` says what stands on a cell (the searching figure's own
/// cell is never asked).
pub struct Search<'a, F: Fn(Cell) -> Option<Occupant>> {
    grid: &'a MapGrid,
    occupant: F,
    marks: Marks,
}

impl<F: Fn(Cell) -> Option<Occupant>> Drop for Search<'_, F> {
    fn drop(&mut self) {
        let marks = std::mem::replace(
            &mut self.marks,
            Marks {
                sides: [Vec::new(), Vec::new()],
                stamp: 0,
            },
        );
        MARKS.with(|m| *m.borrow_mut() = Some(marks));
    }
}

impl<'a, F: Fn(Cell) -> Option<Occupant>> Search<'a, F> {
    pub fn new(grid: &'a MapGrid, occupant: F) -> Self {
        let n = usize::from(grid.size()) * usize::from(grid.size());
        Search {
            grid,
            occupant,
            marks: Marks::take(n),
        }
    }

    fn index(&self, cell: Cell) -> Option<usize> {
        let s = self.grid.size();
        (cell.x < s && cell.y < s)
            .then(|| usize::from(cell.y) * usize::from(s) + usize::from(cell.x))
    }

    fn mark(&self, side: usize, cell: Cell) -> Option<Mark> {
        let i = self.index(cell)?;
        let stamp = self.marks.stamp;
        self.marks
            .sides
            .get(side)?
            .get(i)
            .copied()
            .filter(|m| m.stamp == stamp)
    }

    fn set_mark(&mut self, side: usize, cell: Cell, dir: u8, g: u32) {
        if let Some(i) = self.index(cell) {
            let stamp = self.marks.stamp;
            if let Some(m) = self.marks.sides.get_mut(side).and_then(|v| v.get_mut(i)) {
                *m = Mark { stamp, dir, g };
            }
        }
    }

    /// Searchable: off the border ring.
    fn searchable(&self, cell: Cell) -> bool {
        let s = self.grid.size();
        cell.x > 0 && cell.y > 0 && cell.x < s.saturating_sub(1) && cell.y < s.saturating_sub(1)
    }

    fn step_cost(&self, cell: Cell, dir: Direction, start: Cell, tile_cost: u32) -> u32 {
        // The entered cell's terrain cost: the tile table's byte 10 (PATH-01-02, WORLD-01-02;
        // 0x006CFCE5 reads it through 0x006D6950, unclamped). The caller already read the cell.
        let c = tile_cost;
        let mut g = c;
        if dir.is_diagonal() {
            g += (c * 13) >> 5;
        }
        match (self.occupant)(cell) {
            Some(Occupant::Stationary) => g += 500,
            Some(Occupant::Mobile) => {
                g += match heuristic(cell, start) {
                    1 => 50,
                    2 => 40,
                    3 => 30,
                    4 => 20,
                    5 => 10,
                    _ => 0,
                }
            }
            None => {}
        }
        g
    }

    /// Search from `start` to `goal` (pathing mode 1, PATH-01-04).
    pub fn run(&mut self, start: Cell, goal: Cell) -> SearchResult {
        if start == goal {
            return SearchResult::AlreadyThere;
        }
        let Some(m) = self.meet(start, goal) else {
            return SearchResult::NoPath;
        };
        match self.read_route(&m) {
            Some((start_side, goal_side)) => encode_halves(&start_side, &goal_side, m.cell == goal)
                .map_or(SearchResult::NoPath, SearchResult::Plan),
            None => SearchResult::NoPath,
        }
    }

    /// The number of steps of the route from `start` to `goal`, `None` when there is none: the
    /// same search read out as a step count (the formation form 0x006D06D1 with the count
    /// 0x006CF35E, which the claim validator's enemy test calls through 0x006CF558).
    pub fn steps(&mut self, start: Cell, goal: Cell) -> Option<u32> {
        if start == goal {
            return Some(0);
        }
        let m = self.meet(start, goal)?;
        let (start_side, goal_side) = self.read_route(&m)?;
        u32::try_from(start_side.len() + goal_side.len()).ok()
    }

    /// The two-sided search loop: where the sides met on the cheapest route, if they met.
    fn meet(&mut self, start: Cell, goal: Cell) -> Option<Meeting> {
        let goal_sector = self.grid.sector(goal);
        let mut sides = [
            Side::new(Node {
                g: START_COST,
                h: heuristic(start, goal),
                cell: start,
            }),
            Side::new(Node {
                g: START_COST,
                h: heuristic(goal, start),
                cell: goal,
            }),
        ];
        self.set_mark(0, start, 0x20, START_COST);
        self.set_mark(1, goal, 0x20, START_COST);

        let mut meet_count: u32 = 0;
        let mut best_total = INFINITY;
        let mut meeting: Option<Meeting> = None;

        while !sides.iter().all(Side::is_empty) && meet_count != 0xFFFF {
            for s in 0..2usize {
                let [side0, side1] = &mut sides;
                let (this, other_side) = if s == 0 {
                    (side0, side1)
                } else {
                    (side1, side0)
                };
                if this.is_empty() || (s == 1 && meet_count == 0xFFFF) {
                    continue;
                }
                let target = if s == 0 { goal } else { start };
                let node = this.queue.get(this.head).copied().unwrap_or_default();
                let m = this.min_current;
                if node.f() > (m + 1 + m / 8) * 3 {
                    this.push(node);
                    this.min_next = this.min_next.min(node.f());
                } else {
                    // Expansion reads the cell's current cost, which may have improved since the
                    // node was queued (an improvement only rewrites the mark, it is not re-queued).
                    let base = self.mark(s, node.cell).map_or(node.g, |m| m.g);
                    let other_min = other_side.min_current;
                    let cell_bits = self.grid.cell(node.cell).map_or(0, |c| c.path_bits);
                    for d in 0..8u8 {
                        if cell_bits & (1 << d) == 0 {
                            continue;
                        }
                        let dir = Direction::new(d);
                        let Some(p) = node.cell.step(dir) else {
                            continue;
                        };
                        if !self.searchable(p) {
                            continue;
                        }
                        let own = self.mark(s, p);
                        if let Some(o) = own {
                            if base >= o.g {
                                continue;
                            }
                        }
                        let grid = self.grid;
                        let Some(pc) = grid.cell(p) else {
                            continue;
                        };
                        if pc.sector != goal_sector || pc.path_bits == 0 {
                            continue;
                        }
                        let g = base
                            + self.step_cost(
                                p,
                                dir,
                                start,
                                u32::from(grid.tile(pc.tile).walk_cost()),
                            );
                        let other = 1 - s;
                        if let Some(o) = own {
                            if g < o.g {
                                self.set_mark(s, p, d, g);
                            }
                        } else if let Some(theirs) = self.mark(other, p) {
                            meet_count += 1;
                            if theirs.g + g < best_total {
                                best_total = theirs.g + g;
                                meeting = Some(Meeting {
                                    cell: p,
                                    dir,
                                    from: node.cell,
                                    side: s,
                                });
                            }
                            if meet_count == 1 && p == goal {
                                meet_count = 0xFFFF;
                            }
                        } else {
                            let h = heuristic(p, target);
                            // After a meeting, queue only what can still beat it: against the
                            // other side's current minimum and against the own target.
                            let worth = meet_count == 0
                                || (g.saturating_add(other_min) < best_total && g + h < best_total);
                            if worth {
                                self.set_mark(s, p, d, g);
                                this.push(Node { g, h, cell: p });
                                this.min_next = this.min_next.min(g + h);
                            }
                        }
                    }
                }
                let side = this;
                side.head += 1;
                if side.head == QUEUE {
                    side.head = 0;
                }
                if side.head == side.boundary {
                    side.min_current = side.min_next;
                    side.min_next = INFINITY;
                    side.boundary = side.tail;
                } else {
                    side.min_current = side.min_current.min(node.f());
                }
            }
        }

        meeting
    }

    /// The one-sided search of pathing modes 2 and 3 (0x006D0362, 0x006D0D6C, relax 0x006CF797):
    /// from `start` to the cheapest cell of `goals`, steering by the distance to `target`. It
    /// stops only when the queue is empty; once a goal is reached, cells are queued only while
    /// they can still beat the best goal. `max_range` is the figure's attack range byte.
    pub fn run_goals(
        &mut self,
        start: Cell,
        target: Cell,
        goals: &GoalSet,
        max_range: u32,
        kind: OneSided,
    ) -> SearchResult {
        if goals.contains(start) {
            return SearchResult::AlreadyThere;
        }
        let sector = self.grid.sector(start);
        // The search only ever enters the start's sector; if no goal lies in it, the answer is
        // NoPath before a single node is expanded (the ring search of a talk across a sector
        // boundary used to walk its whole component first; r47).
        if !goals.any_in_sector(sector) {
            return SearchResult::NoPath;
        }
        let first = Node {
            g: START_COST,
            h: heuristic(start, target),
            cell: start,
        };
        let mut side = Side::new(first);
        if kind == OneSided::Approach {
            self.set_mark(0, start, 0x20, START_COST);
        }
        let mut best_total = INFINITY;
        let mut best: Option<Cell> = None;
        let mut found = false;

        while !side.is_empty() {
            let node = side.queue.get(side.head).copied().unwrap_or_default();
            let m = side.min_current;
            if node.f() > (m + 1 + m / 8) * 3 {
                side.push(node);
                side.min_next = side.min_next.min(node.f());
            } else {
                let base = self.mark(0, node.cell).map_or(node.g, |m| m.g);
                let cell_bits = self.grid.cell(node.cell).map_or(0, |c| c.path_bits);
                for d in 0..8u8 {
                    if cell_bits & (1 << d) == 0 {
                        continue;
                    }
                    let dir = Direction::new(d);
                    let Some(p) = node.cell.step(dir) else {
                        continue;
                    };
                    if !self.searchable(p) {
                        continue;
                    }
                    let is_goal = goals.contains(p);
                    let own = if is_goal { None } else { self.mark(0, p) };
                    if let Some(o) = own {
                        if base >= o.g {
                            continue;
                        }
                    }
                    let grid = self.grid;
                    let Some(pc) = grid.cell(p) else {
                        continue;
                    };
                    if pc.sector != sector || pc.path_bits == 0 {
                        continue;
                    }
                    let g = base
                        + self.step_cost(p, dir, start, u32::from(grid.tile(pc.tile).walk_cost()));
                    if is_goal {
                        found = true;
                        if g < best_total {
                            best_total = g;
                            best = Some(p);
                            self.set_mark(0, p, d, g);
                        }
                    } else if let Some(o) = own {
                        if g < o.g {
                            self.set_mark(0, p, d, g);
                        }
                    } else {
                        let h = heuristic(p, target);
                        let worth = !found
                            || (g.saturating_add(side.min_next) < best_total
                                && (g + h).saturating_sub(max_range) < best_total);
                        if worth {
                            self.set_mark(0, p, d, g);
                            side.push(Node { g, h, cell: p });
                            side.min_next = side.min_next.min(g + h);
                        }
                    }
                }
            }
            side.head += 1;
            if side.head == QUEUE {
                side.head = 0;
            }
            if side.head == side.boundary {
                side.min_current = side.min_next;
                side.min_next = INFINITY;
                side.boundary = side.tail;
            } else {
                side.min_current = side.min_current.min(node.f());
            }
        }

        let Some(end) = best.filter(|_| found) else {
            return SearchResult::NoPath;
        };
        let Some(mut route) = self.chain_between(start, end) else {
            return SearchResult::NoPath;
        };
        if kind == OneSided::Approach {
            route.truncate(1 + approach_keep(route.len().saturating_sub(1)));
        }
        encode(&route).map_or(SearchResult::NoPath, SearchResult::Plan)
    }

    /// The directions from `start` to `cell` along side-0 marks.
    fn chain_from_start(&self, cell: Cell) -> Option<Vec<Direction>> {
        let mut out = Vec::new();
        let mut at = cell;
        for _ in 0..1000 {
            let mark = self.mark(0, at)?;
            if mark.dir == 0x20 {
                out.reverse();
                return Some(out);
            }
            let d = Direction::new(mark.dir);
            out.push(d);
            at = at.step(d.opposite())?;
        }
        None
    }

    /// The directions from `start` to `end` along side-0 marks, ending where the chain reaches
    /// the start cell (which a ring search leaves unmarked).
    fn chain_between(&self, start: Cell, end: Cell) -> Option<Vec<Direction>> {
        let mut out = Vec::new();
        let mut at = end;
        for _ in 0..1000 {
            if at == start {
                out.reverse();
                return Some(out);
            }
            let mark = self.mark(0, at)?;
            let d = Direction::new(mark.dir);
            out.push(d);
            at = at.step(d.opposite())?;
        }
        None
    }

    /// The directions from `cell` to the goal along side-1 marks.
    fn chain_to_goal(&self, cell: Cell) -> Option<Vec<Direction>> {
        let mut out = Vec::new();
        let mut at = cell;
        for _ in 0..1000 {
            let mark = self.mark(1, at)?;
            if mark.dir == 0x20 {
                return Some(out);
            }
            let travel = Direction::new(mark.dir).opposite();
            out.push(travel);
            at = at.step(travel)?;
        }
        None
    }

    /// The route split at the meeting cell: the steps from the start to it, and from it to the
    /// goal.
    fn read_route(&self, m: &Meeting) -> Option<(Vec<Direction>, Vec<Direction>)> {
        if m.side == 0 {
            let mut start_side = self.chain_from_start(m.from)?;
            start_side.push(m.dir);
            Some((start_side, self.chain_to_goal(m.cell)?))
        } else {
            let start_side = self.chain_from_start(m.cell)?;
            let mut goal_side = vec![m.dir.opposite()];
            goal_side.extend(self.chain_to_goal(m.from)?);
            Some((start_side, goal_side))
        }
    }
}

/// The set of cells a one-sided search is allowed to end on (PATH-01-05, PATH-01-T4).
///
/// A small bitset over the box the goals span (at most `(2 * max_range + 1)^2` cells): the
/// search asks `contains` once per neighbour, which was a hash lookup into a `HashSet<Cell>` when
/// a 256-caster fight built dozens of these per tick (perf-r47's path spike; r47). The sectors of
/// the cells are kept too, so a search whose start sector holds no goal returns `NoPath` without
/// expanding anything (the search never leaves the start's sector).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GoalSet {
    origin: Cell,
    width: u32,
    height: u32,
    bits: Vec<u64>,
    sectors: Vec<u16>,
    count: usize,
}

impl GoalSet {
    /// An empty set over the box with `width` x `height` cells from `origin`.
    fn new(origin: Cell, width: u32, height: u32) -> GoalSet {
        let cells = u64::from(width) * u64::from(height);
        let words = usize::try_from(cells.div_ceil(64)).unwrap_or(0);
        GoalSet {
            origin,
            width,
            height,
            bits: vec![0; words],
            sectors: Vec::new(),
            count: 0,
        }
    }

    fn index(&self, cell: Cell) -> Option<usize> {
        let x = u32::from(cell.x).checked_sub(u32::from(self.origin.x))?;
        let y = u32::from(cell.y).checked_sub(u32::from(self.origin.y))?;
        if x >= self.width || y >= self.height {
            return None;
        }
        usize::try_from(u64::from(y) * u64::from(self.width) + u64::from(x)).ok()
    }

    pub fn contains(&self, cell: Cell) -> bool {
        let Some(i) = self.index(cell) else {
            return false;
        };
        self.bits
            .get(i / 64)
            .is_some_and(|w| w & (1u64 << (i % 64)) != 0)
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn insert(&mut self, cell: Cell, sector: u16) {
        let Some(i) = self.index(cell) else {
            return;
        };
        let Some(word) = self.bits.get_mut(i / 64) else {
            return;
        };
        let mask = 1u64 << (i % 64);
        if *word & mask == 0 {
            *word |= mask;
            self.count += 1;
            if !self.sectors.contains(&sector) {
                self.sectors.push(sector);
            }
        }
    }

    /// Whether a goal cell lies in `sector`: the one-sided search only ever enters its start's
    /// sector, so an empty answer is `NoPath` without the search.
    fn any_in_sector(&self, sector: u16) -> bool {
        self.sectors.contains(&sector)
    }
}

/// The goal cells of an approach (pathing mode 2, 0x00750C25 with the candidate test 0x0075083D):
/// every cell around `target` within `max_range` (squared distance at most `max(range^2, 2)`)
/// that is not held by another figure (at every range: the test comes before the split by range),
/// is not blocked and is at least `min_range` away by the engine's distance. A longer range (a
/// spell) also needs the cell to lie in `sector` and to be seen from the target: the horizon
/// sweep of the sight field, run from the target's cell with the figure eye (0x0075083D's
/// `max != 1` arm). The target cell itself is never a goal.
pub fn approach_goals(
    grid: &MapGrid,
    target: Cell,
    min_range: u32,
    max_range: u32,
    sector: u16,
    held_by_other: impl Fn(Cell) -> bool,
) -> GoalSet {
    let reach = i32::try_from(max_range).unwrap_or(0);
    let side = u32::try_from(2 * reach + 1).unwrap_or(0);
    let mut goals = GoalSet::new(
        Cell::new(
            target.x.saturating_sub(u16::try_from(reach).unwrap_or(0)),
            target.y.saturating_sub(u16::try_from(reach).unwrap_or(0)),
        ),
        side,
        side,
    );
    if max_range == 1 {
        // Reach 1: no sector and no sight test, only the free cell in the reach band.
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (Ok(x), Ok(y)) = (
                    u16::try_from(i32::from(target.x) + dx),
                    u16::try_from(i32::from(target.y) + dy),
                ) else {
                    continue;
                };
                let cell = Cell::new(x, y);
                let Some(state) = grid.cell(cell) else {
                    continue;
                };
                let (ux, uy) = (dx.unsigned_abs(), dy.unsigned_abs());
                if ux * ux + uy * uy > 2 {
                    continue;
                }
                if state.flags & cell_flags::BLOCKED != 0 || heuristic(target, cell) < min_range {
                    continue;
                }
                if held_by_other(cell) {
                    continue;
                }
                goals.insert(cell, state.sector);
            }
        }
        return goals;
    }
    // Reach above 1: the engine's own horizon sweep from the target (0x00750C25 with the
    // candidate test 0x0075083D's `max != 1` arm): every candidate the sweep does not reject
    // (not another figure's cell, not blocked) is tested for sight from the target's cell, and
    // only a seen cell in the band and in the walker's sector becomes a goal.
    struct Goals<'a, H> {
        grid: &'a MapGrid,
        goals: &'a mut GoalSet,
        target: Cell,
        min_range: u32,
        sector: u16,
        held: &'a H,
        size: u16,
    }
    impl<H: Fn(Cell) -> bool> crate::ai::Sweep for Goals<'_, H> {
        fn skip(&self, cell: Cell) -> bool {
            // 0x006FE5B0: a cell off the grid; 0x006790E0 / 0x0074F010: another figure's cell
            // returns from 0x0075083D before its height is read, so it raises no horizon.
            cell.x >= self.size || cell.y >= self.size || (self.held)(cell)
        }
        fn cell(
            &mut self,
            cell: Cell,
            _: u32,
            flags: u16,
            single: Option<bool>,
            seen: bool,
        ) -> bool {
            if single.is_some() || !seen {
                return false;
            }
            if flags & cell_flags::BLOCKED != 0 || heuristic(self.target, cell) < self.min_range {
                return false;
            }
            let Some(state) = self.grid.cell(cell) else {
                return false;
            };
            if state.sector != self.sector {
                return false;
            }
            self.goals.insert(cell, state.sector);
            true
        }
    }
    // The sweep takes the cell's top as the grid's height, which is what the goal test reads
    // (0x006791F0). A test grid that is not a World has no figure or object tables; the sweep
    // lives on World, so the caller passes the same grid in.
    let mut sweep = Goals {
        grid,
        goals: &mut goals,
        target,
        min_range,
        sector,
        held: &held_by_other,
        size: grid.size(),
    };
    crate::ai::sweep_grid(
        grid,
        target,
        u16::try_from(max_range).unwrap_or(u16::MAX),
        crate::ai::EYE,
        &mut sweep,
    );
    goals
}

/// The goal cells of a ring approach (pathing mode 3, 0x006D19E4): the cells of the square rings
/// `min_ring ..= max_ring` around `target` that are in the grid, have path bits, carry no work
/// mark, and hold no figure that stays put. Ring 0 is the target cell. A minimum ring above 1
/// starts the engine's table walk at the end of that ring (index `(4m + 4) * m`), so only the
/// rings beyond it count here.
pub fn ring_goals(
    grid: &MapGrid,
    target: Cell,
    min_ring: u32,
    max_ring: u32,
    occupant: impl Fn(Cell) -> Option<Occupant>,
) -> GoalSet {
    let first = if min_ring >= 2 {
        min_ring + 1
    } else {
        min_ring
    };
    let reach = i32::try_from(max_ring).unwrap_or(0);
    let side = u32::try_from(2 * reach + 1).unwrap_or(0);
    let mut goals = GoalSet::new(
        Cell::new(
            target.x.saturating_sub(u16::try_from(reach).unwrap_or(0)),
            target.y.saturating_sub(u16::try_from(reach).unwrap_or(0)),
        ),
        side,
        side,
    );
    for dy in -reach..=reach {
        for dx in -reach..=reach {
            let ring = dx.unsigned_abs().max(dy.unsigned_abs());
            if ring < first {
                continue;
            }
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(target.x) + dx),
                u16::try_from(i32::from(target.y) + dy),
            ) else {
                continue;
            };
            let cell = Cell::new(x, y);
            let Some(state) = grid.cell(cell) else {
                continue;
            };
            if state.path_bits == 0
                || state.flags & (cell_flags::WORK | cell_flags::BLOCKED) != 0
                || occupant(cell) == Some(Occupant::Stationary)
            {
                continue;
            }
            goals.insert(cell, state.sector);
        }
    }
    goals
}

/// How a one-sided search treats its start cell and the plan it leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OneSided {
    /// Pathing mode 2 (0x006D0362): the start is marked, the stored plan is cut to the first step
    /// and at most four more.
    Approach,
    /// Pathing mode 3 (0x006D0D6C): the start stays unmarked, the whole plan is stored.
    Ring,
}

/// How many steps after the first a mode-2 plan keeps, given how many it found (0x006D3349).
fn approach_keep(rest: usize) -> usize {
    match rest {
        0..=2 => rest,
        3 | 4 => 2,
        5..=7 => 3,
        _ => 4,
    }
}

/// The prefix code of one step after `previous`, or `None` for a reversal (not encodable).
fn code_for(previous: Direction, next: Direction) -> Option<(u32, u32)> {
    let turn = (i32::from(next.index()) - i32::from(previous.index())).rem_euclid(8);
    match turn {
        0 => Some((0b10, 2)),
        1 => Some((0b11, 2)),
        7 => Some((0b00, 2)),
        6 => Some((0b0100, 4)),
        5 => Some((0b0101, 4)),
        2 => Some((0b0110, 4)),
        3 => Some((0b0111, 4)),
        _ => None,
    }
}

/// Writes codes from bit 32 down; stops at 4 bits left or at a reversal.
struct CodeWriter {
    code: u32,
    cursor: u32,
    ok: bool,
}

impl CodeWriter {
    fn has_room(&self) -> bool {
        self.ok && self.cursor > 4
    }

    fn write(&mut self, previous: Direction, next: Direction) {
        match code_for(previous, next) {
            Some((bits, width)) => {
                self.cursor -= width;
                self.code |= bits << self.cursor;
            }
            None => self.ok = false,
        }
    }
}

/// Encode a plan from the route's two halves, as the engine does after a meeting (PATH-01-06):
/// the first step, then the codes of the start-side steps, then as many goal-side steps as a
/// rough bit budget allows (2 bits counted for a straight step, 4 for any turn), each phase
/// stopping when 4 bits or fewer are left or at a reversal; a terminating 1 bit follows the last
/// code. Without any code the plan's code is 0.
pub fn encode_halves(
    start_side: &[Direction],
    goal_side: &[Direction],
    meeting_is_goal: bool,
) -> Option<Plan> {
    let (&first, start_rest) = match start_side.split_first() {
        Some(split) => split,
        None => {
            let (&first, rest) = goal_side.split_first()?;
            return encode_halves(&[first], rest, meeting_is_goal && rest.is_empty());
        }
    };
    let mut w = CodeWriter {
        code: 0,
        cursor: 32,
        ok: true,
    };
    let mut previous = first;
    for &d in start_rest {
        if !w.has_room() {
            break;
        }
        w.write(previous, d);
        if w.ok {
            previous = d;
        }
    }
    if w.has_room() && !meeting_is_goal {
        let mut budget = w.cursor;
        let mut last = previous;
        let mut gathered = Vec::new();
        for &d in goal_side {
            if budget <= 4 {
                break;
            }
            gathered.push(d);
            budget -= if d == last { 2 } else { 4 };
            last = d;
        }
        if let Some((&head, tail)) = gathered.split_first() {
            w.write(previous, head);
            let mut prev = head;
            for &d in tail {
                if !w.has_room() {
                    break;
                }
                w.write(prev, d);
                prev = d;
            }
        }
    }
    let mut code = w.code;
    if w.cursor < 32 {
        code |= 1 << (w.cursor - 1);
    }
    Some(Plan {
        first,
        code: PathCode(code),
    })
}

/// Encode a whole route whose start side runs to the goal (no goal-side half).
pub fn encode(route: &[Direction]) -> Option<Plan> {
    encode_halves(route, &[], true)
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

    /// The step cost is the entered cell's tile-table walk cost (WORLD-01-02): a strip of
    /// expensive ground is worth going around when the detour is cheap enough.
    #[test]
    fn the_search_pays_the_terrain_cost_of_the_cells_it_enters() {
        let mut grid = MapGrid::flat(16);
        for y in 2..13u16 {
            if let Some(c) = grid.cells.get_mut(usize::from(y) * 16 + 8) {
                c.tile = 2;
            }
        }
        grid.recompute_path_bits();
        let free = |_: Cell| None;
        let mut cross = |cost: u8| {
            grid.tiles[2].bytes[10] = cost;
            Search::new(&grid, free).steps(Cell::new(6, 8), Cell::new(10, 8))
        };
        // Ordinary ground: straight east, four cells.
        assert_eq!(cross(10), Some(4));
        // At 100 a cell the strip is worth going around, past its south end.
        let detour = cross(100).expect("a route exists");
        assert!(detour > 8, "the detour takes {detour} steps");
        // And the plan's first step does not charge into the strip.
        let SearchResult::Plan(plan) =
            Search::new(&grid, free).run(Cell::new(6, 8), Cell::new(10, 8))
        else {
            panic!("a route exists");
        };
        assert_ne!(plan.first.delta(), (1, 0));
    }

    #[test]
    fn a_kept_mark_array_searches_like_a_fresh_one_across_stamps_and_the_wrap() {
        let grid = MapGrid::flat(64);
        let blocked = |c: Cell| (c.x == 25 && c.y < 40).then_some(Occupant::Stationary);
        let run = |from: Cell, to: Cell| Search::new(&grid, blocked).run(from, to);
        let (a, b) = (
            (Cell::new(20, 20), Cell::new(30, 28)),
            (Cell::new(40, 10), Cell::new(12, 50)),
        );
        // On a fresh thread, every search allocates its own marks.
        let fresh = std::thread::scope(|s| {
            s.spawn(|| {
                let first = run(a.0, a.1);
                MARKS.with(|m| *m.borrow_mut() = None);
                (first, Search::new(&grid, blocked).run(b.0, b.1))
            })
            .join()
            .unwrap()
        });
        assert_eq!(run(a.0, a.1), fresh.0);
        assert_eq!(run(b.0, b.1), fresh.1);
        assert_eq!(run(a.0, a.1), fresh.0);
        // The stamp wraps: the arrays are cleared, not misread.
        MARKS.with(|m| {
            if let Some(marks) = m.borrow_mut().as_mut() {
                marks.stamp = u16::MAX;
            }
        });
        assert_eq!(run(b.0, b.1), fresh.1);
        assert_eq!(run(a.0, a.1), fresh.0);
    }

    #[test]
    fn a_straight_open_line_is_walked_straight() {
        let grid = MapGrid::flat(64);
        let mut search = Search::new(&grid, |_| None);
        let SearchResult::Plan(plan) = search.run(Cell::new(20, 20), Cell::new(20, 28)) else {
            panic!("no plan");
        };
        assert_eq!(plan.first, Direction::new(6));
        assert_eq!(
            plan.code,
            PathCode(0xAAAA_0000),
            "seven more straight steps and the terminator"
        );
    }

    #[test]
    fn a_melee_approach_may_end_on_any_free_neighbour() {
        let grid = MapGrid::flat(64);
        let target = Cell::new(30, 30);
        let goals = approach_goals(&grid, target, 1, 1, grid.sector(target), |_| false);
        assert_eq!(goals.len(), 8);
        assert!(!goals.contains(target));
        // Cells held by other figures drop out; a larger minimum leaves nothing in range 1.
        let held = |c: Cell| c == Cell::new(31, 30);
        assert_eq!(
            approach_goals(&grid, target, 1, 1, grid.sector(target), held).len(),
            7
        );
        assert!(approach_goals(&grid, target, 2, 1, grid.sector(target), |_| false).is_empty());
    }

    /// PATH-01-T4 rule 2: another figure's cell is no goal at any reach (0x0075083D tests the
    /// figure before it splits by reach), so a caster walks past the friend on the nearest cell.
    #[test]
    fn a_long_approach_never_ends_on_another_figures_cell() {
        let grid = MapGrid::flat(64);
        let target = Cell::new(30, 30);
        let held = |c: Cell| c == Cell::new(30, 35);
        let goals = approach_goals(&grid, target, 1, 5, grid.sector(target), held);
        assert!(!goals.contains(Cell::new(30, 35)), "a friend stands there");
        let free = approach_goals(&grid, target, 1, 5, grid.sector(target), |_| false);
        assert!(free.contains(Cell::new(30, 35)));
        assert_eq!(goals.len() + 1, free.len(), "only that cell drops out");
    }

    /// PATH-01-T4 rule 2/4: the figure test of 0x0075083D stands before the height read and
    /// horizon update, so another figure's cell (even a blocking ridge cell) raises no horizon.
    #[test]
    fn a_figure_on_a_ridge_raises_no_horizon_for_the_approach_sweep() {
        let mut grid = MapGrid::flat(64);
        let target = Cell::new(30, 30);
        for y in [32u16, 33] {
            for x in 25..=35 {
                grid.or_flags(
                    Cell::new(x, y),
                    cell_flags::BLOCKED | cell_flags::BUILDING_FIELD,
                );
            }
        }
        let held = |c: Cell| (32..=33).contains(&c.y) && (25..=35).contains(&c.x);
        let goals = approach_goals(&grid, target, 1, 8, grid.sector(target), held);
        assert!(
            !goals.contains(Cell::new(30, 32)),
            "a figure's cell is no goal"
        );
        assert!(
            goals.contains(Cell::new(30, 38)),
            "the ridge cells hold figures: skipped before their height, they raise no horizon"
        );
        let bare = approach_goals(&grid, target, 1, 8, grid.sector(target), |_| false);
        assert!(
            !bare.contains(Cell::new(30, 38)),
            "without figures the same ridge shades the cell behind it"
        );
    }

    /// PATH-01-T4 rule 4: a reach above 1 needs sight from the target (0x0075083D's `max != 1`
    /// arm, the horizon sweep of 0x00750C25 from the target's cell with the figure eye).
    #[test]
    fn a_long_approach_needs_sight_from_the_target() {
        let mut grid = MapGrid::flat(64);
        let target = Cell::new(30, 30);
        // Flat ground: every free cell of the disc in the band is a goal (no height shades).
        let flat = approach_goals(&grid, target, 1, 8, grid.sector(target), |_| false);
        let disc = (-8i32..=8)
            .flat_map(|dy| (-8i32..=8).map(move |dx| (dx, dy)))
            .filter(|&(dx, dy)| dx != 0 || dy != 0)
            .filter(|&(dx, dy)| dx * dx + dy * dy <= 64)
            .count();
        assert_eq!(flat.len(), disc, "on flat ground the whole disc is seen");
        assert!(flat.contains(Cell::new(38, 30)));
        assert!(!flat.contains(Cell::new(39, 30)), "outside the reach");
        // A ridge two cells deep hides the ground behind it: blocked building-field cells
        // raise their top by 500 (the sweep's SHADE), so the ridge at (30, 33) shades (30, 38).
        for y in [32u16, 33] {
            for x in 25..=35 {
                grid.or_flags(
                    Cell::new(x, y),
                    cell_flags::BLOCKED | cell_flags::BUILDING_FIELD,
                );
            }
        }
        let ridge = approach_goals(&grid, target, 1, 8, grid.sector(target), |_| false);
        assert!(ridge.contains(Cell::new(30, 31)), "in front of the ridge");
        assert!(
            !ridge.contains(Cell::new(30, 38)),
            "hidden behind the ridge"
        );
        assert!(
            !ridge.contains(Cell::new(34, 38)),
            "hidden on the diagonal too"
        );
        assert!(
            ridge.contains(Cell::new(38, 30)),
            "round the end of the ridge"
        );
        // Without a ridge the same cell was a goal.
        assert!(flat.contains(Cell::new(30, 38)));
        // Only the walker's sector: a grid whose cells are another sector has no long goals.
        let other = approach_goals(&grid, target, 1, 8, grid.sector(target) + 1, |_| false);
        assert!(other.is_empty());
    }

    #[test]
    fn a_long_approach_covers_the_disc_and_stops_at_the_first_cell_of_it() {
        let grid = MapGrid::flat(64);
        let target = Cell::new(30, 30);
        let goals = approach_goals(&grid, target, 1, 5, grid.sector(target), |_| false);
        assert!(goals.contains(Cell::new(35, 30)));
        assert!(!goals.contains(Cell::new(36, 30)));
        assert!(!goals.contains(Cell::new(34, 34)), "32 > 25");
        let mut search = Search::new(&grid, |_| None);
        let SearchResult::Plan(plan) =
            search.run_goals(Cell::new(30, 50), target, &goals, 5, OneSided::Approach)
        else {
            panic!("no plan");
        };
        // Straight north; a mode-2 plan keeps the first step and at most four more.
        assert_eq!(plan.first, Direction::new(2));
        assert_eq!(
            plan.code,
            PathCode(0xAA80_0000),
            "four straight codes and the terminator"
        );
        // Standing in the goal set is already there.
        assert_eq!(
            search.run_goals(Cell::new(34, 30), target, &goals, 5, OneSided::Approach),
            SearchResult::AlreadyThere
        );
    }

    #[test]
    fn a_ring_approach_stores_the_whole_plan() {
        let grid = MapGrid::flat(64);
        let target = Cell::new(30, 30);
        let goals = ring_goals(&grid, target, 1, 3, |_| None);
        assert_eq!(goals.len(), 48);
        assert!(!goals.contains(target));
        let mut search = Search::new(&grid, |_| None);
        let SearchResult::Plan(plan) =
            search.run_goals(Cell::new(30, 50), target, &goals, 3, OneSided::Ring)
        else {
            panic!("no plan");
        };
        assert_eq!(plan.first, Direction::new(2));
        // Sixteen codes of two bits would not fit: the plan is full of straight steps.
        assert_eq!(plan.code, PathCode(0xAAAA_AAA8));
        // Cells held by figures that stay put are no goals.
        let still = |c: Cell| {
            (c.x.abs_diff(30) <= 1 && c.y.abs_diff(30) <= 1).then_some(Occupant::Stationary)
        };
        assert_eq!(ring_goals(&grid, target, 1, 3, still).len(), 48 - 8);
    }

    #[test]
    fn a_minimum_ring_above_one_skips_its_own_ring() {
        // The engine's table walk starts at the end of ring m for m >= 2 (0x006D19E4).
        let grid = MapGrid::flat(64);
        let target = Cell::new(30, 30);
        assert_eq!(ring_goals(&grid, target, 2, 3, |_| None).len(), 24);
        assert_eq!(ring_goals(&grid, target, 0, 1, |_| None).len(), 9);
    }

    #[test]
    fn a_mode_2_plan_is_cut_to_the_first_step_and_four_more() {
        assert_eq!(approach_keep(0), 0);
        assert_eq!(approach_keep(2), 2);
        assert_eq!(approach_keep(3), 2);
        assert_eq!(approach_keep(4), 2);
        assert_eq!(approach_keep(5), 3);
        assert_eq!(approach_keep(7), 3);
        assert_eq!(approach_keep(8), 4);
        assert_eq!(approach_keep(40), 4);
    }

    #[test]
    fn the_heuristic_counts_the_long_axis_and_13_32_of_the_short() {
        assert_eq!(heuristic(Cell::new(0, 0), Cell::new(10, 0)), 10);
        assert_eq!(heuristic(Cell::new(0, 0), Cell::new(10, 10)), 14);
        assert_eq!(heuristic(Cell::new(5, 5), Cell::new(2, 9)), 5);
    }

    /// The traced T-000 code 0xACAAA800 is ten codes and a terminator: 10 10 11 00 10*6.
    #[test]
    fn encoding_reproduces_a_traced_code() {
        let d = Direction::new;
        let route = [
            d(2),
            d(2),
            d(2),
            d(3),
            d(2),
            d(2),
            d(2),
            d(2),
            d(2),
            d(2),
            d(2),
        ];
        let plan = encode(&route).unwrap();
        assert_eq!(plan.first, d(2));
        assert_eq!(plan.code, PathCode(0xACAA_A800));
    }
}

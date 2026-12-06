// SPDX-License-Identifier: GPL-3.0-or-later
//! The path adapter (`SF2-WORLD-PATH`): a resumable best-first search over the [`NodeGrid`], and the
//! scheduler that feeds it a fixed node budget per tick.
//!
//! The engine's scheduler (`src: 0x00A88F30 [decomp]`, loop `src: 0x00A89980 [decomp]`) keeps a
//! FIFO of requests; each tick its budget (10,000 nodes by default) is divided among up to 10
//! queued requests, each is stepped with its share and reports the nodes it used. The search below
//! is this crate's own: an A* over eight neighbours with integer octile costs. The engine's cost
//! table, tie-breaking and what happens to the unused part of a share are **open**; so is the
//! clearance a unit of a given size needs (the `min_state` of a request), and runtime obstacles
//! (buildings, objects), which are not on the grid at all.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};

use crate::grid::NodeGrid;

/// The default per-tick budget, in expanded nodes (`src: 0x00A88F30`).
pub const DEFAULT_BUDGET: u32 = 10_000;

/// The most requests one tick steps (`src: 0x00A89980`).
pub const DEFAULT_BATCH: usize = 10;

const STRAIGHT: u32 = 10;
const DIAGONAL: u32 = 14;

/// A node position `(x, y)` on the node grid.
pub type Node = (u32, u32);

/// A request's number: handed out in order, never reused.
pub type RequestId = u64;

/// How a search ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathOutcome {
    /// The nodes from start to goal, both included.
    Found(Vec<Node>),
    /// The goal cannot be reached, or the start or goal is not walkable.
    NoPath,
}

#[derive(Debug, Clone, Copy)]
struct Record {
    cost: u32,
    parent: Option<usize>,
    closed: bool,
}

/// One search, resumable across ticks.
#[derive(Debug, Clone)]
pub struct Search {
    start: Node,
    goal: Node,
    min_state: u8,
    // (f, h, index) in a min-heap; the index is the final tie-break so runs are reproducible.
    open: BinaryHeap<Reverse<(u32, u32, usize)>>,
    seen: BTreeMap<usize, Record>,
    started: bool,
    expanded: u64,
}

impl Search {
    /// A search from `start` to `goal` over nodes whose state is at least `min_state`.
    #[must_use]
    pub fn new(start: Node, goal: Node, min_state: u8) -> Self {
        Self {
            start,
            goal,
            min_state,
            open: BinaryHeap::new(),
            seen: BTreeMap::new(),
            started: false,
            expanded: 0,
        }
    }

    /// Nodes expanded so far.
    #[must_use]
    pub fn expanded(&self) -> u64 {
        self.expanded
    }

    fn heuristic(from: Node, to: Node) -> u32 {
        let dx = from.0.abs_diff(to.0);
        let dy = from.1.abs_diff(to.1);
        let (small, large) = if dx < dy { (dx, dy) } else { (dy, dx) };
        small
            .saturating_mul(DIAGONAL)
            .saturating_add((large - small).saturating_mul(STRAIGHT))
    }

    fn node_of(grid: &NodeGrid, index: usize) -> Node {
        let width = grid.width().max(1) as usize;
        ((index % width) as u32, (index / width) as u32)
    }

    /// Expand at most `budget` nodes. Returns the nodes used and, when the search ended, its
    /// outcome.
    pub fn step(&mut self, grid: &NodeGrid, budget: u32) -> (u32, Option<PathOutcome>) {
        let width = grid.width() as usize;
        let index_of = |node: Node| (node.1 as usize) * width + node.0 as usize;
        if !self.started {
            self.started = true;
            let usable = grid.walkable(self.start.0, self.start.1, self.min_state)
                && grid.walkable(self.goal.0, self.goal.1, self.min_state);
            if !usable {
                return (0, Some(PathOutcome::NoPath));
            }
            let first = index_of(self.start);
            self.seen.insert(
                first,
                Record {
                    cost: 0,
                    parent: None,
                    closed: false,
                },
            );
            let h = Self::heuristic(self.start, self.goal);
            self.open.push(Reverse((h, h, first)));
        }
        let goal_index = index_of(self.goal);
        let mut used = 0u32;
        while used < budget {
            let Some(Reverse((_, _, current))) = self.open.pop() else {
                return (used, Some(PathOutcome::NoPath));
            };
            let Some(record) = self.seen.get(&current).copied() else {
                continue;
            };
            if record.closed {
                continue;
            }
            if let Some(entry) = self.seen.get_mut(&current) {
                entry.closed = true;
            }
            used += 1;
            self.expanded += 1;
            if current == goal_index {
                let mut nodes = Vec::new();
                let mut at = Some(current);
                while let Some(index) = at {
                    nodes.push(Self::node_of(grid, index));
                    at = self.seen.get(&index).and_then(|entry| entry.parent);
                }
                nodes.reverse();
                return (used, Some(PathOutcome::Found(nodes)));
            }
            let (cx, cy) = Self::node_of(grid, current);
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let (Ok(nx), Ok(ny)) = (
                        u32::try_from(i64::from(cx) + dx),
                        u32::try_from(i64::from(cy) + dy),
                    ) else {
                        continue;
                    };
                    if !grid.walkable(nx, ny, self.min_state) {
                        continue;
                    }
                    let diagonal = dx != 0 && dy != 0;
                    // A diagonal step may not cut the corner of a blocked node.
                    if diagonal
                        && (!grid.walkable(nx, cy, self.min_state)
                            || !grid.walkable(cx, ny, self.min_state))
                    {
                        continue;
                    }
                    let step = if diagonal { DIAGONAL } else { STRAIGHT };
                    let cost = record.cost.saturating_add(step);
                    let next = index_of((nx, ny));
                    let better = match self.seen.get(&next) {
                        Some(old) => !old.closed && cost < old.cost,
                        None => true,
                    };
                    if better {
                        self.seen.insert(
                            next,
                            Record {
                                cost,
                                parent: Some(current),
                                closed: false,
                            },
                        );
                        let h = Self::heuristic((nx, ny), self.goal);
                        self.open.push(Reverse((cost.saturating_add(h), h, next)));
                    }
                }
            }
        }
        (used, None)
    }
}

#[derive(Debug, Clone)]
struct Pending {
    id: RequestId,
    search: Search,
}

/// The FIFO of path requests and the per-tick budget.
#[derive(Debug, Clone)]
pub struct PathScheduler {
    budget: u32,
    batch: usize,
    next_id: RequestId,
    queue: VecDeque<Pending>,
}

impl Default for PathScheduler {
    fn default() -> Self {
        Self::new(DEFAULT_BUDGET, DEFAULT_BATCH)
    }
}

impl PathScheduler {
    /// A scheduler with this per-tick budget and batch size.
    #[must_use]
    pub fn new(budget: u32, batch: usize) -> Self {
        Self {
            budget,
            batch: batch.max(1),
            next_id: 0,
            queue: VecDeque::new(),
        }
    }

    /// Queue a search; the id comes back with its outcome.
    pub fn request(&mut self, start: Node, goal: Node, min_state: u8) -> RequestId {
        let id = self.next_id;
        self.next_id += 1;
        self.queue.push_back(Pending {
            id,
            search: Search::new(start, goal, min_state),
        });
        id
    }

    /// Requests still waiting.
    #[must_use]
    pub fn pending(&self) -> usize {
        self.queue.len()
    }

    /// The per-tick budget.
    #[must_use]
    pub fn budget(&self) -> u32 {
        self.budget
    }

    /// One tick: the budget is divided evenly among the first `batch` queued requests, each is
    /// stepped with its share, finished ones leave the queue and are returned in queue order.
    /// Unfinished requests keep their place (what the engine does with them is open).
    pub fn tick(&mut self, grid: &NodeGrid) -> Vec<(RequestId, PathOutcome)> {
        let take = self.queue.len().min(self.batch);
        if take == 0 {
            return Vec::new();
        }
        let share = self.budget / u32::try_from(take).unwrap_or(1);
        let mut done = Vec::new();
        let mut kept = VecDeque::new();
        for _ in 0..take {
            let Some(mut pending) = self.queue.pop_front() else {
                break;
            };
            let (_, outcome) = pending.search.step(grid, share);
            match outcome {
                Some(outcome) => done.push((pending.id, outcome)),
                None => kept.push_back(pending),
            }
        }
        while let Some(pending) = kept.pop_back() {
            self.queue.push_front(pending);
        }
        done
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_enum!(PathOutcome { 0 => Found { 0: nodes }, 1 => NoPath {} });
crate::codec::codec_struct!(Record {
    cost,
    parent,
    closed
});
crate::codec::codec_struct!(Search {
    start,
    goal,
    min_state,
    open,
    seen,
    started,
    expanded
});
crate::codec::codec_struct!(Pending { id, search });
crate::codec::codec_struct!(PathScheduler {
    budget,
    batch,
    next_id,
    queue
});

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::grid::{BlockGrid, NODE_FREE, NODE_NEAR_BLOCKED};

    fn open_grid(cells: u32) -> NodeGrid {
        NodeGrid::build(
            &BlockGrid::from_bits(cells, cells, vec![false; (cells * cells) as usize]).unwrap(),
        )
    }

    #[test]
    fn a_straight_run_costs_one_node_per_step() {
        let grid = open_grid(8);
        let mut search = Search::new((0, 0), (9, 0), NODE_FREE);
        let (_, outcome) = search.step(&grid, 1000);
        let Some(PathOutcome::Found(nodes)) = outcome else {
            panic!("a path");
        };
        assert_eq!(nodes.len(), 10);
        assert_eq!(nodes.first(), Some(&(0, 0)));
        assert_eq!(nodes.last(), Some(&(9, 0)));
    }

    #[test]
    fn a_wall_with_a_gap_is_walked_around() {
        // 6x6 cells, a vertical wall at cell column 3 with a gap in cell row 5.
        let mut bits = vec![false; 36];
        for y in 0..5usize {
            if let Some(bit) = bits.get_mut(y * 6 + 3) {
                *bit = true;
            }
        }
        let grid = NodeGrid::build(&BlockGrid::from_bits(6, 6, bits).unwrap());
        let mut search = Search::new((0, 0), (11, 0), NODE_NEAR_BLOCKED);
        let (_, outcome) = search.step(&grid, 100_000);
        let Some(PathOutcome::Found(nodes)) = outcome else {
            panic!("a path through the gap");
        };
        assert!(nodes.iter().any(|node| node.1 >= 10), "{nodes:?}");
        assert!(nodes
            .iter()
            .all(|node| grid.walkable(node.0, node.1, NODE_NEAR_BLOCKED)));
    }

    #[test]
    fn a_closed_wall_has_no_path_and_a_blocked_goal_fails_at_once() {
        let mut bits = vec![false; 25];
        for y in 0..5usize {
            if let Some(bit) = bits.get_mut(y * 5 + 2) {
                *bit = true;
            }
        }
        let grid = NodeGrid::build(&BlockGrid::from_bits(5, 5, bits).unwrap());
        let mut search = Search::new((0, 0), (9, 0), 0);
        assert_eq!(search.step(&grid, 100_000).1, Some(PathOutcome::NoPath));
        let mut blocked_goal = Search::new((0, 0), (4, 4), 0);
        assert_eq!(blocked_goal.step(&grid, 10), (0, Some(PathOutcome::NoPath)));
    }

    #[test]
    fn a_search_resumes_across_budgets_and_ends_where_a_single_run_does() {
        let grid = open_grid(20);
        let mut whole = Search::new((0, 0), (39, 39), NODE_FREE);
        let whole_outcome = whole.step(&grid, 1_000_000).1;
        let mut piecewise = Search::new((0, 0), (39, 39), NODE_FREE);
        let mut outcome = None;
        let mut rounds = 0;
        while outcome.is_none() {
            outcome = piecewise.step(&grid, 7).1;
            rounds += 1;
            assert!(rounds < 10_000);
        }
        assert!(rounds > 1);
        assert_eq!(outcome, whole_outcome);
    }

    #[test]
    fn the_scheduler_divides_its_budget_over_one_batch_in_fifo_order() {
        let grid = open_grid(60);
        let mut scheduler = PathScheduler::new(1000, 4);
        let ids: Vec<RequestId> = (0..6)
            .map(|k| scheduler.request((0, 0), (110 + k, 110), NODE_FREE))
            .collect();
        assert_eq!(ids, vec![0, 1, 2, 3, 4, 5]);
        // Each of the first four gets 250 nodes, too few for a 110-node-diagonal search to finish on
        // a wide-open grid? It finishes only when the goal is popped; either way at most 4 are
        // stepped and the queue never loses a request.
        let done = scheduler.tick(&grid);
        assert!(done.len() <= 4);
        assert_eq!(done.len() + scheduler.pending(), 6);
        let mut finished: Vec<RequestId> = done.iter().map(|(id, _)| *id).collect();
        for _ in 0..50 {
            for (id, _) in scheduler.tick(&grid) {
                finished.push(id);
            }
        }
        finished.sort_unstable();
        assert_eq!(finished, ids);
        assert_eq!(scheduler.pending(), 0);
        assert_eq!(PathScheduler::default().budget(), DEFAULT_BUDGET);
    }
}

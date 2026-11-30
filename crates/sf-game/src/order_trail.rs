// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a selected figure's queued orders lead (ours, RTS-01-38): the points and actions the UI
//! draws as flags, and the cells of the pathfinder's walk between them. Read-only; the sim never
//! uses it.

use crate::figure::Cell;
use crate::job::{JobId, JobRecord};
use crate::path::{Search, SearchResult};
use crate::rts::workers::jobs;
use crate::world::World;

/// What a queued order does at its point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrailAction {
    Walk,
    Attack,
    Cast,
    Talk,
    Build,
}

/// One point of a figure's queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrailStop {
    pub cell: Cell,
    pub action: TrailAction,
}

/// The longest walk drawn, cells (a runaway search is cut here).
const MAX_CELLS: usize = 400;

impl World {
    /// The point a job record leads to and what it does there; `None` for a job without one.
    fn stop_of(&self, record: &JobRecord) -> Option<TrailStop> {
        let t = record.target;
        let at_target =
            |cell: Option<Cell>| cell.unwrap_or(Cell::new(record.walk_to.0, record.walk_to.1));
        let cell_of = |t: crate::job::JobTarget| match t.kind {
            1 => self.figure(t.index).map(|f| f.cell),
            2 => self.buildings.get(t.index).map(|b| b.cell),
            3 | 4 => Some(Cell::new(t.x, t.y)),
            _ => None,
        };
        if record.id == JobId::GOTO {
            return Some(TrailStop {
                cell: Cell::new(record.walk_to.0, record.walk_to.1),
                action: TrailAction::Walk,
            });
        }
        if record.id == JobId::WALK_TO_ATTACK_BUILDING {
            return Some(TrailStop {
                cell: at_target(cell_of(t)),
                action: TrailAction::Attack,
            });
        }
        if record.id == JobId::WALK_TO_NPC {
            return Some(TrailStop {
                cell: at_target(cell_of(t)),
                action: TrailAction::Talk,
            });
        }
        if record.id == JobId::MANUAL_WALK_TO_TARGET {
            let melee = record.action_type == crate::handlers::MELEE_ACTION;
            return Some(TrailStop {
                cell: at_target(cell_of(t)),
                action: if melee {
                    TrailAction::Attack
                } else {
                    TrailAction::Cast
                },
            });
        }
        if record.id == jobs::BUILDER_WALK {
            return Some(TrailStop {
                cell: at_target(cell_of(t)),
                action: TrailAction::Build,
            });
        }
        None
    }

    /// The figure's queue as points: the order in force when it walks somewhere (it starts the
    /// trail), then each waiting order, then the sites a builder has queued.
    /// The first element is the order in force, if it has a point.
    pub fn trail_stops(&self, index: u16) -> (Option<TrailStop>, Vec<TrailStop>) {
        let Some(f) = self.figure(index) else {
            return (None, Vec::new());
        };
        let current = {
            let as_record = JobRecord {
                id: f.job.id,
                walk_to: f.job.walk_to,
                target: f.job.target,
                action_type: f.next_job.action_type,
                action_sub: f.next_job.action_sub,
                ..JobRecord::default()
            };
            self.stop_of(&as_record)
        };
        let mut queued: Vec<TrailStop> = f
            .order_queue
            .iter()
            .filter_map(|r| self.stop_of(r))
            .collect();
        for site in self.backlog_of(index) {
            if let Some(b) = self.buildings.get(site) {
                queued.push(TrailStop {
                    cell: b.cell,
                    action: TrailAction::Build,
                });
            }
        }
        (current, queued)
    }

    /// The cells the pathfinder walks from `from` to `to` (both included): the search's plan
    /// followed segment by segment, as a walker re-plans when its step code runs out. Terrain
    /// only (no figures). A route the search does not find ends at the last cell reached.
    pub fn walk_cells(&self, from: Cell, to: Cell) -> Vec<Cell> {
        let mut out = vec![from];
        let mut at = from;
        let mut search = Search::new(&self.grid, |_| None);
        for _ in 0..64 {
            if at == to || out.len() >= MAX_CELLS {
                break;
            }
            let SearchResult::Plan(plan) = search.run(at, to) else {
                break;
            };
            let (mut dir, mut code) = (plan.first, plan.code);
            loop {
                let (dx, dy) = dir.delta();
                let x = (i32::from(at.x) + dx).max(0) as u16;
                let y = (i32::from(at.y) + dy).max(0) as u16;
                at = Cell::new(x, y);
                out.push(at);
                if code.is_empty() || out.len() >= MAX_CELLS {
                    break;
                }
                let (d, c) = code.next(dir);
                dir = d;
                code = c;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::JobTable;
    use crate::map::MapGrid;

    #[test]
    fn a_walk_on_open_ground_is_a_connected_run_of_cells() {
        let w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        let cells = w.walk_cells(Cell::new(5, 5), Cell::new(15, 9));
        assert_eq!(cells.first(), Some(&Cell::new(5, 5)));
        assert_eq!(cells.last(), Some(&Cell::new(15, 9)));
        for (a, b) in cells.iter().zip(cells.iter().skip(1)) {
            let dx = i32::from(a.x) - i32::from(b.x);
            let dy = i32::from(a.y) - i32::from(b.y);
            assert!(dx.abs() <= 1 && dy.abs() <= 1, "steps are single cells");
        }
    }
}

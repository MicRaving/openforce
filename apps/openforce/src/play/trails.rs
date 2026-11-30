// SPDX-License-Identifier: GPL-3.0-or-later
//! The queued-order trails of the selected figures (ours, RTS-01-38): a flag with the action's
//! glyph and its number at each point of the queue, joined by a dotted line along the walk the
//! pathfinder finds. Shown while the figure is selected, and only when it has orders waiting.

use super::*;

use sf_game::order_trail::{TrailAction, TrailStop};
use sf_render::marks::Marks;
use sf_render::std_camera::CELL_SIZE;
use sf_render::trails::{Trail, TrailFlag, TrailIcon};

/// The most figures drawn at once (a big selection would bury the map in flags).
const MAX_TRAILS: usize = 12;
/// The path cache is cleared past this many legs.
const CACHE_LIMIT: usize = 1024;

fn icon_of(action: TrailAction) -> TrailIcon {
    match action {
        TrailAction::Walk => TrailIcon::Walk,
        TrailAction::Attack => TrailIcon::Attack,
        TrailAction::Cast => TrailIcon::Cast,
        TrailAction::Talk => TrailIcon::Talk,
        TrailAction::Build => TrailIcon::Build,
    }
}

fn world_xy(cell: Cell) -> [f32; 2] {
    [f32::from(cell.x) * CELL_SIZE, f32::from(cell.y) * CELL_SIZE]
}

impl Game {
    /// The cells of the walk from `from` to `to`, kept between frames.
    fn leg(&self, from: Cell, to: Cell) -> Vec<Cell> {
        // A new building changes the walks, so the building count is part of the key.
        let key = [
            from.x,
            from.y,
            to.x,
            to.y,
            self.world.rts.records.len() as u16,
        ];
        let mut cache = self.rts.trail_paths.borrow_mut();
        if cache.len() > CACHE_LIMIT {
            cache.clear();
        }
        cache
            .entry(key)
            .or_insert_with(|| self.world.walk_cells(from, to))
            .clone()
    }

    /// The trails now drawn, as `(flags, path cells)` each (the scenario probes read it).
    pub fn trail_summary(&self) -> Vec<(usize, usize)> {
        let mut marks = Marks::default();
        self.order_trails(&mut marks);
        marks
            .trails
            .iter()
            .map(|t| (t.flags.len(), t.path.len()))
            .collect()
    }

    /// The shift-queued building plans of the global build menu (O5-20; ours - the original has
    /// no plan queue): a hammer flag numbered in queue order at each plan's cell, joined from the
    /// hero by the walk the pathfinder finds, like the queued walk points of a figure. Drawn
    /// whether or not anything is selected, while plans wait.
    fn queued_plan_trail(&self, marks: &mut Marks) {
        if self.rts.build_queue.is_empty() {
            return;
        }
        let Some(hero) = self.figure(self.hero) else {
            return;
        };
        let (x, y, _) = self.drawn_at(self.hero, hero);
        let mut path = vec![[x, y]];
        let mut flags = Vec::new();
        let mut at = hero.cell;
        for (n, plan) in self.rts.build_queue.iter().enumerate() {
            for cell in self.leg(at, plan.cell).into_iter().skip(1) {
                path.push(world_xy(cell));
            }
            at = plan.cell;
            flags.push(TrailFlag {
                at: world_xy(plan.cell),
                icon: TrailIcon::Build,
                number: n as u32 + 1,
            });
        }
        marks.trails.push(Trail { path, flags });
    }

    /// Add the trails of the selected figures to `marks`.
    pub(super) fn order_trails(&self, marks: &mut Marks) {
        self.queued_plan_trail(marks);
        for &slot in self.selection.iter().take(MAX_TRAILS) {
            let Some(f) = self.figure(slot) else {
                continue;
            };
            let (current, queued) = self.world.trail_stops(slot);
            if queued.is_empty() {
                continue;
            }
            let (x, y, _) = self.drawn_at(slot, f);
            let mut path = vec![[x, y]];
            let mut flags = Vec::new();
            let mut at = f.cell;
            let stops: Vec<TrailStop> = current.into_iter().chain(queued).collect();
            for (n, stop) in stops.iter().enumerate() {
                for cell in self.leg(at, stop.cell).into_iter().skip(1) {
                    path.push(world_xy(cell));
                }
                at = stop.cell;
                flags.push(TrailFlag {
                    at: world_xy(stop.cell),
                    icon: icon_of(stop.action),
                    number: n as u32 + 1,
                });
            }
            marks.trails.push(Trail { path, flags });
        }
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Group walk orders: where each figure of a selection stands when the group is sent to a cell
//! (FORMATION-01, INPUT-01-03).
//!
//! The command that carries a right click on the ground for a selection (0xFAC, handler
//! 0x006FBFF5) gives each figure of the group, in the order of the selection list, the next free
//! cell of the engine's offset spiral around the click:
//!
//! - the spiral is the table built at 0x006C1BA0 (index 0 is the click cell itself, then the
//!   cells by growing squared distance, each turn of four in the order `(a, b)`, `(-b, a)`,
//!   `(-a, -b)`, `(b, -a)`; [`crate::spells::spiral`]);
//! - an offset is taken when the cell lies on the map (0x006D2FA0, a bounds test), nobody was
//!   given it earlier in this command (the reservation map slot 0x006F42D9), and its path bits
//!   byte is not zero (0x006FED80, the byte at +0x1118E that the path-bits getter 0x006D2360
//!   reads); every offset tried moves the index on, taken or not;
//! - the search stops at index 500: a figure that finds nothing (or whose cell was the 500th
//!   offset) walks to the click cell itself;
//! - the reservation lives for this command only; each figure then gets an ordinary walk order to
//!   its cell (0x006FBBFB).
//!
//! The figure-to-cell order is the selection's, so the group fills the spiral in the order the
//! player picked it. [trace T-001: the group walks at ticks 7279, 7796, 8443, 8455 and 8637 take
//! exactly the cells of the first spiral entries around one click, `tests/formation_t001.rs`.]
//!
//! A group that is a formation walks as one (FORMATION-01-06): see [`Formation`], the trigger in
//! [`trigger`] and the slot rings in [`shapes`]. Not modelled: the per-figure validator of
//! 0x006F9346 beyond "alive and in the click cell's sector".
//!
//! A formation is saved in the engine's own chunk `0x0E` (version 4; the writer 0x007106CD, the
//! loader 0x0070FB25; [`crate::savegame::FormationTable`]) with its members, its ten-step history
//! and the leader's quad route under [`flag::ROUTE`]. The trigger follows that route: the grid
//! plan is a leg toward the centre of the route's third node, and the route is consumed as the
//! leader's leaf passes its nodes (0x00721B30 / 0x007218E0, FORMATION-01-06).

pub mod shapes;
mod trigger;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::direction::PathCode;
use crate::figure::{figure_flags, Cell};
use crate::map::MapGrid;
use crate::spells::spiral;
use crate::world::World;

/// The kinds of formation, the byte `+0x23` of the record and the second field of command 0xFC8
/// (FORMATION-01-03).
pub mod kind {
    /// Keep the shape the members have now (the small formation button, the AI's formations).
    pub const LOOSE: u8 = 1;
    pub const CIRCLE: u8 = 2;
    pub const TWO_ROWS: u8 = 3;
    pub const SEMICIRCLE: u8 = 4;
    pub const BLOCK: u8 = 5;
}

/// The flag byte `+0x22` of a formation record (0x0070F991 tests, 0x0070C8A4 clears, 0x007114C6
/// sets).
pub mod flag {
    /// The slots are laid out and the formation walks.
    pub const ACTIVE: u8 = 1;
    /// The shape was changed: lay the slots out again around the leader that exists.
    pub const RESHAPE: u8 = 2;
    /// Walked member by member, as without a formation, and dissolved on arrival. Nothing in the
    /// engine sets it that was found.
    pub const TEMPORARY: u8 = 4;
    /// The route is kept as quad nodes (0x007212C0).
    pub const ROUTE: u8 = 8;
}

/// The directions the walk history starts with and a fresh formation heads in: 6, toward +y.
pub const INITIAL_HEADING: u8 = 6;
/// How many steps the walk history keeps (CreateFormation pushes ten).
pub const HISTORY: usize = 10;

/// One member's place: the slot (fixed point, 16.16 cells, in the frame of the heading the shape
/// was built for) and the slot turned by the walk's smoothed direction (0x0070A5E5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Member {
    /// The turned offset from the leader's cell (member node `+0x10`, `+0x14`).
    pub offset: (i32, i32),
    /// The slot as built (member node `+0x18`, `+0x1C`).
    pub slot: (i32, i32),
    /// Take the offset from where the member stands (member node `+0x20` = 1).
    pub refresh: bool,
}

/// A formation record (CGdFormation, FORMATION-01-02).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Formation {
    pub id: u16,
    /// The leader's cell, the point the slots hang from; (0, 0) until the shape is first laid out.
    pub leader: (u16, u16),
    /// Where the formation walks; (0, 0) for nowhere.
    pub target: (u16, u16),
    /// Ticks until the leader may step again.
    pub countdown: u16,
    /// The fraction of a tick the pace carries (`1/65536`).
    pub fraction: u16,
    /// The route the leader follows: the stored plan after the last step.
    pub path: PathCode,
    /// The direction of the last step (`+0x20`).
    pub last_step: u8,
    /// The direction the members face (`+0x21`).
    pub heading: u8,
    pub flags: u8,
    pub kind: u8,
    /// The walking mode the members' orders carry (`+0x3A`).
    pub mode: u8,
    /// The word at save-layout `+0x2A` (`u16`): the engine's writer writes it, nothing read so
    /// far touches it. Kept so a retail chunk `0x0E` round-trips byte for byte.
    pub field_2a: u16,
    pub members: BTreeMap<u16, Member>,
    /// The last [`HISTORY`] step directions, oldest first.
    pub history: VecDeque<u8>,
    /// The leader's route as quad nodes (save-layout `+0x2D`, the vector 0x007212C0 fills and
    /// flag [`flag::ROUTE`] marks). The words are the engine's node ids, in order from the leaf
    /// the leader stood in to the target's leaf. The trigger aims at the centre of the node two
    /// ahead and drops the nodes the leader's leaf passes (0x00721B30, 0x007218E0).
    pub route: Vec<u32>,
}

impl Formation {
    fn new(id: u16, kind: u8) -> Self {
        Formation {
            id,
            leader: (0, 0),
            target: (0, 0),
            countdown: 0,
            fraction: 0,
            path: PathCode::default(),
            last_step: INITIAL_HEADING,
            heading: INITIAL_HEADING,
            flags: 0,
            kind,
            mode: 0,
            field_2a: 0,
            members: BTreeMap::new(),
            history: std::iter::repeat_n(INITIAL_HEADING, HISTORY).collect(),
            route: Vec::new(),
        }
    }

    pub fn has_flag(&self, bits: u8) -> bool {
        self.flags & bits == bits
    }

    /// Whether the leader stands on the cell it walks to (0x0070FA4C).
    pub fn arrived(&self) -> bool {
        self.leader == self.target
    }
}

/// The formation container (`CGdMain+0x3C`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Formations {
    map: BTreeMap<u16, Formation>,
    last_id: u16,
    /// The pace of the formation processed last, in ticks per step (container byte `+0x31`): the
    /// members run while it is under 8.
    pace: u8,
    /// The direction the compass table is set for (0x00710F76), shared by all formations.
    table: u8,
}

impl Formations {
    /// The container's own counters, for a save: the id made last, the pace of the formation
    /// processed last and the direction the compass table is set for.
    pub fn counters(&self) -> (u16, u8, u8) {
        (self.last_id, self.pace, self.table)
    }

    /// Rebuild the container from saved formations and counters ([`Formations::counters`]). The
    /// engine's save carries only the last id and the pace; its load sets the compass table to 6
    /// (0x00710F76 with heading 6, at the end of 0x0070FB25), so a reader passes
    /// [`INITIAL_HEADING`].
    pub fn restore(list: Vec<Formation>, counters: (u16, u8, u8)) -> Self {
        Formations {
            map: list.into_iter().map(|f| (f.id, f)).collect(),
            last_id: counters.0,
            pace: counters.1,
            table: counters.2,
        }
    }

    pub fn get(&self, id: u16) -> Option<&Formation> {
        self.map.get(&id)
    }

    pub fn get_mut(&mut self, id: u16) -> Option<&mut Formation> {
        self.map.get_mut(&id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Formation> {
        self.map.values()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// The pace of the formation processed last (ticks per leader step).
    pub fn pace(&self) -> u8 {
        self.pace
    }

    /// A new, empty formation of `kind`: its id is the next after the last made, wrapping past
    /// 0xFFFF to 1, and the first free one (0x0070CC2D; the engine asserts when all are taken).
    pub fn create(&mut self, kind: u8) -> Option<u16> {
        let next = |id: u16| if id == 0xFFFF { 1 } else { id + 1 };
        let mut id = next(self.last_id);
        while self.map.contains_key(&id) {
            id = next(id);
            if id == self.last_id {
                return None;
            }
        }
        self.last_id = id;
        self.table = INITIAL_HEADING;
        self.map.insert(id, Formation::new(id, kind));
        Some(id)
    }
}

/// The spiral index at which the search gives up (0x1F5 = 501 offsets are tried).
pub const SPREAD_LIMIT: usize = 500;

/// The cells a group of `count` figures is sent to for a click at `click`, in the order of the
/// figures (0x006FBFF5, the loop over the selection list).
pub fn spread_cells(grid: &MapGrid, click: Cell, count: usize) -> Vec<Cell> {
    let table = spiral();
    let size = grid.size();
    let mut reserved: BTreeSet<Cell> = BTreeSet::new();
    let mut index = 0usize;
    let mut cells = Vec::with_capacity(count);
    for _ in 0..count {
        let mut chosen = click;
        while index <= SPREAD_LIMIT {
            let Some(&(dx, dy)) = table.get(index) else {
                break;
            };
            index += 1;
            // The engine adds in 16 bits: a negative offset past the edge wraps and fails the
            // bounds test.
            let x = click.x.wrapping_add(dx as u16);
            let y = click.y.wrapping_add(dy as u16);
            if x >= size || y >= size {
                continue;
            }
            let cell = Cell::new(x, y);
            // A blocked cell (a building, water, a cliff keeps its path bits) is no place to
            // stand: the spiral goes on to the nearest cell that is (O5-26).
            if reserved.contains(&cell)
                || grid.cell(cell).is_none_or(|c| {
                    c.path_bits == 0 || c.flags & crate::map::cell_flags::BLOCKED != 0
                })
            {
                continue;
            }
            chosen = cell;
            break;
        }
        if index > SPREAD_LIMIT - 1 {
            chosen = click;
        }
        reserved.insert(chosen);
        cells.push(chosen);
    }
    cells
}

impl World {
    /// Send a selection to `click`: every live figure of the list gets its own cell of the
    /// spread and an ordinary walk order to it. Returns the figure and cell of each order
    /// given, in list order.
    pub fn order_group_walk(
        &mut self,
        figures: &[u16],
        click: Cell,
        run: bool,
    ) -> Vec<(u16, Cell)> {
        // A group that is a formation walks as one, or not at all when the click lies in another
        // region (0x006FBFF5, FORMATION-01-06); the members get no orders of their own.
        if let Some(id) = self.group_formation(figures) {
            if self
                .formation(id)
                .is_some_and(|f| !f.has_flag(flag::TEMPORARY))
            {
                if let Some(leader) = self.formation_leader(id) {
                    if self.grid.sector(leader) == self.grid.sector(click) {
                        self.formation_walk(id, click, 1);
                    }
                }
                return Vec::new();
            }
        }
        let live: Vec<u16> = figures
            .iter()
            .copied()
            .filter(|&i| {
                self.figure(i).is_some_and(|f| {
                    !f.is_free() && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                })
            })
            .collect();
        let cells = spread_cells(&self.grid, click, live.len());
        let mut given = Vec::new();
        for (index, cell) in live.into_iter().zip(cells) {
            let there = self.figure(index).map(|f| f.cell);
            let same_region =
                there.is_some_and(|from| self.grid.sector(from) == self.grid.sector(cell));
            // A spread cell in another walk region would stop the member: take the nearest
            // standing cell in its own sector instead (INPUT-01-03, owner finding 11-06).
            let cell = if same_region {
                cell
            } else if let Some(at) = self.standing_place_in_spiral(index, cell) {
                at
            } else {
                continue;
            };
            self.order_walk(index, cell, run);
            given.push((index, cell));
        }
        given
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

    #[test]
    fn the_first_figures_take_the_centre_then_the_four_neighbours_in_the_spiral_order() {
        let grid = MapGrid::flat(64);
        let cells = spread_cells(&grid, Cell::new(30, 30), 6);
        assert_eq!(
            cells,
            vec![
                Cell::new(30, 30),
                Cell::new(31, 30),
                Cell::new(30, 31),
                Cell::new(29, 30),
                Cell::new(30, 29),
                // The next turn of four: (1, 1), (-1, 1), (-1, -1), (1, -1).
                Cell::new(31, 31),
            ]
        );
    }

    #[test]
    fn a_blocked_cell_is_skipped_and_the_index_moves_on() {
        let mut grid = MapGrid::flat(64);
        let sector = grid.sector(Cell::new(31, 30));
        grid.set_dynamic(Cell::new(31, 30), 0, sector, 0);
        let cells = spread_cells(&grid, Cell::new(30, 30), 3);
        assert_eq!(
            cells,
            vec![Cell::new(30, 30), Cell::new(30, 31), Cell::new(29, 30)]
        );
    }

    #[test]
    fn cells_past_the_edge_of_the_map_fail_the_bounds_test() {
        let grid = MapGrid::flat(64);
        let cells = spread_cells(&grid, Cell::new(0, 0), 3);
        // (1, 0) and (0, 1) are on the map; (-1, 0) wraps and is refused, as is (0, -1).
        assert_eq!(
            cells,
            vec![Cell::new(0, 0), Cell::new(1, 0), Cell::new(0, 1)]
        );
    }

    #[test]
    fn a_group_with_nowhere_to_stand_walks_to_the_click_itself() {
        let mut grid = MapGrid::flat(64);
        // Every cell but the click is closed: the 500 offsets are tried in vain, the figures
        // keep the click cell.
        let sector = grid.sector(Cell::new(30, 30));
        for y in 0..64u16 {
            for x in 0..64u16 {
                if (x, y) != (30, 30) {
                    grid.set_dynamic(Cell::new(x, y), 0, sector, 0);
                }
            }
        }
        let cells = spread_cells(&grid, Cell::new(30, 30), 3);
        assert_eq!(cells, vec![Cell::new(30, 30); 3]);
    }

    #[test]
    fn a_group_order_gives_each_live_figure_its_cell_in_list_order() {
        use crate::figure::Figure;
        use crate::job::{JobId, JobTable};
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        for (slot, x) in [(3u16, 10u16), (5, 11), (6, 12)] {
            w.insert(
                slot,
                Figure {
                    owner: 1,
                    cell: Cell::new(x, 10),
                    ..Figure::default()
                },
            );
        }
        // The dead and the unknown take no cell.
        let mut dead = Figure {
            owner: 1,
            cell: Cell::new(13, 10),
            ..Figure::default()
        };
        dead.flags |= figure_flags::DEAD;
        w.insert(7, dead);
        let given = w.order_group_walk(&[6, 7, 99, 3, 5], Cell::new(30, 30), true);
        assert_eq!(
            given,
            vec![
                (6, Cell::new(30, 30)),
                (3, Cell::new(31, 30)),
                (5, Cell::new(30, 31)),
            ]
        );
        for (slot, cell) in given {
            let next = w.figure(slot).unwrap().next_job;
            assert_eq!(next.id, JobId::GOTO);
            assert_eq!(next.walk_to, (cell.x, cell.y));
        }
    }

    /// O5-26: a click on a blocked block (a building, water, a cliff keeps its path bits but is
    /// BLOCKED) sends every figure to a cell it can stand on near the click, never onto the block.
    #[test]
    fn a_blocked_click_sends_every_figure_to_a_standable_cell_near_it() {
        use crate::figure::Figure;
        use crate::job::{JobId, JobTable};
        use crate::map::cell_flags;
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        for (slot, x) in [(3u16, 10u16), (5, 11), (6, 12), (8, 13)] {
            w.insert(
                slot,
                Figure {
                    owner: 1,
                    cell: Cell::new(x, 10),
                    ..Figure::default()
                },
            );
        }
        for y in 28..=32 {
            for x in 28..=32 {
                w.grid.or_flags(Cell::new(x, y), cell_flags::BLOCKED);
            }
        }
        let given = w.order_group_walk(&[6, 3, 5, 8], Cell::new(30, 30), true);
        assert_eq!(given.len(), 4, "every figure gets an order");
        let mut seen = std::collections::BTreeSet::new();
        for (slot, cell) in given {
            let c = w.grid.cell(cell).unwrap();
            assert_eq!(
                c.flags & cell_flags::BLOCKED,
                0,
                "{slot} sent into the block"
            );
            assert!(c.path_bits != 0);
            assert!(octile_steps(cell, Cell::new(30, 30)) <= 6, "near the click");
            assert!(seen.insert(cell), "one cell each");
            assert_eq!(w.figure(slot).unwrap().next_job.id, JobId::GOTO);
        }
    }

    fn octile_steps(a: Cell, b: Cell) -> u16 {
        a.x.abs_diff(b.x).max(a.y.abs_diff(b.y))
    }

    // ----- the formation object ------------------------------------------------------------

    use crate::direction::Direction;
    use crate::job::{JobId, JobTable};
    use crate::stats::AttributeId;
    use crate::world::GridPlanner;

    fn world() -> World {
        let jobs = JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::GOTO, 790)]);
        World::new(MapGrid::flat(96), jobs)
    }

    fn soldier(x: u16, y: u16) -> crate::figure::Figure {
        let mut f = crate::figure::Figure {
            owner: 1,
            unit_id: 1,
            cell: Cell::new(x, y),
            ..crate::figure::Figure::default()
        };
        f.stats.get_mut(AttributeId::WalkSpeed).base = 100;
        f.stats.get_mut(AttributeId::Life).base = 50;
        f.stats.get_mut(AttributeId::Stamina).base = 50;
        f.job.id = JobId::WARRIOR_NOTHING;
        f.job.task = 11;
        f.countdown = 3;
        f
    }

    /// `n` soldiers in a block around (40, 40), slots 1..=n.
    fn squad(w: &mut World, n: u16) -> Vec<u16> {
        for i in 1..=n {
            w.insert(i, soldier(36 + (i - 1) % 4, 36 + (i - 1) / 4));
        }
        (1..=n).collect()
    }

    fn run(w: &mut World, ticks: u32) {
        for _ in 0..ticks {
            w.step(&mut GridPlanner);
        }
    }

    fn slot_cell_of(leader: (u16, u16), offset: (i32, i32)) -> Cell {
        let round = |v: i32| {
            if v < 0 {
                (v - 0x8000) / 0x10000
            } else {
                (v + 0x8000) / 0x10000
            }
        };
        Cell::new(
            (i32::from(leader.0) + round(offset.0)) as u16,
            (i32::from(leader.1) + round(offset.1)) as u16,
        )
    }

    #[test]
    fn the_button_makes_a_formation_of_the_figures_that_can_join() {
        let mut w = world();
        let group = squad(&mut w, 4);
        // The avatar (task 10) stays out; a hero (task 9) joins and is not stopped.
        w.figure_mut(1).unwrap().job.task = 10;
        w.figure_mut(2).unwrap().job.task = 9;
        assert!(w.toggle_formation(&group, kind::CIRCLE));
        let f = w.formations.iter().next().unwrap();
        assert_eq!(f.kind, kind::CIRCLE);
        assert_eq!(f.members.keys().copied().collect::<Vec<_>>(), [2, 3, 4]);
        assert_eq!(w.figure(1).unwrap().formation, 0);
        assert_eq!(w.figure(3).unwrap().formation, f.id);
        // The selection with the avatar in it is not a formation: its click spreads on the spiral.
        assert_eq!(w.group_formation(&group), None);
        assert_eq!(w.group_formation(&[2, 3, 4]), Some(f.id));
        assert_eq!(w.group_formation_kind(&[2, 3, 4]), Some(kind::CIRCLE));
        // One figure is not a group.
        let mut w = world();
        let group = squad(&mut w, 2);
        w.figure_mut(1).unwrap().job.task = 10;
        assert!(!w.toggle_formation(&group, kind::CIRCLE));
        assert!(w.formations.is_empty());
    }

    #[test]
    fn pressing_a_shape_on_a_formation_changes_its_kind_and_lays_it_out_again() {
        let mut w = world();
        let group = squad(&mut w, 6);
        assert!(w.toggle_formation(&group, kind::LOOSE));
        run(&mut w, 2);
        let id = w.group_formation(&group).unwrap();
        assert!(w.formation(id).unwrap().has_flag(flag::ACTIVE));
        assert!(w.toggle_formation(&group, kind::TWO_ROWS));
        assert_eq!(
            w.formations.len(),
            1,
            "the same formation, not a second one"
        );
        assert_eq!(w.formation(id).unwrap().kind, kind::TWO_ROWS);
        assert!(!w.formation(id).unwrap().has_flag(flag::ACTIVE));
        run(&mut w, 2);
        assert!(w.formation(id).unwrap().has_flag(flag::ACTIVE));
    }

    #[test]
    fn a_circle_of_six_stands_on_its_slots() {
        let mut w = world();
        let group = squad(&mut w, 6);
        assert!(w.toggle_formation(&group, kind::CIRCLE));
        run(&mut w, 400);
        let id = w.group_formation(&group).unwrap();
        let f = w.formation(id).unwrap();
        assert!(f.arrived());
        // Every member stands on its slot, and the slots lie on the shape of the kind.
        let mut cells = Vec::new();
        for (m, member) in &f.members {
            let at = w.figure(*m).unwrap().cell;
            assert_eq!(at, slot_cell_of(f.leader, member.offset), "member {m}");
            cells.push(at);
        }
        cells.sort_unstable();
        cells.dedup();
        assert_eq!(cells.len(), 6, "six different cells");
        // Six members: one in the middle, five around it.
        let centre = Cell::new(f.leader.0, f.leader.1);
        assert_eq!(cells.iter().filter(|c| **c == centre).count(), 1);
    }

    /// Two members whose slots are each other's cells swap and both end on their slots
    /// (FORMATION-01-07 step 6, FORMATION-01-09). A member's walk is the engine's re-entry of job
    /// 38 in the figure's own record (0x006E3660), not a queued order: the step's swap test
    /// (0x006D3117) refuses only a figure that has a pending order, and with the walk written as
    /// a pending record both members waited for ever in scenario `formation_route25`.
    #[test]
    fn two_members_whose_slots_are_each_others_cells_swap_and_reach_them() {
        use crate::figure::figure_flags;
        use crate::map::cell_flags;
        let mut w = world();
        // A one-cell corridor, so neither can walk around the other; the two meet head on.
        for x in 20..=44 {
            w.grid.or_flags(Cell::new(x, 35), cell_flags::BLOCKED);
            w.grid.or_flags(Cell::new(x, 37), cell_flags::BLOCKED);
        }
        w.grid.recompute_path_bits();
        // Four cells apart, so both walk several steps before they meet.
        w.insert(1, soldier(30, 36));
        w.insert(2, soldier(34, 36));
        let group = vec![1u16, 2];
        assert!(w.toggle_formation(&group, kind::LOOSE));
        run(&mut w, 6);
        let id = w.group_formation(&group).unwrap();
        let (leader, first, second) = {
            let f = w.formation(id).unwrap();
            (
                f.leader,
                w.figure(group[0]).unwrap().cell,
                w.figure(group[1]).unwrap().cell,
            )
        };
        // Cross the slots: each member's slot becomes the cell the other one stands on.
        let offset = |cell: Cell| {
            (
                (i32::from(cell.x) - i32::from(leader.0)) << 16,
                (i32::from(cell.y) - i32::from(leader.1)) << 16,
            )
        };
        let f = w.formations.get_mut(id).unwrap();
        f.members.get_mut(&group[0]).unwrap().offset = offset(second);
        f.members.get_mut(&group[1]).unwrap().offset = offset(first);
        // Both walk into the other's cell; only a swap lets both stand on their slots.
        let mut swapped = false;
        let mut walked = false;
        for _ in 0..400 {
            w.step(&mut GridPlanner);
            for m in &group {
                let f = w.figure(*m).unwrap();
                if f.job.id == JobId::GOTO {
                    walked = true;
                    // The walk is written into the figure's own record: nothing is queued for
                    // the swap test (0x006D3117) to refuse.
                    assert_eq!(
                        f.next_job.flags & crate::job::job_flags::MANUAL_JOB_CHANGE,
                        0,
                        "member {m}'s walk is not a pending order (0x006E3660)"
                    );
                }
            }
            swapped |= w
                .figures()
                .any(|(_, f)| f.has_flag(figure_flags::IS_SWAPPING));
        }
        assert!(walked, "both members walked to their slots");
        assert!(swapped, "the two members exchanged cells");
        assert_eq!(w.figure(group[0]).unwrap().cell, second);
        assert_eq!(w.figure(group[1]).unwrap().cell, first);
    }

    #[test]
    fn a_walking_formation_keeps_its_shape_and_moves_at_the_pace_of_its_slowest_member() {
        let mut w = world();
        let group = squad(&mut w, 6);
        // The last one is slow.
        w.figure_mut(6)
            .unwrap()
            .stats
            .get_mut(AttributeId::WalkSpeed)
            .base = 60;
        assert!(w.toggle_formation(&group, kind::TWO_ROWS));
        run(&mut w, 300);
        let id = w.group_formation(&group).unwrap();
        let start = w.formation(id).unwrap().leader;
        // The click: the group is a formation, so it walks as one.
        let given = w.order_group_walk(&group, Cell::new(start.0 + 30, start.1), true);
        assert!(given.is_empty(), "no member gets an order of its own");
        assert_eq!(w.formation(id).unwrap().target, (start.0 + 30, start.1));
        let begun = w.tick;
        let mut steps = 0u32;
        let mut last = start;
        let mut worst_gap = 0u32;
        let mut step_ticks = Vec::new();
        while !w.formation(id).unwrap().arrived() && w.tick < begun + 3000 {
            run(&mut w, 1);
            let f = w.formation(id).unwrap();
            if f.leader != last {
                steps += 1;
                last = f.leader;
                step_ticks.push(w.tick);
            }
            // How far is each member from its slot?
            for (m, member) in &f.members {
                let want = slot_cell_of(f.leader, member.offset);
                let at = w.figure(*m).unwrap().cell;
                worst_gap = worst_gap.max(crate::path::heuristic(want, at));
            }
        }
        assert_eq!(steps, 30, "thirty cells, one step each");
        // The slowest member takes 7 * 1.2 * 100 / 60 = 14 ticks a step; the leader goes at
        // 110 percent of that, 15 or 16 ticks a step, once every member walks. The pace counts
        // only walking members (minimum 4), so the first few steps, while the members are still
        // taking up their walk (their idle dwell has a random extra tick), are quicker; how many
        // depends on the random stream.
        let steady: Vec<u64> = step_ticks.windows(2).skip(4).map(|p| p[1] - p[0]).collect();
        assert!(
            steady.iter().all(|t| (15..=16).contains(t)),
            "steady pace: {steady:?}"
        );
        let ticks = w.tick - begun;
        assert!(
            (13 * 30..=17 * 30).contains(&ticks),
            "{ticks} ticks for 30 steps"
        );
        assert!(worst_gap <= 6, "the members kept up: {worst_gap}");
        // Arrived: they settle on the slots.
        run(&mut w, 300);
        let f = w.formation(id).unwrap();
        for (m, member) in &f.members {
            assert_eq!(
                w.figure(*m).unwrap().cell,
                slot_cell_of(f.leader, member.offset),
                "member {m}"
            );
            // Standing on the slot a member faces the formation's heading.
            assert_eq!(w.figure(*m).unwrap().direction, Direction::new(f.heading));
        }
        assert_eq!(f.heading, 0, "the walk went east");
    }

    #[test]
    fn a_member_ordered_on_its_own_leaves_and_the_last_two_dissolve_the_formation() {
        let mut w = world();
        let group = squad(&mut w, 3);
        assert!(w.toggle_formation(&group, kind::CIRCLE));
        run(&mut w, 5);
        let id = w.group_formation(&group).unwrap();
        w.order_walk(3, Cell::new(60, 60), true);
        assert_eq!(w.figure(3).unwrap().formation, 0);
        assert_eq!(w.figure(3).unwrap().formation_walk_modifier, -10);
        assert_eq!(w.formation(id).unwrap().members.len(), 2);
        // The selection is no longer one formation: it spreads on the spiral.
        assert_eq!(w.group_formation(&group), None);
        // A second order leaves one member, and a lone figure is no formation.
        w.order_walk(2, Cell::new(60, 62), true);
        assert!(w.formations.is_empty());
        assert_eq!(w.figure(1).unwrap().formation, 0);
    }

    #[test]
    fn a_dead_member_is_dropped_by_the_trigger() {
        let mut w = world();
        let group = squad(&mut w, 4);
        assert!(w.toggle_formation(&group, kind::CIRCLE));
        run(&mut w, 5);
        w.figure_mut(4).unwrap().flags |= figure_flags::DEAD;
        run(&mut w, 1);
        let id = w.group_formation(&[1, 2, 3]).unwrap();
        assert_eq!(w.formation(id).unwrap().members.len(), 3);
        assert_eq!(w.figure(4).unwrap().formation, 0);
    }

    #[test]
    fn a_formation_on_the_move_does_not_fight_until_it_has_arrived() {
        let mut w = world();
        let group = squad(&mut w, 4);
        assert!(w.toggle_formation(&group, kind::CIRCLE));
        run(&mut w, 300);
        let id = w.group_formation(&group).unwrap();
        assert!(w.formation_arrived(id));
        w.order_group_walk(&group, Cell::new(60, 40), true);
        run(&mut w, 40);
        assert!(!w.formation_arrived(id), "on the way");
        assert!(w.formation_arrived(0), "no formation, nothing to wait for");
    }

    #[test]
    fn a_click_in_another_region_gives_a_formation_no_orders() {
        let mut w = world();
        let group = squad(&mut w, 4);
        assert!(w.toggle_formation(&group, kind::CIRCLE));
        run(&mut w, 300);
        let id = w.group_formation(&group).unwrap();
        // A wall of closed cells splits the map in two.
        for y in 0..96 {
            w.grid.set_dynamic(Cell::new(70, y), 0, 0, 0);
        }
        w.grid.label_sectors();
        let target = w.formation(id).unwrap().target;
        w.order_group_walk(&group, Cell::new(80, 40), true);
        assert_eq!(w.formation(id).unwrap().target, target);
    }
}

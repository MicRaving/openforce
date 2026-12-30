// SPDX-License-Identifier: GPL-3.0-or-later
//! The line of sight (AI-01-21): which cells a figure sees from where it stands, as the battle
//! AI's sight pass and the lookout ask it (0x00750C25, per cell 0x0075083D, test 0x00750B96).
//!
//! The field is a horizon sweep over the square of cells within the radius: the circle around
//! the looker is cut into 256 angle buckets, each holding the steepest slope met so far (height
//! above the eye over the step distance). Cells are visited in the engine's order: the looker's
//! row outwards, then for each row offset `dy = 1..=r` the row below (its middle cell, then the
//! cells left and right of it outwards) and the row above. A cell is seen when its top, raised by
//! 100, is steeper than the horizon in its middle bucket; whatever is seen raises the horizon
//! over the buckets the cell covers to the slope of its top. A blocked cell is never seen but
//! shades what lies behind it: a building or building field adds 500 to its top, an object anchor
//! its type's height (500 when the type does not block its anchor), and the object footprint bit
//! (0x0008) another 500. Only cells of the looker's sector are seen, and nothing nearer than the
//! minimum distance. A radius-1 look is special: it has no horizon test and ignores the sector
//! (the target score's "is that cell in sight" test, 0x0075C5C1); its radius floor of 2 cells
//! squared takes in the eight neighbours.

use crate::figure::Cell;
use crate::map::cell_flags as cf;
use crate::path::heuristic;
use crate::world::World;

/// The eye above the ground of a figure and of a tower (figure flag 0x20000), in height units
/// (0x007635D3: 0xAF and 0x307).
pub const EYE: u16 = 0xAF;
pub const TOWER_EYE: u16 = 0x307;
/// What a blocked building cell and the object footprint bit add to a cell's top (0x0075083D).
const SHADE: u16 = 500;
/// The slope a cell must beat its bucket's horizon by, before the division (0x0075083D).
const SEEN_MARGIN: u32 = 100;
/// The empty horizon (0xFFFE7960).
const NO_HORIZON: i32 = -100_000;
/// Angle buckets around the looker.
const BUCKETS: usize = 256;
/// Half a cell in the 1/256 units of the angle function.
const HALF: u32 = 0x80;

/// The cells one look sees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SightField {
    origin: Cell,
    radius: u16,
    min_distance: u16,
    side: usize,
    seen: Vec<bool>,
}

impl SightField {
    /// Whether the cell was seen on this look (the looker's own cell always is: 0x00750C25 marks
    /// it with the field's id before the sweep).
    pub fn sees(&self, cell: Cell) -> bool {
        if cell == self.origin {
            return true;
        }
        let r = i32::from(self.radius);
        let dx = i32::from(cell.x) - i32::from(self.origin.x) + r;
        let dy = i32::from(cell.y) - i32::from(self.origin.y) + r;
        if dx < 0 || dy < 0 {
            return false;
        }
        let (dx, dy) = (dx as usize, dy as usize);
        if dx >= self.side || dy >= self.side {
            return false;
        }
        self.seen.get(dy * self.side + dx).copied().unwrap_or(false)
    }

    /// How many cells were seen, the looker's own not counted.
    pub fn count(&self) -> usize {
        self.seen.iter().filter(|s| **s).count()
    }

    fn mark(&mut self, cell: Cell) {
        let r = i32::from(self.radius);
        let dx = i32::from(cell.x) - i32::from(self.origin.x) + r;
        let dy = i32::from(cell.y) - i32::from(self.origin.y) + r;
        if dx < 0 || dy < 0 {
            return;
        }
        let (dx, dy) = (dx as usize, dy as usize);
        if dx < self.side && dy < self.side {
            if let Some(s) = self.seen.get_mut(dy * self.side + dx) {
                *s = true;
            }
        }
    }
}

/// The angle bucket of the direction from `a` to `b`, both in 1/256 cells (0x0075069C): eight
/// octants of 32 buckets, 0 pointing down the y axis, counted towards +x.
fn bucket(ax: u32, ay: u32, bx: u32, by: u32) -> usize {
    // `32 * shorter / longer`, the engine's integer slope; a zero denominator only occurs for
    // the looker's own cell (never visited), where 0 keeps the function total.
    fn slope(shorter: u32, longer: u32) -> u32 {
        shorter.saturating_mul(32).checked_div(longer).unwrap_or(0)
    }
    let v = if bx < ax {
        let dx = ax - bx;
        if ay <= by {
            let dy = by - ay;
            if dy <= dx {
                slope(dy, dx) + 0xBF
            } else {
                0xFF - slope(dx, dy)
            }
        } else {
            let dy = ay - by;
            if dx < dy {
                slope(dx, dy) + 0x7F
            } else {
                0xBF - slope(dy, dx)
            }
        }
    } else {
        let dx = bx - ax;
        if by < ay {
            let dy = ay - by;
            if dy <= dx {
                slope(dy, dx) + 0x3F
            } else {
                0x7F - slope(dx, dy)
            }
        } else {
            let dy = by - ay;
            if dx < dy {
                slope(dx, dy)
            } else {
                0x3F_u32.wrapping_sub(slope(dy, dx))
            }
        }
    };
    usize::from(v as u16) % BUCKETS
}

/// The buckets of the two corners of cell `b` that bound it as seen from `a` (0x0075074A).
fn corner_buckets(a: Cell, b: Cell) -> (usize, usize) {
    let (ax, ay) = (u32::from(a.x) << 8, u32::from(a.y) << 8);
    let (bx, by) = (u32::from(b.x) << 8, u32::from(b.y) << 8);
    let plus = |v: u32| v.wrapping_add(HALF);
    let minus = |v: u32| v.wrapping_sub(HALF);
    let (lo, hi) = match (b.x < a.x, b.y < a.y) {
        (true, true) => ((plus(bx), minus(by)), (minus(bx), plus(by))),
        (true, false) => ((minus(bx), minus(by)), (plus(bx), plus(by))),
        (false, true) => ((plus(bx), plus(by)), (minus(bx), minus(by))),
        (false, false) => ((minus(bx), plus(by)), (plus(bx), minus(by))),
    };
    (bucket(ax, ay, lo.0, lo.1), bucket(ax, ay, hi.0, hi.1))
}

/// The buckets of every cell offset within a radius, computed once (ours, perf5-r41; PERF-01
/// J16-11): [`bucket`] and [`corner_buckets`] depend only on the offset from the looker - as long
/// as no corner `+-HALF` wraps below zero, i.e. the looker is more than `radius` cells from the
/// low edges - so the sweep looks them up instead of dividing six times per cell. The table is
/// built from a looker well inside the map and is bit-identical to the direct computation.
struct BucketTable {
    radius: u16,
    side: usize,
    /// (middle, low corner, high corner) by offset row, column.
    entries: Vec<[u8; 3]>,
}

/// The largest radius with a table (a 257 x 257 table is 200 KB).
const TABLE_RADIUS_MAX: u16 = 128;

thread_local! {
    static TABLES: std::cell::RefCell<Vec<std::rc::Rc<BucketTable>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

impl BucketTable {
    fn of(radius: u16) -> Option<std::rc::Rc<BucketTable>> {
        if radius > TABLE_RADIUS_MAX {
            return None;
        }
        TABLES.with(|tables| {
            let mut tables = tables.borrow_mut();
            if let Some(found) = tables.iter().find(|t| t.radius == radius) {
                return Some(found.clone());
            }
            let side = usize::from(radius) * 2 + 1;
            let centre = Cell::new(radius + 1, radius + 1);
            let mut entries = vec![[0u8; 3]; side * side];
            for row in 0..side {
                for col in 0..side {
                    let cell = Cell::new(col as u16 + 1, row as u16 + 1);
                    if cell == centre {
                        continue;
                    }
                    let middle = bucket(
                        u32::from(centre.x) << 8,
                        u32::from(centre.y) << 8,
                        u32::from(cell.x) << 8,
                        u32::from(cell.y) << 8,
                    );
                    let (lo, hi) = corner_buckets(centre, cell);
                    if let Some(slot) = entries.get_mut(row * side + col) {
                        *slot = [middle as u8, lo as u8, hi as u8];
                    }
                }
            }
            let table = std::rc::Rc::new(BucketTable {
                radius,
                side,
                entries,
            });
            tables.push(table.clone());
            Some(table)
        })
    }

    /// The buckets of `cell` seen from `origin`, `None` for a cell outside the table's square.
    fn get(&self, origin: Cell, cell: Cell) -> Option<(usize, usize, usize)> {
        let r = i32::from(self.radius);
        let col = i32::from(cell.x) - i32::from(origin.x) + r;
        let row = i32::from(cell.y) - i32::from(origin.y) + r;
        if col < 0 || row < 0 || col as usize >= self.side || row as usize >= self.side {
            return None;
        }
        let [middle, lo, hi] = *self.entries.get(row as usize * self.side + col as usize)?;
        Some((usize::from(middle), usize::from(lo), usize::from(hi)))
    }
}

/// Raise the horizon to `slope` over the buckets `lo..=hi`, going round past 255 (0x00750644).
fn raise(horizon: &mut [i32; BUCKETS], lo: usize, hi: usize, slope: i32) {
    let mut i = lo % BUCKETS;
    loop {
        if let Some(h) = horizon.get_mut(i) {
            if *h < slope {
                *h = slope;
            }
        }
        if i == hi % BUCKETS {
            break;
        }
        i = (i + 1) % BUCKETS;
    }
}

/// What a horizon sweep calls for each cell it reaches (0x00750C25): the sight fields and the
/// long-reach approach goal set read the same sweep with their own rules.
pub(crate) trait Sweep {
    /// Whether the cell is passed over without reading its height: no horizon is raised and no
    /// shade falls from it. `None` tests no cell (the sight fields).
    fn skip(&self, cell: Cell) -> bool {
        let _ = cell;
        false
    }
    /// A cell the sweep tests: `single` is the radius-1 test (no horizon, flags and distance
    /// only); otherwise `seen` is the horizon's verdict. The answer is whether the caller takes
    /// the cell.
    fn cell(&mut self, cell: Cell, dist: u32, flags: u16, single: Option<bool>, seen: bool)
        -> bool;
}

/// The horizon sweep of `origin` within `radius` with eye height `eye` (0x00750C25) over
/// `grid`: the circle `dx^2 + dy^2 <= max(2, radius^2)` in the engine's scan order (the row
/// of `x`, then for each `dy` the row below and the row above). Every cell `sweep` does not
/// skip is tested against the buckets its angle covers (0x0075083D); a cell the horizon passes
/// raises it over the corners' buckets (0x00750644) to `(top - eye) / distance`. A blocked
/// cell, never seen, raises `top` by 500 as a building or building field, by the object type's
/// height as an object anchor, and by 500 more for the footprint bit 0x0008.
///
/// `radius == 1` is the single-cell test of 0x0075083D (`argument 6 == 1`): no horizon, and
/// the sweep's answer is `seen`.
pub(crate) fn sweep_grid(
    grid: &crate::map::MapGrid,
    origin: Cell,
    radius: u16,
    eye: u16,
    sweep: &mut dyn Sweep,
) {
    let mut horizon = [NO_HORIZON; BUCKETS];
    let offsets = (radius > 1 && origin.x > radius && origin.y > radius)
        .then(|| BucketTable::of(radius))
        .flatten();
    let eye_top = grid.height(origin).wrapping_add(eye);
    let size = grid.size();
    let r2 = {
        let r2 = radius.wrapping_mul(radius);
        if r2 < 3 {
            2
        } else {
            r2
        }
    };
    let mut look = |x: u16, y: u16| {
        if x >= size || y >= size {
            return;
        }
        let cell = Cell::new(x, y);
        let dx = u32::from(x.abs_diff(origin.x));
        let dy = u32::from(y.abs_diff(origin.y));
        if dx * dx + dy * dy > u32::from(r2) {
            return;
        }
        let dist = heuristic(origin, cell);
        let flags = grid.flags(cell);
        if sweep.skip(cell) {
            return;
        }
        if radius == 1 {
            let single = flags & cf::BLOCKED == 0;
            let _ = sweep.cell(cell, dist, flags, Some(single), single);
            return;
        }
        let mut top = grid.height(cell);
        let blocked = flags & cf::BLOCKED != 0;
        if blocked {
            if flags & cf::OBJECT == 0 {
                if flags & (cf::BUILDING_FIELD | cf::BUILDING) != 0 {
                    top = top.wrapping_add(SHADE);
                }
            } else {
                top = top.wrapping_add(grid.object_top(cell));
            }
        }
        if flags & cf::BIT3 != 0 {
            top = top.wrapping_add(SHADE);
        }
        let (middle, lo, hi) = match offsets.as_ref().and_then(|t| t.get(origin, cell)) {
            Some(found) => found,
            None => {
                let middle = bucket(
                    u32::from(origin.x) << 8,
                    u32::from(origin.y) << 8,
                    u32::from(x) << 8,
                    u32::from(y) << 8,
                );
                let (lo, hi) = corner_buckets(origin, cell);
                (middle, lo, hi)
            }
        };
        let over = u32::from(top).wrapping_sub(u32::from(eye_top));
        let step = dist.max(1) as i32;
        let current = horizon.get(middle).copied().unwrap_or(NO_HORIZON);
        let seen = if current < (over.wrapping_add(SEEN_MARGIN) as i32) / step {
            let slope = (over as i32 / step).max(current);
            raise(&mut horizon, lo, hi, slope);
            !blocked
        } else {
            false
        };
        let _ = sweep.cell(cell, dist, flags, None, seen);
    };
    let (x0, y0) = (origin.x, origin.y);
    for d in 1..=radius {
        look(x0.wrapping_add(d), y0);
        look(x0.wrapping_sub(d), y0);
    }
    for dy in 1..=radius {
        let below = y0.wrapping_add(dy);
        look(x0, below);
        for d in 1..=radius {
            look(x0.wrapping_add(d), below);
            look(x0.wrapping_sub(d), below);
        }
        let above = y0.wrapping_sub(dy);
        look(x0, above);
        for d in 1..=radius {
            look(x0.wrapping_add(d), above);
            look(x0.wrapping_sub(d), above);
        }
    }
}

impl World {
    /// [`sweep_grid`] for the world's grid.
    pub(crate) fn sight_sweep(&self, origin: Cell, radius: u16, eye: u16, sweep: &mut dyn Sweep) {
        sweep_grid(&self.grid, origin, radius, eye, sweep)
    }

    /// The cells a figure standing on `origin` sees within `radius` (0x00750C25), its eye `eye`
    /// above the ground there. The sight pass and the lookout pass 0; the target score's
    /// single-cell test passes 1 (`0x0075C5C1`).
    pub fn sight_field(
        &self,
        origin: Cell,
        radius: u16,
        min_distance: u16,
        eye: u16,
    ) -> SightField {
        let side = usize::from(radius) * 2 + 1;
        let mut field = SightField {
            origin,
            radius,
            min_distance,
            side,
            seen: vec![false; side * side],
        };
        struct Field<'a> {
            grid: &'a crate::map::MapGrid,
            field: &'a mut SightField,
            sector: u16,
            min_distance: u16,
        }
        impl Sweep for Field<'_> {
            fn cell(
                &mut self,
                cell: Cell,
                dist: u32,
                _: u16,
                single: Option<bool>,
                seen: bool,
            ) -> bool {
                let ok = seen && dist >= u32::from(self.min_distance);
                // The single-cell test has no sector (0x0075083D's `argument 6 == 1` branch).
                let sector_ok = single.is_some() || self.grid.sector(cell) == self.sector;
                if ok && sector_ok {
                    self.field.mark(cell);
                }
                ok && sector_ok
            }
        }
        let mut sweep = Field {
            grid: &self.grid,
            field: &mut field,
            sector: self.grid.sector(origin),
            min_distance,
        };
        self.sight_sweep(origin, radius, eye, &mut sweep);
        field
    }

    /// The field a figure sees with its own eye (a tower's when it carries flag 0x20000).
    pub fn figure_sight_field(&self, index: u16, radius: u16) -> Option<SightField> {
        let f = self.figure(index)?;
        let eye = if f.flags & super::NOT_TARGETABLE != 0 {
            TOWER_EYE
        } else {
            EYE
        };
        Some(self.sight_field(f.cell, radius, 0, eye))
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
    use crate::job::JobTable;
    use crate::map::MapGrid;

    #[test]
    fn the_offset_table_equals_the_direct_buckets() {
        for r in [2u16, 5, 17, 40] {
            let table = BucketTable::of(r).unwrap();
            // Origins just inside the table's validity (more than `r` from the low edges) and
            // far inside the map.
            for origin in [
                Cell::new(r + 1, r + 1),
                Cell::new(r + 3, r + 9),
                Cell::new(300, 200),
            ] {
                for dy in -i32::from(r)..=i32::from(r) {
                    for dx in -i32::from(r)..=i32::from(r) {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let cell = Cell::new(
                            (i32::from(origin.x) + dx) as u16,
                            (i32::from(origin.y) + dy) as u16,
                        );
                        let middle = bucket(
                            u32::from(origin.x) << 8,
                            u32::from(origin.y) << 8,
                            u32::from(cell.x) << 8,
                            u32::from(cell.y) << 8,
                        );
                        let (lo, hi) = corner_buckets(origin, cell);
                        assert_eq!(table.get(origin, cell), Some((middle, lo, hi)));
                    }
                }
            }
        }
    }

    #[test]
    fn the_buckets_go_round_from_the_y_axis() {
        let a = (10 << 8, 10 << 8);
        let b = |x: u32, y: u32| bucket(a.0, a.1, x << 8, y << 8);
        assert_eq!(b(10, 20), 0, "straight down the y axis");
        assert_eq!(b(20, 20), 0x3F - 32, "the diagonal");
        assert_eq!(b(20, 10), 0x3F, "along +x");
        assert_eq!(b(10, 0), 0x7F, "straight up");
        assert_eq!(b(0, 10), 0xBF, "along -x");
    }

    #[test]
    fn on_flat_ground_everything_in_the_circle_is_seen() {
        let w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let f = w.sight_field(Cell::new(30, 30), 8, 0, EYE);
        assert!(f.sees(Cell::new(38, 30)));
        assert!(f.sees(Cell::new(35, 35)));
        assert!(!f.sees(Cell::new(37, 37)), "outside the circle");
    }

    #[test]
    fn a_minimum_distance_hides_the_cells_next_to_the_looker() {
        let w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let f = w.sight_field(Cell::new(30, 30), 8, 3, EYE);
        assert!(f.sees(Cell::new(30, 30)), "the looker's own cell is marked");
        assert!(
            !f.sees(Cell::new(31, 30)),
            "one cell away, under the minimum"
        );
        assert!(!f.sees(Cell::new(32, 30)), "two cells away");
        assert!(f.sees(Cell::new(33, 30)), "three cells away");
    }

    #[test]
    fn the_single_cell_test_sees_the_eight_neighbours() {
        let w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let f = w.sight_field(Cell::new(30, 30), 1, 0, EYE);
        for (dx, dy) in [
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ] {
            let c = Cell::new((30 + dx) as u16, (30 + dy) as u16);
            assert!(f.sees(c), "the neighbour ({dx}, {dy})");
        }
        assert!(!f.sees(Cell::new(32, 32)), "two cells away are outside");
    }

    #[test]
    fn a_wall_of_buildings_shades_the_ground_behind_it() {
        let mut grid = MapGrid::flat(64);
        for y in 26..=34 {
            grid.or_flags(Cell::new(33, y), cf::BLOCKED | cf::BUILDING_FIELD);
        }
        let w = World::new(grid, JobTable::from_millis(&[]));
        let f = w.sight_field(Cell::new(30, 30), 8, 0, EYE);
        assert!(f.sees(Cell::new(32, 30)), "in front of the wall");
        assert!(!f.sees(Cell::new(33, 30)), "the wall itself");
        assert!(!f.sees(Cell::new(36, 30)), "behind it");
        assert!(f.sees(Cell::new(30, 37)), "the other way");
    }
}

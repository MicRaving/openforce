// SPDX-License-Identifier: GPL-3.0-or-later
//! A dead figure's rest pose (FIG-JOB-14): the settle seeded at the death tick.
//!
//! The engine has no ragdoll. The Die job (41) plays the die movie for its 2000 ms dwell
//! (FIG-JOB-03), then the corpse jobs 124/137 draw the same movie (0x007DAB80 maps 0x73, 0x7C and
//! 0x89 to clip 0x29, FIG-JOB-04) and the drawing holds its last frame while the corpse drifts at
//! 1.5 cells a second (0x007D8B00). Every corpse of a model therefore comes to rest in the one
//! pose the clip ends in.
//!
//! The rest pose below is **ours**: at the death tick a small set of integers is derived from the
//! killing blow's direction and the victim's pose (its facing and last step), never from the frame
//! clock and never from a random stream, so the same death always gives the same corpse and a
//! replay is exact. The drawing side turns the values into a roll, a yaw and a slide, blended in
//! over the settle (5..=8 ticks, 0.5..0.8 s) and then kept; the sim's cell and every loot/corpse
//! rule are untouched.

use crate::direction::Direction;
use crate::figure::{Cell, Figure};
use crate::map::{cell_flags as cf, MapGrid};
use crate::spells::Blow;

/// Units of a full turn in [`CorpsePose::roll`] and [`CorpsePose::yaw`].
pub const TURN_UNITS: i32 = 1024;
/// Units of a cell in [`CorpsePose::slide`].
pub const CELL_UNITS: i32 = 1024;

/// The shortest and longest settle, in ticks (0.5 s and 0.8 s at the 10 Hz tick).
pub const SETTLE_TICKS_MIN: u8 = 5;
pub const SETTLE_TICKS_MAX: u8 = 8;

/// The roll range, in 1/1024 turn: 20 to 40 degrees onto the body's side.
pub const ROLL_MIN: i16 = 57;
pub const ROLL_MAX: i16 = 114;

/// The slide's length range, in 1/1024 cell: about 5.5 to 10 cm along the blow.
pub const SLIDE_MIN: i16 = 40;
pub const SLIDE_MAX: i16 = 72;

/// How a corpse comes to rest: the direction it falls away from the killing blow and the small
/// roll, yaw and slide that make the resting pose. Seeded once, at the death tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CorpsePose {
    /// The direction (0..=7) the body falls, away from the killing blow.
    pub fall: u8,
    /// The rest roll about the body's long axis, 1/1024 turn, signed (positive = onto one side).
    pub roll: i16,
    /// A small yaw offset from the fall bearing, 1/1024 turn, signed: the body does not lie
    /// exactly along the blow.
    pub yaw: i16,
    /// The rest slide off the figure's cell, 1/1024 cell, in grid (x, y).
    pub slide: (i16, i16),
    /// How many ticks the settle takes (5..=8).
    pub settle_ticks: u8,
    /// The tick the settle starts: the tick Die (41) ends and the corpse job begins.
    pub settle_from: u64,
    /// The ragdoll throw (H9, ours): where the killing blow carries the body, in 1/1024 cell from
    /// the death cell's centre, already cut short by the terrain ([`CorpsePose::throw`]).
    /// Computed whether or not ragdolls are drawn; the drawing's setting never reaches the sim.
    pub push: (i16, i16),
    /// The standing cell the body rests in after the throw: the death cell itself, or one of its
    /// eight neighbours that is a reachable, dry, open standing cell. The figure's own cell (what
    /// looting and every rule read) stays the death cell; this is where the body lies, within one
    /// step of it, so a looter at the death cell reaches it.
    pub rest_cell: Cell,
}

/// The longest throw, in 1/1024 cell: under one cell, so the body never leaves the 3x3 block
/// around the death cell.
pub const PUSH_MAX: i32 = 900;
/// A throw's base length by blow kind, and what each point of damage adds (1/1024 cell).
const PUSH_BASE: [(Blow, i32, i32); 3] = [
    (Blow::Melee, 140, 7),
    (Blow::Ranged, 200, 6),
    (Blow::Spell, 260, 9),
];
/// The throw is walked in steps of this many 1/1024 cell.
const PUSH_STEP: i32 = 64;
/// How far from an unsafe cell's edge (1/1024 cell) the body stops: it never lies half over it.
const EDGE_MARGIN: i32 = 224;
/// The steepest drop or climb, in height units, between two cells a body is thrown across.
const SLOPE_LIMIT: u32 = 60;

impl CorpsePose {
    /// The rest pose of `victim`, killed by a blow from `killer_cell` (the attacker's cell; `None`
    /// when no figure claims the kill) at `tick`.
    ///
    /// Pure: the same victim, blow and tick always give the same pose.
    pub fn seed(victim: &Figure, killer_cell: Option<Cell>, tick: u64) -> CorpsePose {
        // The blow pushes the body away from the attacker; without an attacker the body falls the
        // way it was facing (its pose is all there is to go on).
        let blow = killer_cell.and_then(|from| octant(from, victim.cell));
        let fall = blow.unwrap_or_else(|| victim.direction.index());
        // A killer in the victim's own cell is no direction at all: treat it as no attacker.
        let attacker = killer_cell.filter(|_| blow.is_some());
        let h = state_hash(victim, attacker, fall);
        let side = if h & 0x100 != 0 { 1i16 } else { -1 };
        let roll =
            side * (ROLL_MIN + ((h >> 1) % u32::from((ROLL_MAX - ROLL_MIN + 1) as u16)) as i16);
        let yaw = ((h >> 9) % 41) as i16 - 20;
        let length = SLIDE_MIN + ((h >> 17) % 33) as i16;
        // Mostly along the fall, a quarter of it to one side: the body slides out of its own feet.
        let (fx, fy) = Direction::new(fall).delta();
        let (sx, sy) = Direction::new(fall)
            .turned(if h & 0x400 != 0 { 2 } else { -2 })
            .delta();
        let l = i32::from(length);
        let slide = (
            ((fx * 3 + sx) * l / 4) as i16,
            ((fy * 3 + sy) * l / 4) as i16,
        );
        CorpsePose {
            fall,
            roll,
            yaw,
            slide,
            settle_ticks: SETTLE_TICKS_MIN + (h >> 25) as u8 % 4,
            settle_from: tick,
            push: (0, 0),
            rest_cell: victim.cell,
        }
    }

    /// The pose with the killing blow's throw (H9): `blow` and `amount` set how far the body is
    /// carried away from the attacker, [`throw`] cuts that short wherever the next step would
    /// leave open ground, and the result is the rest cell. Integer only; no random draw.
    pub fn with_throw(mut self, grid: &MapGrid, victim: Cell, blow: Blow, amount: u16) -> Self {
        // A spell blow that is also ranged throws like spell damage (the kind the spell's own
        // records use); the two flags meet only in a mod's `DealDamage`.
        let kind = if blow.is_spell() {
            Blow::Spell
        } else if blow.is_ranged() {
            Blow::Ranged
        } else {
            Blow::Melee
        };
        let (base, per) = PUSH_BASE
            .iter()
            .find(|(b, _, _)| *b == kind)
            .map_or((140, 7), |(_, b, p)| (*b, *p));
        let length = (base + per * i32::from(amount.min(200))).min(PUSH_MAX);
        let (push, rest) = throw(grid, victim, self.fall_direction(), length);
        self.push = push;
        self.rest_cell = rest;
        self
    }

    /// The direction the body falls.
    pub fn fall_direction(&self) -> Direction {
        Direction::new(self.fall)
    }

    /// The settle's progress at `tick`, in 1/1024 of the way to the rest pose, eased out so the
    /// body decelerates into it (never overshoots, never bounces).
    pub fn settle(&self, tick: u64) -> u16 {
        let ticks = u64::from(self.settle_ticks.max(1));
        let done = tick.saturating_sub(self.settle_from).min(ticks);
        let left = ticks - done;
        let progress = TURN_UNITS as u64 - left * left * TURN_UNITS as u64 / (ticks * ticks);
        progress as u16
    }

    /// Whether the body has reached its rest pose at `tick`.
    pub fn settled(&self, tick: u64) -> bool {
        self.settle(tick) >= TURN_UNITS as u16
    }
}

impl Figure {
    /// The rest pose to draw for this figure (FIG-JOB-14, DOC-13): the pose a death in this run
    /// seeded, or - for a corpse whose pose the save did not carry (a retail save, a dump from
    /// before the extras image held poses) - the settled no-killer pose derived from the record
    /// itself. `None` for a figure that is not dead and has no pose.
    ///
    /// The derivation is the same pure function [`CorpsePose::seed`] uses (cell, unit, race,
    /// facing, last step), with `settle_from` 0 so the body lies at rest from the first frame: two
    /// loads of one file draw one pose. It is drawn from the record and **not** written into the
    /// world, so the sim's state (the sync hash, the figure record and an untouched resave) does
    /// not change with it.
    pub fn corpse_pose(&self) -> Option<CorpsePose> {
        if let Some(pose) = self.corpse {
            return Some(pose);
        }
        if !self.has_flag(crate::figure::figure_flags::DEAD) {
            return None;
        }
        Some(CorpsePose::seed(self, None, 0))
    }
}

/// Whether a body may lie in `cell`: open ground, dry, no object or building, in `sector`.
pub fn open_standing(grid: &MapGrid, cell: Cell, sector: u16) -> bool {
    grid.passable(cell)
        && grid.sector(cell) == sector
        && grid.flags(cell)
            & (cf::BLOCKED
                | cf::WATER
                | cf::SHORE
                | cf::OBJECT
                | cf::BUILDING
                | cf::BUILDING_FIELD
                | cf::MAP_BLOCKED)
            == 0
}

/// Carry a body `length` (1/1024 cell) from the centre of `from` along `direction`, step by
/// step, and stop before any step that would take it onto ground that is not open standing
/// ([`open_standing`]), across a path-blocked edge, down or up a cliff ([`SLOPE_LIMIT`]), or
/// within [`EDGE_MARGIN`] of such a cell. Returns the offset reached and the cell it lies in.
pub fn throw(grid: &MapGrid, from: Cell, direction: Direction, length: i32) -> ((i16, i16), Cell) {
    let sector = grid.sector(from);
    let (dx, dy) = direction.delta();
    // A diagonal step is scaled to the same length (181/256 is about 1/sqrt 2).
    let (ux, uy) = if dx != 0 && dy != 0 {
        (dx * PUSH_STEP * 181 / 256, dy * PUSH_STEP * 181 / 256)
    } else {
        (dx * PUSH_STEP, dy * PUSH_STEP)
    };
    let step_len = ((ux * ux + uy * uy) as f64).sqrt() as i32;
    let steps = if step_len == 0 { 0 } else { length / step_len };
    let (mut ox, mut oy) = (0i32, 0i32);
    let mut cell = from;
    for _ in 0..steps {
        let (nx, ny) = (ox + ux, oy + uy);
        // The body's position in 1/1024 cell from the death cell's corner, and the point a body's
        // length ahead of it (the margin) that must also be open ground.
        let probe = |x: i32, y: i32| {
            let px = 512 + x;
            let py = 512 + y;
            let cx = i32::from(from.x) + px.div_euclid(CELL_UNITS);
            let cy = i32::from(from.y) + py.div_euclid(CELL_UNITS);
            (cx, cy)
        };
        let (ax, ay) = (
            nx + ux.signum() * EDGE_MARGIN,
            ny + uy.signum() * EDGE_MARGIN,
        );
        let mut ok = true;
        for (px, py) in [probe(nx, ny), probe(ax, ay), probe(ax, ny), probe(nx, ay)] {
            let (Ok(cx), Ok(cy)) = (u16::try_from(px), u16::try_from(py)) else {
                ok = false;
                break;
            };
            let target = Cell::new(cx, cy);
            if target == from {
                continue;
            }
            if !open_standing(grid, target, sector) || !crossing_ok(grid, from, target) {
                ok = false;
                break;
            }
        }
        if !ok {
            break;
        }
        ox = nx;
        oy = ny;
        let (cx, cy) = probe(ox, oy);
        if let (Ok(cx), Ok(cy)) = (u16::try_from(cx), u16::try_from(cy)) {
            cell = Cell::new(cx, cy);
        }
    }
    ((ox as i16, oy as i16), cell)
}

/// Whether a body can be carried from `from` into the neighbouring `to` (or a cell up to two
/// away): the direct step is open and the height change is no cliff.
fn crossing_ok(grid: &MapGrid, from: Cell, to: Cell) -> bool {
    let dx = i32::from(to.x) - i32::from(from.x);
    let dy = i32::from(to.y) - i32::from(from.y);
    if dx.abs() > 1 || dy.abs() > 1 {
        return false;
    }
    let Some(direction) = octant(from, to) else {
        return true;
    };
    if !grid.can_step(from, Direction::new(direction)) {
        return false;
    }
    grid.height(from).abs_diff(grid.height(to)) as u32 <= SLOPE_LIMIT
}

/// The 8-way grid direction from `from` to `to` (FIG-JOB-12), `None` for the same cell.
pub fn octant(from: Cell, to: Cell) -> Option<u8> {
    let dx = i32::from(to.x) - i32::from(from.x);
    let dy = i32::from(to.y) - i32::from(from.y);
    if dx == 0 && dy == 0 {
        return None;
    }
    let index = match (dx.signum(), dy.signum()) {
        (1, 0) => 0,
        (1, -1) => 1,
        (0, -1) => 2,
        (-1, -1) => 3,
        (-1, 0) => 4,
        (-1, 1) => 5,
        (0, 1) => 6,
        _ => 7,
    };
    Some(index)
}

/// A stable mix of the death state. Its only job is to spread the rest values over the figures
/// and the eight blows without a random stream, so the pose can never consume a draw the rest of
/// the sim depends on.
fn state_hash(victim: &Figure, killer_cell: Option<Cell>, fall: u8) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    let words = [
        victim.cell.x,
        victim.cell.y,
        victim.unit_id,
        u16::from(victim.race),
        u16::from(victim.direction.index()),
        u16::from(victim.last_direction.index()),
        u16::from(fall),
    ];
    for word in words {
        h = (h ^ u32::from(word)).wrapping_mul(0x0100_0193);
    }
    if let Some(from) = killer_cell {
        let dx = i32::from(victim.cell.x) - i32::from(from.x);
        let dy = i32::from(victim.cell.y) - i32::from(from.y);
        let push = (dx.unsigned_abs() & 0xFF) | ((dy.unsigned_abs() & 0xFF) << 8);
        h = (h ^ push).wrapping_mul(0x0100_0193);
    } else {
        h = (h ^ 0xA5A5_5A5A).wrapping_mul(0x0100_0193);
    }
    // The finaliser of a 32-bit mix.
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^ (h >> 16)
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
    use crate::job::JobId;

    fn victim(cell: Cell, facing: u8, unit: u16) -> Figure {
        let mut f = Figure {
            cell,
            destination: cell,
            unit_id: unit,
            ..Figure::default()
        };
        f.direction = Direction::new(facing);
        f.last_direction = Direction::new(facing);
        f.job.id = JobId::HIT_TARGET;
        f
    }

    #[test]
    fn a_blow_from_the_west_lays_the_body_east() {
        let v = victim(Cell::new(50, 50), 2, 1148);
        let pose = CorpsePose::seed(&v, Some(Cell::new(49, 50)), 100);
        assert_eq!(pose.fall, 0, "pushed +x, away from the attacker");
        assert_eq!(pose.fall_direction(), Direction::new(0));
        // From the north-east the body falls south-west.
        let pose = CorpsePose::seed(&v, Some(Cell::new(52, 48)), 100);
        assert_eq!(pose.fall, Direction::new(5).index());
    }

    #[test]
    fn no_attacker_falls_the_way_the_body_faced() {
        let v = victim(Cell::new(50, 50), 2, 1148);
        let pose = CorpsePose::seed(&v, None, 100);
        assert_eq!(pose.fall, 2);
        // A killer in the victim's own cell has no direction either.
        assert_eq!(CorpsePose::seed(&v, Some(v.cell), 100), pose);
    }

    #[test]
    fn three_blows_from_three_sides_give_three_rest_poses() {
        let v = victim(Cell::new(50, 50), 2, 1148);
        let a = CorpsePose::seed(&v, Some(Cell::new(49, 50)), 100);
        let b = CorpsePose::seed(&v, Some(Cell::new(51, 50)), 100);
        let c = CorpsePose::seed(&v, Some(Cell::new(50, 49)), 100);
        assert_ne!(a.fall, b.fall);
        assert_ne!(a.fall, c.fall);
        // The seeded values differ too, not only the bearing.
        assert_ne!((a.roll, a.yaw, a.slide), (b.roll, b.yaw, b.slide));
    }

    #[test]
    fn the_seed_is_pure_and_does_not_depend_on_the_tick() {
        let v = victim(Cell::new(50, 50), 2, 1148);
        let killer = Some(Cell::new(48, 49));
        let a = CorpsePose::seed(&v, killer, 10);
        let b = CorpsePose::seed(&v, killer, 10);
        assert_eq!(a, b);
        // The settle start is the only thing the tick sets.
        let mut later = CorpsePose::seed(&v, killer, 900);
        assert_eq!(a.settle_from, 10);
        assert_eq!(later.settle_from, 900);
        later.settle_from = a.settle_from;
        assert_eq!(a, later);
    }

    #[test]
    fn every_rest_pose_slides_a_few_centimetres_and_rolls_onto_a_side() {
        for dx in 0..8u16 {
            for facing in 0..8u8 {
                let v = victim(Cell::new(40 + dx, 60), facing, 1100 + dx);
                let from = Cell::new(40 + dx - 1, 59);
                let pose = CorpsePose::seed(&v, Some(from), 0);
                assert!(
                    (ROLL_MIN..=ROLL_MAX).contains(&pose.roll.abs()),
                    "roll {} outside the side range",
                    pose.roll
                );
                assert!(
                    (-20..=20).contains(&pose.yaw),
                    "yaw offset {} too large",
                    pose.yaw
                );
                // Never farther than an eighth of a cell (17.5 cm); the body stays on its cell.
                let len = (f32::from(pose.slide.0) * f32::from(pose.slide.0)
                    + f32::from(pose.slide.1) * f32::from(pose.slide.1))
                .sqrt();
                assert!(
                    len >= 0.7 * f32::from(SLIDE_MIN) && len <= 1.2 * f32::from(SLIDE_MAX),
                    "slide {len} out of range for blow {dx} facing {facing}"
                );
                assert!(len < CELL_UNITS as f32 / 8.0);
            }
        }
    }

    #[test]
    fn the_settle_takes_half_to_eight_tenths_of_a_second() {
        for dx in 0..8u16 {
            let v = victim(Cell::new(30 + dx, 30), dx as u8, 2000 + dx);
            let pose = CorpsePose::seed(&v, Some(Cell::new(30 + dx, 29)), 0);
            assert!(
                (SETTLE_TICKS_MIN..=SETTLE_TICKS_MAX).contains(&pose.settle_ticks),
                "settle {} ticks",
                pose.settle_ticks
            );
            assert_eq!(pose.settle(0), 0);
            assert!(!pose.settled(0));
            let before = pose.settle(u64::from(pose.settle_ticks) - 1);
            assert!(before > 0 && before < TURN_UNITS as u16);
            assert_eq!(pose.settle(u64::from(pose.settle_ticks)), TURN_UNITS as u16);
            assert!(pose.settled(u64::from(pose.settle_ticks)));
            assert!(pose.settled(10_000));
            // Monotonic, never over the rest pose.
            let mut last = 0;
            for tick in 0..=u64::from(pose.settle_ticks) + 1 {
                let p = pose.settle(tick);
                assert!(p >= last && p <= TURN_UNITS as u16);
                last = p;
            }
        }
    }

    fn terrain() -> MapGrid {
        let mut g = MapGrid::flat(32);
        // A pond to the east, a cliff (a 500 unit step) to the north, a closed wall to the south.
        for y in 0..32 {
            g.or_flags(Cell::new(17, y), cf::WATER);
            g.set_height(Cell::new(y, 14), 500);
        }
        for x in 0..32 {
            g.or_flags(Cell::new(x, 18), cf::BLOCKED);
        }
        g.recompute_path_bits();
        g.label_sectors();
        g
    }

    #[test]
    fn the_corpse_rests_on_open_ground_never_in_water_or_off_a_cliff() {
        let g = terrain();
        let mut moved = 0;
        for x in 13..=17u16 {
            for y in 13..=18u16 {
                let at = Cell::new(x, y);
                if !open_standing(&g, at, g.sector(at)) || g.height(at) != 0 {
                    continue;
                }
                for fall in 0..8u8 {
                    for amount in [0u16, 5, 40, 400] {
                        for blow in [Blow::Melee, Blow::Ranged, Blow::Spell] {
                            let mut pose = CorpsePose::seed(&victim(at, fall, 1148), None, 0);
                            pose.fall = fall;
                            let pose = pose.with_throw(&g, at, blow, amount);
                            let rest = pose.rest_cell;
                            assert!(open_standing(&g, rest, g.sector(at)), "{at:?} -> {rest:?}");
                            assert_eq!(g.flags(rest) & cf::WATER, 0);
                            assert_eq!(g.height(rest), 0, "off a cliff at {at:?} -> {rest:?}");
                            assert!(rest.x.abs_diff(at.x) <= 1 && rest.y.abs_diff(at.y) <= 1);
                            assert!(i32::from(pose.push.0).abs() <= PUSH_MAX);
                            assert!(i32::from(pose.push.1).abs() <= PUSH_MAX);
                            if rest != at {
                                moved += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(
            moved > 0,
            "some blows must carry a body to a neighbour cell"
        );
    }

    #[test]
    fn a_harder_blow_throws_farther_and_open_ground_lets_it_go() {
        let g = MapGrid::flat(32);
        let at = Cell::new(10, 10);
        let len = |blow, amount| {
            let mut p = CorpsePose::seed(&victim(at, 0, 1), None, 0);
            p.fall = 0;
            let p = p.with_throw(&g, at, blow, amount);
            i32::from(p.push.0)
        };
        assert!(len(Blow::Melee, 5) < len(Blow::Melee, 60));
        assert!(len(Blow::Melee, 30) < len(Blow::Spell, 30));
        assert!(len(Blow::Spell, 200) <= PUSH_MAX);
    }

    #[test]
    fn the_throw_is_pure_so_a_replay_is_exact() {
        let g = terrain();
        let at = Cell::new(15, 16);
        let base = CorpsePose::seed(&victim(at, 3, 7), Some(Cell::new(14, 16)), 9);
        assert_eq!(
            base.with_throw(&g, at, Blow::Ranged, 33),
            base.with_throw(&g, at, Blow::Ranged, 33)
        );
    }

    #[test]
    fn every_octant_of_the_grid_is_named() {
        let at = Cell::new(10, 10);
        let expected = [
            (1, 0),
            (1, -1),
            (0, -1),
            (-1, -1),
            (-1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ];
        for (index, (dx, dy)) in expected.into_iter().enumerate() {
            let to = Cell::new(
                u16::try_from(10 + dx).unwrap(),
                u16::try_from(10 + dy).unwrap(),
            );
            assert_eq!(octant(at, to), Some(index as u8));
        }
        assert_eq!(octant(at, at), None);
    }
}

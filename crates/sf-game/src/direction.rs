// SPDX-License-Identifier: GPL-3.0-or-later
//! The eight walking directions (FIG-JOB-12) and the stored path code (PATH-01-06).

/// A grid direction, 0..=7. 0 = +x, then counter-clockwise in screen terms: 1 = (+x,-y), 2 = -y,
/// 3 = (-x,-y), 4 = -x, 5 = (-x,+y), 6 = +y, 7 = (+x,+y). Odd directions are diagonals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Direction(u8);

impl Direction {
    /// A direction from any byte; only the low three bits count.
    pub const fn new(d: u8) -> Self {
        Self(d & 7)
    }

    pub const fn index(self) -> u8 {
        self.0
    }

    pub const fn is_diagonal(self) -> bool {
        self.0 & 1 == 1
    }

    pub const fn opposite(self) -> Self {
        Self::new(self.0 + 4)
    }

    /// Turn by `steps` eighths (positive = +1 direction index).
    pub const fn turned(self, steps: i8) -> Self {
        Self::new((self.0 as i8).wrapping_add(steps) as u8)
    }

    /// The cell offset of one step.
    pub const fn delta(self) -> (i32, i32) {
        let dx = match self.0 {
            7 | 0 | 1 => 1,
            3..=5 => -1,
            _ => 0,
        };
        let dy = match self.0 {
            5..=7 => 1,
            1..=3 => -1,
            _ => 0,
        };
        (dx, dy)
    }
}

/// The facing octant of a signed cell delta (FIG-JOB-12, engine 0x006AC9D0), the exact integer
/// pick: no floats and no single ratio test.
///
/// The engine turns the delta into a 256-step angle and snaps it to eight 0x20-wide bands. Its
/// angle runs +y = 0x00, +x = 0x40, -y = 0x80, -x = 0xC0; per quadrant it computes `32 * s / l`
/// (integer, `s = min(|dx|, |dy|)`, `l = max(..)`) and adds it to the quadrant's lower base or
/// subtracts it from its upper base. The bands then name the direction:
///
/// | angle | direction |
/// |---|---|
/// | `0x00..=0x10` or `0xF1..=0xFF` | 6 (+y) |
/// | `0x11..=0x30` | 7 (+x,+y) |
/// | `0x31..=0x50` | 0 (+x) |
/// | `0x51..=0x70` | 1 (+x,-y) |
/// | `0x71..=0x90` | 2 (-y) |
/// | `0x91..=0xB0` | 3 (-x,-y) |
/// | `0xB1..=0xD0` | 4 (-x) |
/// | `0xD1..=0xF0` | 5 (-x,+y) |
///
/// The 6 band wraps through 0: it is `0xF1..=0x10`, 32 values like every other band. The integer
/// division makes the axis/diagonal boundary **asymmetric by one unit** around the exact 1:2 ratio:
/// (2,1) is diagonal 7 but (2,-1) is axis 0, and (1,2) is axis 6 but (1,-2) is diagonal 1. A plain
/// `2*s >= l` test, or a `tan(22.5°)` ratio (0.4142), is therefore not the engine's rule.
///
/// The axes bypass the ladder: (+x,0) is 0 and (-x,0) is 4. A zero delta reads angle 0 and picks 6
/// (the engine's ladder falls through to the +y band); the callers that turn a figure guard the
/// same cell first (the walk handler 0x007693A0 tests the cell, [`crate::handlers::direction_toward`]
/// reads `None`).
///
/// Vectors: `the_facing_octant_is_the_engines_band_table`; [trace T-000: all 8 directions occur].
pub fn facing_from_delta(dx: i32, dy: i32) -> Direction {
    if dy == 0 {
        return Direction::new(if dx > 0 {
            0
        } else if dx < 0 {
            4
        } else {
            6
        });
    }
    if dx == 0 {
        return Direction::new(if dy < 0 { 2 } else { 6 });
    }
    // The engine's angle in 1/256 turn; `ax`/`ay` are nonzero, and each division's divisor is the
    // larger or the equal magnitude of the branch, so neither is ever 0.
    let ax = dx.unsigned_abs();
    let ay = dy.unsigned_abs();
    let angle = match (dx > 0, dy > 0) {
        (true, true) => {
            if ax < ay {
                (ax << 5) / ay
            } else {
                0x40 - (ay << 5) / ax
            }
        }
        (true, false) => {
            if ay <= ax {
                0x40 + (ay << 5) / ax
            } else {
                0x80 - (ax << 5) / ay
            }
        }
        (false, true) => {
            if ay <= ax {
                0xC0 + (ay << 5) / ax
            } else {
                0x100 - (ax << 5) / ay
            }
        }
        (false, false) => {
            if ax < ay {
                0x80 + (ax << 5) / ay
            } else {
                0xC0 - (ay << 5) / ax
            }
        }
    };
    Direction::new(match angle {
        0x00..=0x10 | 0xF1..=0xFF => 6,
        0x11..=0x30 => 7,
        0x31..=0x50 => 0,
        0x51..=0x70 => 1,
        0x71..=0x90 => 2,
        0x91..=0xB0 => 3,
        0xB1..=0xD0 => 4,
        // 0xD1..=0xF0 (the other bands cover the whole 0..=0xFF range).
        _ => 5,
    })
}

/// The compressed plan stored on a walking figure (`path_bits`): a prefix code read from the most
/// significant bit, each code naming the next step relative to the previous one.
///
/// | code | next step |
/// |---|---|
/// | `10` | same |
/// | `11` | +1 |
/// | `00` | -1 |
/// | `0100` | -2 |
/// | `0101` | -3 |
/// | `0110` | +2 |
/// | `0111` | +3 |
///
/// The code ends in a terminating 1 bit; a value of 0 means "no stored plan, search again".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct PathCode(pub u32);

impl PathCode {
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The next step after `previous`, and the code with that step consumed.
    pub fn next(self, previous: Direction) -> (Direction, PathCode) {
        let top = self.0 >> 30;
        let (turn, width) = match top {
            0b10 => (0, 2),
            0b11 => (1, 2),
            0b00 => (-1, 2),
            _ => match (self.0 >> 28) & 0b11 {
                0b00 => (-2, 4),
                0b01 => (-3, 4),
                0b10 => (2, 4),
                _ => (3, 4),
            },
        };
        // Once only the terminating bit is left the plan is used up: it reads as empty (0), and
        // the walker plans again at its next step (T-001).
        let rest = self.0 << width;
        let rest = if rest == 1 << 31 { 0 } else { rest };
        (previous.turned(turn), PathCode(rest))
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
    fn deltas_match_the_engine() {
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
        for (d, want) in expected.iter().enumerate() {
            assert_eq!(Direction::new(d as u8).delta(), *want, "direction {d}");
        }
        assert_eq!(Direction::new(3).opposite(), Direction::new(7));
        assert_eq!(Direction::new(0).turned(-1), Direction::new(7));
    }

    /// FIG-JOB-12, engine 0x006AC9D0: the facing octant is the integer band table, not
    /// `tan(22.5°)`. Every quadrant, both `|dx| > |dy|` and `|dy| > |dx|`, the axes and the exact
    /// band edges. The vectors (7,3), (3,7), (2,-1) and (1,2) all return the diagonal under the
    /// old `tan(22.5°)` test, so these vectors fail on the old code.
    #[test]
    fn the_facing_octant_is_the_engines_band_table() {
        // (dx, dy, direction); the comment on an edge vector is the engine's integer angle.
        let cases = [
            // The four axes: the two horizontal ones bypass the band ladder, the vertical ones
            // read angle 0x00/0x80.
            (1, 0, 0),
            (7, 0, 0),
            (-1, 0, 4),
            (-7, 0, 4),
            (0, 1, 6),
            (0, 7, 6),
            (0, -1, 2),
            (0, -7, 2),
            // One long delta per direction: the pick is unambiguous.
            (10, 0, 0),
            (10, -10, 1),
            (0, -10, 2),
            (-10, -10, 3),
            (-10, 0, 4),
            (-10, 10, 5),
            (0, 10, 6),
            (10, 10, 7),
            // The exact 1:2 ratio, both signs and both branches: the integer division makes the
            // boundary asymmetric. (2,1) and (1,-2) are diagonal, (2,-1) and (1,2) are axis.
            (2, 1, 7),
            (2, -1, 0),
            (1, 2, 6),
            (1, -2, 1),
            (-2, -1, 3),
            (-2, 1, 4),
            (-1, -2, 2),
            (-1, 2, 5),
            // 7:3 (the KB's P1 vector): the engine's axis at angle 0x33/0x4D; tan(22.5°) says
            // diagonal.
            (7, 3, 0),
            (7, -3, 0),
            (-7, 3, 4),
            (-7, -3, 4),
            (3, 7, 6),
            (3, -7, 2),
            (-3, 7, 6),
            (-3, -7, 2),
            // 3:2 is still a diagonal, one band inside.
            (3, 2, 7),
            (2, 3, 7),
            (3, -2, 1),
            (-2, -3, 3),
            (-3, 2, 5),
            (-3, -2, 3),
            // The exact band edges of the integer angle.
            (15, 32, 6),
            (16, 32, 6),
            (17, 32, 7), // 0x0F, 0x10, 0x11
            (32, 16, 7),
            (33, 16, 0), // 0x30, 0x31
            (32, -16, 0),
            (32, -17, 1), // 0x50, 0x51
            (15, -32, 2),
            (16, -32, 1), // 0x71, 0x70
            (-16, -32, 2),
            (-17, -32, 3), // 0x90, 0x91
            (-32, -16, 3),
            (-33, -16, 4), // 0xB0, 0xB1
            (-32, 15, 4),
            (-32, 17, 5), // 0xCF, 0xD1
            (-16, 32, 5),
            (-15, 32, 6), // 0xF0, 0xF1
        ];
        for (dx, dy, want) in cases {
            assert_eq!(
                facing_from_delta(dx, dy),
                Direction::new(want),
                "delta ({dx},{dy})"
            );
        }
        // The engine's raw pick for a zero delta is 6; `direction_toward` reads `None` instead,
        // because its callers keep the facing when the target is on the figure's own cell.
        assert_eq!(facing_from_delta(0, 0), Direction::new(6));
    }

    /// Every direction is picked by its own step delta, scaled past the bands, and the opposite
    /// delta picks the opposite direction.
    #[test]
    fn every_direction_round_trips_through_its_step_delta() {
        for index in 0..8u8 {
            let d = Direction::new(index);
            let (dx, dy) = d.delta();
            assert_eq!(facing_from_delta(dx * 10, dy * 10), d, "direction {index}");
            let (ox, oy) = d.opposite().delta();
            assert_eq!(
                facing_from_delta(ox * 10, oy * 10),
                d.opposite(),
                "opposite of direction {index}"
            );
        }
    }

    /// T-000, hero: at tick 1358 the code 0xACAAA800 (direction 2) is consumed two bits for the
    /// straight step to tick 1362 (0xB2AAA000). At tick 1366 the stored code reads 0xCAAE8A80 and
    /// its leading `11` turns to direction 3, the step seen at tick 1370.
    #[test]
    fn traced_codes_decode_to_the_traced_steps() {
        let (d1, rest) = PathCode(0xACAA_A800).next(Direction::new(2));
        assert_eq!(d1, Direction::new(2));
        assert_eq!(rest, PathCode(0xB2AA_A000));
        let (d3, _) = PathCode(0xCAAE_8A80).next(Direction::new(2));
        assert_eq!(d3, Direction::new(3), "11 turns +1");
    }

    #[test]
    fn four_bit_codes_turn_by_two_and_three() {
        let p = Direction::new(0);
        assert_eq!(PathCode(0b0100 << 28).next(p).0, Direction::new(6));
        assert_eq!(PathCode(0b0101 << 28).next(p).0, Direction::new(5));
        assert_eq!(PathCode(0b0110 << 28).next(p).0, Direction::new(2));
        assert_eq!(PathCode(0b0111 << 28).next(p).0, Direction::new(3));
    }
}

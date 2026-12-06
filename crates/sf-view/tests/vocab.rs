// SPDX-License-Identifier: GPL-3.0-or-later
//! The moved vocabulary behaves as it did in `sf-game`. (The equality of the flag bits with
//! `sf-game`'s constants and the `TypeId` checks of the re-exports are in `sf-game`'s `view` tests.)
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_view::{
    day_fraction, day_fraction_between, Cell, Direction, DrawFlag, FixedTime, DAY_TICKS,
};

#[test]
fn cell_step_follows_the_direction_table() {
    let c = Cell::new(5, 5);
    let expected = [
        (6, 5),
        (6, 4),
        (5, 4),
        (4, 4),
        (4, 5),
        (4, 6),
        (5, 6),
        (6, 6),
    ];
    for (d, (x, y)) in expected.iter().enumerate() {
        assert_eq!(c.step(Direction::new(d as u8)), Some(Cell::new(*x, *y)));
    }
    assert_eq!(Cell::new(0, 0).step(Direction::new(4)), None);
    assert_eq!(Direction::new(9), Direction::new(1));
}

#[test]
fn the_day_starts_at_seven() {
    // tick 0 is 07:00: (4200 / 14400) of the day.
    assert_eq!(
        day_fraction(0, None),
        ((4_200u64 * 0xFFFF) / DAY_TICKS) as u16
    );
    assert_eq!(day_fraction(DAY_TICKS, None), day_fraction(0, None));
    let fixed = FixedTime {
        hour: 12,
        minute: 0,
    };
    assert_eq!(day_fraction(7, Some(fixed)), day_fraction(99, Some(fixed)));
    let f = day_fraction_between(0, 0.5);
    assert!((0.0..1.0).contains(&f));
}

#[test]
fn draw_flag_bits_are_distinct() {
    let mut seen = 0u32;
    for f in DrawFlag::ALL {
        assert_eq!(seen & f.bit(), 0, "{f:?} shares a bit");
        seen |= f.bit();
    }
}

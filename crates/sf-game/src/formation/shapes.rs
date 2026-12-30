// SPDX-License-Identifier: GPL-3.0-or-later
//! The slot rings of a formation (FORMATION-01-04, -05): where each member of a formation stands
//! relative to the formation's centre, for the circle, the half circle, the two rows and the
//! block. The functions are pure: they take the members in slot order and the heading rotation
//! and give back the slot of each member, in 16.16 fixed point (cells x 65536).
//!
//! src: shape builders 0x0070DAC3 (kind 1), 0x0070D6F7 (2), 0x0070E3AD (3), 0x0070E048 (4),
//! 0x0070CFD2 (5); the ring builder 0x0070AB13; the rotation 0x0070BF92 / 0x0070A5E5; the
//! fixed-point sine table at 0x00BC81F0 (91 words, `floor(sin(a) * 1000)`) [decomp].

use std::collections::BTreeSet;

/// `floor(sin(a degrees) * 1000)` for `a` in 0..=90 (the engine's table at 0x00BC81F0).
const SINE: [i16; 91] = [
    0, 17, 34, 52, 69, 87, 104, 121, 139, 156, 173, 190, 207, 224, 241, 258, 275, 292, 309, 325,
    342, 358, 374, 390, 406, 422, 438, 453, 469, 484, 499, 515, 529, 544, 559, 573, 587, 601, 615,
    629, 642, 656, 669, 681, 694, 707, 719, 731, 743, 754, 766, 777, 788, 798, 809, 819, 829, 838,
    848, 857, 866, 874, 882, 891, 898, 906, 913, 920, 927, 933, 939, 945, 951, 956, 961, 965, 970,
    974, 978, 981, 984, 987, 990, 992, 994, 996, 997, 998, 999, 999, 1000,
];

fn quarter(i: u16) -> i32 {
    i32::from(SINE.get(usize::from(i)).copied().unwrap_or(0))
}

/// The engine's sine of a whole angle in degrees, times 1000 (0x006BC510); 0 from 360 on.
pub fn sin1000(a: u16) -> i32 {
    match a {
        0..=90 => quarter(a),
        91..=180 => quarter(180 - a),
        181..=270 => -quarter(a - 180),
        271..=359 => -quarter(360 - a),
        _ => 0,
    }
}

/// The engine's cosine times 1000 (0x006BBEE0).
pub fn cos1000(a: u16) -> i32 {
    match a {
        0..=90 => quarter(90 - a),
        91..=180 => -quarter(a - 90),
        181..=270 => -quarter(270 - a),
        271..=359 => quarter(a - 270),
        _ => 0,
    }
}

/// A point turned by `a` degrees: the two products are divided one by one, truncating, as the
/// engine does (0x0070BF92, 0x0070A5E5).
pub fn rotate((x, y): (i32, i32), a: u16) -> (i32, i32) {
    let (c, s) = (cos1000(a), sin1000(a));
    (
        c.wrapping_mul(x) / 1000 + s.wrapping_mul(y.wrapping_neg()) / 1000,
        s.wrapping_mul(x) / 1000 + c.wrapping_mul(y) / 1000,
    )
}

/// The angle the compass table gives a direction while the table is set for `table` (0x00710F76
/// fills it, 0x0070EBB5 reads it): the direction `dir` seen from a formation that faces `table`,
/// `(90 + 45 (table - j)) mod 360` with `j = (dir + 2) mod 8`.
pub fn table_angle(table: u8, dir: u8) -> u16 {
    let j = (i32::from(dir & 7) + 2) % 8;
    (90 + 45 * (i32::from(table & 7) - j)).rem_euclid(360) as u16
}

/// A cell distance as 16.16 fixed point.
fn cells(n: i32) -> i32 {
    (n.wrapping_mul(200) / 100) << 16
}

/// The members still to be placed, in the engine's slot order: sorted by the unit class byte
/// (`Units.Type`), then by figure id (the set built by 0x0070A9D4, ordered by 0x0070A440).
/// `front` takes the lowest, `back` the highest.
#[derive(Clone, Debug, Default)]
pub struct Pool(BTreeSet<(u8, u16)>);

impl Pool {
    pub fn new(members: impl IntoIterator<Item = (u8, u16)>) -> Pool {
        Pool(members.into_iter().collect())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn front(&mut self) -> Option<u16> {
        let first = *self.0.iter().next()?;
        self.0.remove(&first);
        Some(first.1)
    }

    fn back(&mut self) -> Option<u16> {
        let last = *self.0.iter().next_back()?;
        self.0.remove(&last);
        Some(last.1)
    }

    /// The two class counts of the pool (0x0070C9C4): units of the melee class (class byte 51
    /// and up: most units carry 100) and units of the other class (under 51: the archers carry
    /// 40), each clamped up to 1 as the engine clamps both counts (`0x00704F50(1, n)`).
    fn counts(&self) -> (i32, i32) {
        let melee = self.0.iter().filter(|&&(t, _)| t >= 0x33).count();
        let other = self.0.iter().filter(|&&(t, _)| t < 0x33).count();
        (
            i32::try_from(melee).unwrap_or(0).max(1),
            i32::try_from(other).unwrap_or(0).max(1),
        )
    }
}

/// One member's slot.
pub type Slot = (u16, (i32, i32));

/// The turn of every first point of a ring: the heading's rotation (0x0070BF92).
pub type Heading<'a> = &'a dyn Fn((i32, i32)) -> (i32, i32);

#[derive(Clone, Copy)]
enum End {
    Front,
    Back,
}

impl Pool {
    fn take(&mut self, end: End) -> Option<u16> {
        match end {
            End::Front => self.front(),
            End::Back => self.back(),
        }
    }
}

/// A ring whose points alternate left and right of the first one: the first at `first`, then
/// angles `360 - step`, `step`, `360 - 2 step`, `2 step` ... (the circle's outer ring, the big
/// circle's rings and the half circle's).
fn alternating(
    pool: &mut Pool,
    end: End,
    first: (i32, i32),
    count: usize,
    step: i32,
    out: &mut Vec<Slot>,
) {
    if count == 0 {
        return;
    }
    if let Some(m) = pool.take(end) {
        out.push((m, first));
    }
    let (mut left, mut right) = (360i32, 0i32);
    for j in 0..count - 1 {
        let a = if j % 2 == 0 {
            left -= step;
            left
        } else {
            right += step;
            right
        };
        let a = u16::try_from(a).unwrap_or(0);
        if let Some(m) = pool.take(end) {
            out.push((m, rotate(first, a)));
        }
    }
}

/// The circle (0x0070AB13 with the arc 0..360): the first member in the middle, rings of radius
/// `2 k` cells around it. From 26 members on every ring holds `8 k` (taken from the low end of
/// the pool); below, an inner part and an outer ring (the outer one filled from the high end).
pub fn circle(pool: &mut Pool, heading: Heading<'_>) -> Vec<Slot> {
    let n = pool.len();
    let mut out = Vec::with_capacity(n);
    if n >= 26 {
        if let Some(m) = pool.front() {
            out.push((m, (0, 0)));
        }
        // The rings needed for the other n - 1: 8, 16, 24 ...
        let mut left = n as i32 - 1;
        let mut rings = 0;
        let mut k = 1;
        loop {
            left -= k * 8;
            rings += 1;
            if left < 1 {
                break;
            }
            k += 1;
        }
        let mut remaining = n as i32 - 1;
        for k in 1..=rings {
            let count = if remaining - k * 8 < 0 {
                remaining
            } else {
                k * 8
            };
            remaining -= count;
            if count <= 0 {
                continue;
            }
            let first = heading((0, cells(k)));
            alternating(
                pool,
                End::Front,
                first,
                count as usize,
                360 / count,
                &mut out,
            );
        }
        return out;
    }
    // Below 26: how many stand in the inner part.
    let n32 = n as i32;
    let (a, b) = match n32 {
        0..=4 => (0, 0),
        5..=7 => (1, 1),
        8..=12 => (n32 / 3, n32 / 3),
        13..=24 => (n32 >> 1, n32 / 3),
        _ => (0, 0),
    };
    let (melee, other) = pool.counts();
    let inner = inner_count(melee, other, a, b);
    let mut placed = 0i32;
    // The number of inner rings: 8, then 12, 16 ... members.
    let mut rings = 0;
    let mut threshold = 8;
    loop {
        rings += 1;
        if threshold >= inner - placed {
            break;
        }
        threshold += 4;
    }
    if rings > 1 || inner == 1 {
        if let Some(m) = pool.front() {
            out.push((m, (0, 0)));
        }
        placed += 1;
    }
    if inner > 1 {
        for r in 0..rings {
            let count = (inner - placed).min(r * 4 + 8);
            if count <= 0 {
                continue;
            }
            let step = 360 / count;
            let first = heading((0, cells(r + 1)));
            if let Some(m) = pool.front() {
                out.push((m, first));
            }
            let mut angle = 0i32;
            for _ in 1..count {
                angle += step;
                if let Some(m) = pool.front() {
                    out.push((m, rotate(first, u16::try_from(angle).unwrap_or(0))));
                }
            }
            placed += count;
        }
    }
    let rest = n32 - inner;
    if rest > 0 {
        let first = heading((0, cells(rings + 1)));
        alternating(pool, End::Back, first, rest as usize, 360 / rest, &mut out);
    }
    out
}

/// The members of the circle's inner part (0x0070CACB, counts from 0x0070C9C4): the average of
/// the two sizes, scaled by the count ratio of the larger class (`larger * 100 / smaller`, the
/// smaller clamped up to 1 by `0x00704F40`) and moved toward that class's size — down toward
/// `a` when the melee count is larger (never below `a`), up toward `b` when the other count is
/// larger (never above `b`); equal counts take the average. The scaling rounds by 50/100, as
/// the body's `(avg * scale + 50) / 100` reads; the engine's byte arithmetic is kept in the
/// integer form, which agrees for the small sizes a formation has.
fn inner_count(melee: i32, other: i32, a: i32, b: i32) -> i32 {
    let avg = (a + b) / 2;
    if melee == other {
        avg
    } else if other < melee {
        let scale = melee * 100 / other.max(1);
        let scaled = (avg * scale + 50) / 100;
        if avg < scaled {
            a
        } else {
            (avg - scaled).max(a)
        }
    } else {
        let scale = other * 100 / melee.max(1);
        (avg + (avg * scale + 50) / 100).min(b)
    }
}

/// The half circle (0x0070AB13 with the arc 270..90, 180 degrees in front): rings of radius
/// `2 k` with room for `2 k + 3`, the outermost filled first from the high end of the pool.
pub fn half_circle(pool: &mut Pool, heading: Heading<'_>) -> Vec<Slot> {
    let n = pool.len() as i32;
    let mut out = Vec::with_capacity(pool.len());
    // How many rings the group needs: 5, 7, 9 ...
    let mut left = n;
    let mut rings = 0;
    let mut k = 0;
    loop {
        left -= k * 2 + 5;
        rings += 1;
        if left < 1 {
            break;
        }
        k += 1;
    }
    let mut placed = 0i32;
    for k in (1..=rings).rev() {
        let room = k * 2 + 3;
        let step = 180 / (room - 1);
        let count = if n - placed < room { n - placed } else { room };
        if count <= 0 {
            continue;
        }
        let first = heading((0, cells(k)));
        alternating(pool, End::Back, first, count as usize, step, &mut out);
        placed += count;
    }
    out
}

/// Rows of `columns` members, the first row on the centre line and the next ones 2 cells behind
/// (0x0070E3AD, 0x0070CFD2): the columns of a row are 0, +2, -2, +4, -4 ... cells. The members
/// are taken from the high end of the pool.
pub fn rows(pool: &mut Pool, columns: usize, rows: usize, heading: Heading<'_>) -> Vec<Slot> {
    let n = pool.len();
    let mut out = Vec::with_capacity(n);
    let mut placed = 0usize;
    for r in 0..rows {
        let (mut left, mut right) = (0i32, 1i32);
        for j in 0..columns {
            if placed >= n {
                break;
            }
            let x = if j % 2 == 0 {
                let x = -cells(left);
                left += 1;
                x
            } else {
                let x = cells(right);
                right += 1;
                x
            };
            let y = -cells(i32::try_from(r).unwrap_or(0));
            if let Some(m) = pool.back() {
                out.push((m, heading((x, y))));
            }
            placed += 1;
        }
    }
    out
}

/// The shape of the two-row formation for `n` members: `(columns, rows)` (0x0070E3AD).
pub fn two_rows_shape(n: usize) -> (usize, usize) {
    if n < 17 {
        ((n * 50 + 50) / 100, 2)
    } else {
        (8, (n + 7) >> 3)
    }
}

/// The shape of the block for `n` members: 3, 5 or 7 columns and `n / columns` rows
/// (0x0070CFD2; the division drops the last row of a ragged block, as the code reads).
pub fn block_shape(n: usize) -> (usize, usize) {
    let columns = if n < 13 {
        3
    } else if n < 51 {
        5
    } else {
        7
    };
    (columns, n / columns)
}

/// The smoothed turning angle of a formation (0x0070BDC3): the last steps' directions, the newest
/// first, blended with weights 100, 100, 100, 86, 72 ... into one angle, seen from the table
/// heading `table`.
pub fn blended_angle(history: &[u8], table: u8) -> u16 {
    let mut acc: i32 = 0;
    let mut weights: i32 = 0;
    let mut w: u8 = 0;
    let mut wrapped = false;
    let mut count = 1u8;
    let mut i = history.len();
    while i > 1 {
        i -= 1;
        w = if count < 4 { 100 } else { w.wrapping_sub(14) };
        let mut angle = i32::from(table_angle(table, history.get(i).copied().unwrap_or(0)));
        let (hi, lo) = (acc.max(angle), acc.min(angle));
        if lo < hi - 180 {
            if lo == acc {
                acc += 360;
            } else {
                angle += 360;
            }
            wrapped = true;
        }
        let weight = i32::from(w);
        acc = (angle * weight + acc * weights) / (weight + weights);
        if wrapped && acc > 359 {
            acc -= 360;
        }
        weights += weight;
        count += 1;
    }
    u16::try_from(acc.rem_euclid(360)).unwrap_or(0)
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

    fn upright(p: (i32, i32)) -> (i32, i32) {
        p
    }

    fn pool(n: u16) -> Pool {
        Pool::new((1..=n).map(|i| (0u8, i)))
    }

    #[test]
    fn the_sine_table_is_the_floor_of_the_sine() {
        assert_eq!(sin1000(0), 0);
        assert_eq!(
            sin1000(30),
            499,
            "the engine's table holds 499 at 30 degrees"
        );
        assert_eq!(sin1000(90), 1000);
        assert_eq!(sin1000(150), 499);
        assert_eq!(sin1000(210), -499);
        assert_eq!(sin1000(330), -499);
        assert_eq!(cos1000(0), 1000);
        assert_eq!(cos1000(60), 499);
        assert_eq!(cos1000(180), -1000);
        assert_eq!(cos1000(270), 0);
        assert_eq!(cos1000(300), 499);
    }

    #[test]
    fn a_quarter_turn_takes_a_point_ahead_to_its_side() {
        // (0, 2 cells) turned by 90 degrees points along +x... as the engine's formula reads.
        let p = rotate((0, 2 << 16), 90);
        assert_eq!(p, (-(2 << 16), 0));
        assert_eq!(rotate((5, 7), 0), (5, 7));
    }

    /// FORMATION-01-05 (0x0070CACB, counts 0x0070C9C4): the inner size compares the two class
    /// counts, not their presence — equal counts give the mean of the bounds, a larger count
    /// scales the mean by `larger * 100 / smaller` toward its own bound.
    #[test]
    fn the_inner_size_compares_the_two_counts() {
        // Equal counts: the mean of 20 and 8.
        assert_eq!(inner_count(3, 3, 20, 8), 14);
        // Melee 5 against other 4: scale 125, scaled 18 over the mean 14, so the larger bound.
        assert_eq!(inner_count(5, 4, 20, 8), 20);
        // Other 5 against melee 4: the mean raised by the same 18, clamped to the smaller bound.
        assert_eq!(inner_count(4, 5, 20, 8), 8);
        // Near-equal counts (100 to 99): scale 100, scaled = the mean, so the clamp decides.
        assert_eq!(inner_count(100, 99, 20, 8), 20);
        assert_eq!(inner_count(99, 100, 20, 8), 8);
        // One class only (the other count clamped up to 1): its own bound, as before.
        assert_eq!(inner_count(5, 1, 6, 4), 6);
        assert_eq!(inner_count(1, 5, 6, 4), 4);
        // The pool counts classes (byte 51 and up is melee) and clamps an absent class to 1.
        let mixed = Pool::new([(100u8, 1u16), (100, 2), (51, 3), (40, 4)]);
        assert_eq!(mixed.counts(), (3, 1));
        // The helper pool's class byte 0 is the other class: melee clamps up to 1.
        assert_eq!(pool(2).counts(), (1, 2));
    }

    #[test]
    fn the_compass_table_gives_zero_for_the_heading_it_was_built_for() {
        for h in 0..8u8 {
            assert_eq!(table_angle(h, h), 0, "heading {h}");
        }
        // Built for heading 6 (+y), the direction 0 (+x) is 270 degrees round, 7 is 315.
        assert_eq!(table_angle(6, 0), 270);
        assert_eq!(table_angle(6, 7), 315);
        assert_eq!(table_angle(6, 4), 90);
    }

    #[test]
    fn a_steady_history_does_not_turn_the_formation() {
        assert_eq!(blended_angle(&[6; 10], 6), 0);
        assert_eq!(blended_angle(&[3; 10], 3), 0);
        // After steps to direction 0 the blend leans toward direction 0's angle.
        let mut h = vec![6u8; 10];
        h.remove(0);
        h.push(0);
        let a = blended_angle(&h, 6);
        assert!(a > 0 && a < 360, "{a}");
    }

    #[test]
    fn the_big_circle_puts_one_in_the_middle_and_eight_k_on_ring_k() {
        let mut p = pool(26);
        let slots = circle(&mut p, &upright);
        assert_eq!(slots.len(), 26);
        assert_eq!(slots[0], (1, (0, 0)));
        let radius = |s: &Slot| {
            let (x, y) = s.1;
            ((f64::from(x) * f64::from(x) + f64::from(y) * f64::from(y)).sqrt() / 65536.0).round()
                as i32
        };
        assert_eq!(slots[1..9].iter().map(radius).collect::<Vec<_>>(), [2; 8]);
        assert_eq!(slots[9..25].iter().map(radius).collect::<Vec<_>>(), [4; 16]);
        assert_eq!(radius(&slots[25]), 6, "one left for the third ring");
        // The first point of a ring is straight ahead (+y when upright).
        assert_eq!(slots[1].1, (0, 2 << 16));
    }

    #[test]
    fn a_small_circle_is_one_ring_around_the_centre() {
        let mut p = pool(4);
        let slots = circle(&mut p, &upright);
        assert_eq!(slots.len(), 4);
        // Four members: no inner part, one outer ring of radius (1 + 1) * 2 = 4 cells.
        for (_, (x, y)) in &slots {
            let r =
                (f64::from(*x) * f64::from(*x) + f64::from(*y) * f64::from(*y)).sqrt() / 65536.0;
            assert!((r - 4.0).abs() < 0.1, "{r}");
        }
        // Taken from the high end: the highest id first.
        assert_eq!(slots[0].0, 4);
        assert_eq!(slots[0].1, (0, 4 << 16));
    }

    #[test]
    fn the_archers_stand_inside_and_the_melee_units_outside() {
        // Class byte 100 (most units) and 40 (the bowmen): the lowest class takes the middle.
        let mut p = Pool::new([(100, 1), (100, 2), (100, 3), (40, 4), (40, 5), (40, 6)]);
        let slots = circle(&mut p, &upright);
        assert_eq!(slots[0], (4, (0, 0)));
        // The outer ring is spread from the high end: the highest class and id first.
        assert_eq!(slots[1].0, 3);
        let outer: Vec<u16> = slots[1..].iter().map(|s| s.0).collect();
        assert_eq!(outer, [3, 2, 1, 6, 5]);
        // Rows come from the high end: the melee units in the front row.
        let mut p = Pool::new([(100, 1), (100, 2), (100, 3), (40, 4), (40, 5), (40, 6)]);
        let (c, r) = two_rows_shape(6);
        let slots = rows(&mut p, c, r, &upright);
        let front: Vec<u16> = slots[..3].iter().map(|s| s.0).collect();
        assert_eq!(front, [3, 2, 1]);
    }

    #[test]
    fn six_members_keep_one_in_the_middle() {
        let mut p = pool(6);
        let slots = circle(&mut p, &upright);
        assert_eq!(slots.len(), 6);
        assert_eq!(
            slots[0],
            (1, (0, 0)),
            "five to seven give an inner part of one"
        );
        assert_eq!(slots[1].1, (0, 4 << 16));
    }

    #[test]
    fn the_half_circle_fills_the_outer_ring_first_and_spreads_over_180_degrees() {
        let mut p = pool(5);
        let slots = half_circle(&mut p, &upright);
        assert_eq!(slots.len(), 5);
        // Five members: one ring (radius 2) with room for five over 180 degrees.
        assert_eq!(slots[0].1, (0, 2 << 16));
        for (_, (_, y)) in &slots {
            assert!(*y >= -1000, "the arc lies in front: {y}");
        }
        let mut p = pool(13);
        let slots = half_circle(&mut p, &upright);
        assert_eq!(slots.len(), 13);
        // 13 > 5 + 7: three rings; the first (outermost) lies at radius 6.
        assert_eq!(slots[0].1, (0, 6 << 16));
    }

    #[test]
    fn rows_fill_a_row_from_the_centre_outward_and_the_next_behind() {
        let (c, r) = two_rows_shape(6);
        assert_eq!((c, r), (3, 2));
        let mut p = pool(6);
        let slots = rows(&mut p, c, r, &upright);
        let cells_of: Vec<(i32, i32)> =
            slots.iter().map(|(_, (x, y))| (x >> 16, y >> 16)).collect();
        assert_eq!(
            cells_of,
            [(0, 0), (2, 0), (-2, 0), (0, -2), (2, -2), (-2, -2)]
        );
        assert_eq!(two_rows_shape(17), (8, 3));
        assert_eq!(block_shape(7), (3, 2));
        assert_eq!(block_shape(13), (5, 2));
        assert_eq!(block_shape(60), (7, 8));
    }
}

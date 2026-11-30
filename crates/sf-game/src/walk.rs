// SPDX-License-Identifier: GPL-3.0-or-later
//! How long one walking step takes (FIG-JOB-08).
//!
//! A walking figure moves one cell, then waits a number of ticks that depends on the terrain
//! cost of both cells, whether it turned or stepped diagonally, how tired or wounded it is, its
//! walk speed and whether it runs. The fraction of a tick left over is carried into the next
//! step in 1/65536 units.

use crate::direction::Direction;

/// Everything the step-time rule reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepInput {
    /// Terrain walk cost of the cell left and the cell entered (10 on ordinary ground).
    pub cost_from: u32,
    pub cost_to: u32,
    /// The walking job's table row (`ticks << 16`; 7 << 16 for the hero's walk jobs).
    pub job_row: u32,
    pub direction: Direction,
    pub last_direction: Direction,
    pub stamina_current: i32,
    pub stamina_max: i32,
    pub stamina_percent_left: i32,
    pub life_current: i32,
    pub life_max: i32,
    /// The walk-speed block's current maximum.
    pub walk_speed: u16,
    /// The carried fraction from the previous step (record +10).
    pub carry: u16,
    /// The formation's walk-speed modifier (signed byte, record +517; 0 for a lone figure).
    pub formation_modifier: i8,
    /// The job runs (`RUN_MODE`).
    pub running: bool,
    /// Figure flag 0x200000 (halves the step; never seen set in a trace).
    pub half_time: bool,
}

/// The result: the countdown until the next step and the fractions to keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepTiming {
    pub ticks: u16,
    /// The carry for the next step (record +10).
    pub carry: u16,
    /// The animation's own fraction (record +14).
    pub anim_carry: u16,
}

/// The engine's step-time rule. All arithmetic is 32-bit unsigned with truncating division, as in
/// the original; overflow wraps where the original's would.
pub fn step_timing(input: &StepInput) -> StepTiming {
    let mut base = (input.cost_from.wrapping_add(input.cost_to).wrapping_mul(10) / 2)
        .wrapping_mul(input.job_row)
        / 100;

    let turn = i32::from(input.direction.index()) - i32::from(input.last_direction.index());
    if matches!(turn.abs(), 1 | 7) {
        base = base.wrapping_mul(115) / 100;
    } else if input.direction.is_diagonal() {
        base = base.wrapping_mul(141) / 100;
    }
    if input.stamina_current * 3 < input.stamina_max {
        base = base.wrapping_mul(110) / 100;
    }
    if input.life_current * 2 < input.life_max {
        base = base.wrapping_mul(110) / 100;
    }
    base = base.wrapping_mul(100) / u32::from(input.walk_speed.max(1));

    let anim_carry = (base & 0xFFFF) as u16;
    base = base.wrapping_add(u32::from(input.carry));
    let formation = (100 - i32::from(input.formation_modifier)) as u32;
    base = formation.wrapping_mul(base) / 100;
    base = base.wrapping_mul(120) / 100;
    if input.running && input.stamina_percent_left > 25 {
        base >>= 1;
    }

    let carry = (base & 0xFFFF) as u16;
    let mut ticks = ((base >> 16) as u16).max(1);
    if input.half_time {
        ticks = (ticks >> 1).max(1);
    }
    StepTiming {
        ticks,
        carry,
        anim_carry,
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

    fn hero_step(carry: u16, dir: u8, last: u8) -> StepTiming {
        step_timing(&StepInput {
            cost_from: 10,
            cost_to: 10,
            job_row: 7 << 16,
            direction: Direction::new(dir),
            last_direction: Direction::new(last),
            stamina_current: 25,
            stamina_max: 25,
            stamina_percent_left: 100,
            life_current: 25,
            life_max: 25,
            walk_speed: 100,
            carry,
            formation_modifier: 0,
            running: true,
            half_time: false,
        })
    }

    /// FIG-JOB-08's T-000 vectors: (carry in, dir, last dir) -> ticks, carry out, anim carry.
    #[test]
    fn the_traced_hero_steps_are_reproduced() {
        let cases = [
            ((0, 2, 2), (4, 13107, 0)),
            ((13107, 2, 2), (4, 20971, 0)),
            ((13107, 3, 2), (4, 62258, 3276)),
            ((54394, 1, 1), (6, 27524, 57016)),
            ((62258, 2, 3), (5, 26213, 3276)),
        ];
        for ((carry, dir, last), (ticks, out, anim)) in cases {
            let t = hero_step(carry, dir, last);
            assert_eq!(
                (t.ticks, t.carry, t.anim_carry),
                (ticks, out, anim),
                "carry {carry}, dir {dir}, last {last}"
            );
        }
    }

    #[test]
    fn walking_without_running_takes_twice_as_long() {
        let mut input = StepInput {
            cost_from: 10,
            cost_to: 10,
            job_row: 7 << 16,
            direction: Direction::new(0),
            last_direction: Direction::new(0),
            stamina_current: 10,
            stamina_max: 10,
            stamina_percent_left: 100,
            life_current: 10,
            life_max: 10,
            walk_speed: 100,
            carry: 0,
            formation_modifier: 0,
            running: false,
            half_time: false,
        };
        assert_eq!(step_timing(&input).ticks, 8, "1.2 * 7 = 8.4");
        input.running = true;
        input.stamina_percent_left = 25;
        assert_eq!(step_timing(&input).ticks, 8, "too tired to run at 25 %");
    }
}

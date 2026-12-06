// SPDX-License-Identifier: GPL-3.0-or-later
//! The fixed-step clock: the world advances in 100 ms ticks ([`sf2_game::TICK_MS`]) and the frame
//! interpolates between the last two. A scripted run fixes the ticks per presented frame through
//! [`sf_render::frame_tick_budget`], as the first game's harness does.

use std::time::Duration;

use sf2_game::TICK_MS;

/// The most ticks one frame runs: a long stall drops the rest of the backlog.
pub const MAX_TICKS_PER_FRAME: u32 = 5;

/// The accumulator.
#[derive(Debug, Clone, Default)]
pub struct FixedStep {
    acc: Duration,
}

/// One tick.
#[must_use]
pub fn tick_length() -> Duration {
    Duration::from_millis(u64::from(TICK_MS))
}

impl FixedStep {
    /// An empty accumulator.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How many ticks this frame runs. A fixed tick budget (`> 0`) replaces the wall clock and
    /// leaves nothing to interpolate; else `elapsed` real time is added.
    pub fn advance(&mut self, elapsed: Duration, budget: u32) -> u32 {
        if budget > 0 {
            self.acc = Duration::ZERO;
            return budget;
        }
        let tick = tick_length();
        self.acc += elapsed.min(tick * MAX_TICKS_PER_FRAME);
        let mut due = 0;
        while self.acc >= tick && due < MAX_TICKS_PER_FRAME {
            self.acc -= tick;
            due += 1;
        }
        if due >= MAX_TICKS_PER_FRAME {
            self.acc = Duration::ZERO;
        }
        due
    }

    /// Drop the time collected so far (a pause, a loaded world).
    pub fn reset(&mut self) {
        self.acc = Duration::ZERO;
    }

    /// How far into the next tick the frame is, `0..=1`.
    #[must_use]
    pub fn alpha(&self) -> f32 {
        (self.acc.as_secs_f32() / tick_length().as_secs_f32()).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_time_collects_into_whole_ticks() {
        let mut clock = FixedStep::new();
        assert_eq!(clock.advance(Duration::from_millis(60), 0), 0);
        assert!((clock.alpha() - 0.6).abs() < 1e-3);
        assert_eq!(clock.advance(Duration::from_millis(60), 0), 1);
        assert!((clock.alpha() - 0.2).abs() < 1e-3);
        assert_eq!(clock.advance(Duration::from_millis(280), 0), 3);
        clock.reset();
        assert!(clock.alpha().abs() < 1e-6);
    }

    #[test]
    fn a_long_stall_is_capped_and_its_backlog_dropped() {
        let mut clock = FixedStep::new();
        assert_eq!(
            clock.advance(Duration::from_secs(30), 0),
            MAX_TICKS_PER_FRAME
        );
        assert!(clock.alpha().abs() < 1e-6);
    }

    #[test]
    fn a_fixed_budget_ignores_the_wall_clock() {
        let mut clock = FixedStep::new();
        clock.advance(Duration::from_millis(90), 0);
        assert_eq!(clock.advance(Duration::from_secs(5), 1), 1);
        assert!(clock.alpha().abs() < 1e-6);
        assert_eq!(clock.advance(Duration::ZERO, 3), 3);
    }
}

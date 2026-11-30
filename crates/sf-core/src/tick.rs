// SPDX-License-Identifier: GPL-3.0-or-later
//! Fixed-step time for the deterministic core.
//!
//! The simulator never reads the wall clock. Time advances by [`TickClock::step`] only, so
//! a replay (seed + input log) reproduces every hash, on every platform. The renderer and
//! audio consume *their own* clocks and observe the sim through queues
//! (`docs/ARCHITECTURE.md` §4).

use std::time::Duration;

/// One simulation tick.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Tick(pub u64);

impl Tick {
    pub fn as_u64(self) -> u64 {
        self.0
    }
}

/// Tick rate in ticks-per-second. The observed engine quantises ~25 ms
/// (`docs/PARITY.md` G-suite notes; the exact original rate is an open question tracked in
/// the rewrite residual list), so the clock is explicit and configurable rather than assumed.
#[derive(Clone, Copy, Debug)]
pub struct TicksPerSecond(pub u32);

impl Default for TicksPerSecond {
    fn default() -> Self {
        TicksPerSecond(40) // 25 ms; configurable, never implicit in logic
    }
}

impl TicksPerSecond {
    pub fn tick_duration(&self) -> Duration {
        let nanos_per_sec = 1_000_000_000u64;
        let per_tick = nanos_per_sec / u64::from(self.0.max(1));
        Duration::from_nanos(per_tick)
    }
}

/// A monotonic tick counter advanced only by explicit `step` calls.
#[derive(Clone, Debug)]
pub struct TickClock {
    tps: TicksPerSecond,
    tick: Tick,
}

impl TickClock {
    pub fn new(tps: TicksPerSecond) -> Self {
        Self { tps, tick: Tick(0) }
    }

    pub fn now(&self) -> Tick {
        self.tick
    }

    /// Advance exactly one tick and return it.
    pub fn step(&mut self) -> Tick {
        self.tick.0 = self.tick.0.saturating_add(1);
        self.tick
    }

    pub fn ticks_per_second(&self) -> TicksPerSecond {
        self.tps
    }
}

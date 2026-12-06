// SPDX-License-Identifier: GPL-3.0-or-later
//! The world's time of day (`SF2-AUDIO-ATMO-DAY`).
//!
//! SpellForce 2 keeps one counter and derives everything from it: the engine's day fraction is
//! `(counter + 6000) / 14400`, a value below 0.25 meaning before 06:00 and 0.4167 meaning 10:00
//! (`src: 0x007EF530 [decomp]`; `src: 0x0073D780 [decomp]` is the reader the ambience plugin calls).
//! The counter therefore runs `0 … 14400` for one day and starts a new game at 0, i.e. at 10:00.
//!
//! Two things are **not** read and stay open: what advances the counter (its unit; see
//! `SF2-AUDIO-ATMO-DAY` in `docs/spec/SF2-AUDIO.md`) and whether the engine wraps the stored
//! counter or only the derived fraction. [`DayTime`] wraps the counter, which gives the same
//! fraction either way, and counts **one unit per 100 ms tick** - the simulation's own tick - which
//! is the stated stand-in: a day then lasts 24 minutes. A trace of the original's counter writer
//! settles both without touching this type.
//!
//! The **world owns the one clock** (`SF2-WORLD-DAYTIME`): [`crate::World::day_time`] reads it,
//! `World::step` advances it one unit, and it is part of `state_hash` and of the save. The app
//! reads the world's clock instead of keeping its own, so two runs of the same scenario see the
//! same hour and a save resumes at the hour it was written.

/// Counter units one day lasts: `src: 0x007EF530 [decomp]`.
pub const UNITS_PER_DAY: f32 = 14_400.0;

/// What the fraction adds to the counter: `src: 0x007EF530 [decomp]`.
pub const COUNTER_OFFSET: f32 = 6_000.0;

/// Counter units one 100 ms simulation tick adds: **a stated stand-in** (the counter's unit is
/// open, `SF2-AUDIO-ATMO-DAY`). One unit per tick makes a day 24 minutes.
pub const UNITS_PER_TICK: f32 = 1.0;

/// The world's time of day: the engine's counter, in its own units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DayTime {
    counter: f32,
}

impl DayTime {
    /// The time at a counter value, wrapped into `0 … 14400`. A value that is not finite is 0.
    #[must_use]
    pub fn from_counter(counter: f32) -> Self {
        Self {
            counter: if counter.is_finite() {
                counter.rem_euclid(UNITS_PER_DAY)
            } else {
                0.0
            },
        }
    }

    /// The time at an hour of the day, `0.0 … 24.0` (`10.0` is a new game's start).
    ///
    /// A helper for a script, a test or a scenario that wants a stated hour; the engine never
    /// converts an hour back into the counter.
    #[must_use]
    pub fn at_hour(hour: f32) -> Self {
        let hours = if hour.is_finite() {
            hour.rem_euclid(24.0)
        } else {
            0.0
        };
        Self::from_counter(hours / 24.0 * UNITS_PER_DAY - COUNTER_OFFSET)
    }

    /// A new game's time: counter 0, i.e. `day_fraction` 0.4167, 10:00.
    #[must_use]
    pub const fn start() -> Self {
        Self { counter: 0.0 }
    }

    /// The counter's own value, `0 … 14400`.
    #[must_use]
    pub fn counter(self) -> f32 {
        self.counter
    }

    /// The day fraction the engine reads: `((counter + 6000) / 14400)` wrapped to `0 … 1`
    /// (`src: 0x007EF530 [decomp]`). 0.0 is midnight, 0.5 noon.
    #[must_use]
    pub fn day_fraction(self) -> f32 {
        ((self.counter + COUNTER_OFFSET) / UNITS_PER_DAY).rem_euclid(1.0)
    }

    /// The fraction as an hour of the day, `0.0 … 24.0`.
    #[must_use]
    pub fn hour(self) -> f32 {
        self.day_fraction() * 24.0
    }

    /// Move the counter on by `ticks` 100 ms simulation ticks (see [`UNITS_PER_TICK`]).
    pub fn advance_ticks(&mut self, ticks: u64) {
        let units = ticks as f32 * UNITS_PER_TICK;
        if units.is_finite() && units > 0.0 {
            *self = Self::from_counter(self.counter + units);
        }
    }

    /// Move the counter on by a number of its own units.
    pub fn advance(&mut self, units: f32) {
        *self = Self::from_counter(self.counter + units);
    }

    /// `TimeIsBetween{StartHour, EndHour}` (`CScriptConditionIsDaytimeBetween`, Evaluate
    /// `0x00A12AC0 [decomp]`): the hour lies strictly inside the window, `start < hour < end`.
    ///
    /// The engine compares the hour against both ends with the strict float compares (`FCOM`/
    /// `FCOMP` on `hour x 24`): at exactly `start` or exactly `end` the answer is false, and the
    /// window does not wrap - every shipped `TimeIsBetween` passes `start < end`
    /// (`gromp.lua` 20..20.15, `marketchest01.lua` 6..20, `lantern_sammelscript01.lua` 6..18).
    #[must_use]
    pub fn is_between(self, start: f32, end: f32) -> bool {
        let hour = self.hour();
        start < hour && hour < end
    }
}

impl Default for DayTime {
    fn default() -> Self {
        Self::start()
    }
}

// The save format's encoding (`SF2-SAVE-CODEC`): the counter is a float, saved bit-exact.
crate::codec::codec_struct!(DayTime { counter });

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    /// A counter of 0 is the engine's 10:00: that is what the 6000 offset means, and it is why a
    /// new game opens in daylight.
    #[test]
    fn a_new_game_starts_at_ten() {
        let start = DayTime::start();
        assert!(close(start.day_fraction(), 0.416_666_7));
        assert!(close(start.hour(), 10.0));
    }

    /// The fraction the two engine readers see at the three hours the music and ambience gates name.
    #[test]
    fn the_fraction_at_six_seven_and_twenty_one() {
        for (hour, fraction) in [
            (6.0, 0.25),
            (7.0, 0.291_666_67),
            (21.0, 0.875),
            (0.0, 0.0),
            (12.0, 0.5),
        ] {
            let at = DayTime::at_hour(hour);
            assert!(
                close(at.day_fraction(), fraction),
                "{hour}:00 is {fraction}, got {}",
                at.day_fraction()
            );
            assert!(close(at.hour(), hour), "hour round-trip {hour}");
        }
    }

    /// The counter is one day long: 14,400 units brings the fraction back to where it started.
    #[test]
    fn one_day_wraps_the_counter() {
        let start = DayTime::start();
        let day = DayTime::from_counter(UNITS_PER_DAY);
        assert_eq!(day, start);
        let mut wrapped = DayTime::start();
        wrapped.advance(UNITS_PER_DAY + 3_600.0);
        let mut one_hour = DayTime::start();
        one_hour.advance(3_600.0);
        assert!(
            close(wrapped.counter(), one_hour.counter()),
            "wrap by a day"
        );
        assert!(close(wrapped.day_fraction(), one_hour.day_fraction()));
        let mut at = start;
        for _ in 0..20_000 {
            at.advance_ticks(1);
            assert!(at.counter() >= 0.0 && at.counter() < UNITS_PER_DAY);
        }
    }

    #[test]
    fn a_whole_day_of_ticks_returns_to_the_start() {
        let mut at = DayTime::start();
        let ticks = (UNITS_PER_DAY / UNITS_PER_TICK) as u64;
        for _ in 0..ticks {
            at.advance_ticks(1);
        }
        assert!(close(at.counter(), 0.0), "counter {}", at.counter());
        assert!(close(at.day_fraction(), 0.416_666_7));
    }

    #[test]
    fn garbage_time_is_zero_not_nan() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let at = DayTime::from_counter(bad);
            assert_eq!(at.counter(), 0.0);
            assert!(at.day_fraction().is_finite());
        }
        // An hour that is not a number is midnight (`rem_euclid` on 0), not a NaN fraction.
        let at = DayTime::at_hour(f32::NAN);
        assert!(at.day_fraction().is_finite());
        assert!(at.hour().abs() < 1e-4, "midnight, got {}", at.hour());
    }

    /// `TimeIsBetween` is `start < hour < end`, strict at both ends (`src: 0x00A12AC0`).
    #[test]
    fn a_window_is_strict_at_both_ends() {
        let six = DayTime::at_hour(6.0);
        assert!(!six.is_between(6.0, 20.0), "6:00 is not inside 6..20");
        let ten = DayTime::at_hour(10.0);
        assert!(ten.is_between(6.0, 20.0));
        let twenty = DayTime::at_hour(20.0);
        assert!(!twenty.is_between(6.0, 20.0), "20:00 is not inside 6..20");
        // A window that does not wrap is the only shape the shipped scripts use; a start above
        // the end matches nothing at all.
        assert!(!ten.is_between(20.0, 6.0));
    }

    /// The clock round-trips through the save encoding bit-exact, so a save resumes at its hour.
    #[test]
    fn the_clock_round_trips() {
        let mut at = DayTime::start();
        at.advance(7_321.5);
        let mut writer = crate::codec::Writer::new();
        writer.put(&at);
        let bytes = writer.finish();
        let mut reader = crate::codec::Reader::new(&bytes);
        assert_eq!(reader.get::<DayTime>().unwrap(), at);
    }
}

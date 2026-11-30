// SPDX-License-Identifier: GPL-3.0-or-later
//! The game's time of day (SCRIPT-01-T3).
//!
//! The engine derives the hour from the world tick (0x006ACBD0, on the clock block of CORE-01-05):
//! a game day is 14,400 ticks (24 real minutes at 10 Hz) and tick 0 is 07:00 (offset 4,200
//! ticks). The day is a 16-bit fraction, `((tick + 4200) mod 14400) * 65535 / 14400`. While the
//! block's hour/minute bytes (+0x18/+0x19) hold a fixed time other than 0xFF, the clock stands
//! at that time instead: `(minute + hour * 60) * 655350 / 14400` (never set in single player;
//! the bytes are not saved).
//!
//! `TimeOfDay` (0x008E43D0) turns the fraction into seconds of the day, `fraction / 65536 *
//! 86400`, and holds for `start <= now < start + frame` (a negative frame wraps:
//! `now >= start || now < start + frame`).

/// Ticks in one game day.
pub const DAY_TICKS: u64 = 14_400;

/// The tick offset of tick 0: 07:00.
pub const DAY_OFFSET: u64 = 4_200;

/// Seconds in a day, the unit of `TimeOfDay`'s start and frame.
pub const DAY_SECONDS: f32 = 86_400.0;

/// A fixed hour and minute that stops the clock (the engine's +0x18/+0x19, 0xFF = running).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedTime {
    pub hour: u8,
    pub minute: u8,
}

/// The day as a 16-bit fraction (0 = midnight).
pub fn day_fraction(tick: u64, fixed: Option<FixedTime>) -> u16 {
    let raw = match fixed {
        Some(t) => (u64::from(t.minute) + u64::from(t.hour) * 60) * 0x9_FFF6,
        None => ((tick + DAY_OFFSET) % DAY_TICKS) * 0xFFFF,
    };
    ((raw / DAY_TICKS) & 0xFFFF) as u16
}

/// The day as a fraction `0..1` between two ticks, for the drawn picture alone (ours,
/// RENDER-01-71): `alpha` is how far the frame stands into the next tick. The sim reads
/// [`day_fraction`].
pub fn day_fraction_between(tick: u64, alpha: f32) -> f32 {
    let into = ((tick + DAY_OFFSET) % DAY_TICKS) as f64 + f64::from(alpha.clamp(0.0, 1.0));
    ((into / DAY_TICKS as f64).fract()) as f32
}

/// Seconds since midnight, as `TimeOfDay` compares them.
pub fn seconds_of_day(tick: u64, fixed: Option<FixedTime>) -> f32 {
    f32::from(day_fraction(tick, fixed)) * (1.0 / 65_536.0) * DAY_SECONDS
}

/// The day fraction the light starts rising at, and its mirror where dusk ends (0x006ACC30's
/// `DAT_00d48d00`): half of the config word 0x3D70 (`0x00533790`), i.e. 02:53.
pub const LIGHT_START: u16 = 0x1EB8;
/// The day fraction full day begins, and its mirror where it ends (0x006ACC30's `DAT_00d48d14`):
/// half of `0x10000 - 0x9999` (`0x005337C0`), i.e. 04:48 to 19:12.
pub const FULL_DAY: u16 = 0x3333;
/// The length of the dawn and dusk ramps, as a day fraction (0x006ACC30's `DAT_00d48d18`): half
/// of `0x10000 - 0x9999 - 0x3D70` (`0x00533770`), i.e. 1 h 55 min.
pub const LIGHT_RAMP: u16 = 0x147B;

/// The light the battle AI sees by (0x006ACC30): 0 at night, a linear ramp over [`LIGHT_RAMP`]
/// after [`LIGHT_START`] (and the mirror ramp at dusk), 256 in between. The thresholds are the
/// engine's own data words (0xCFC164 = 0x9999, 0xCFC168 = 0x3D70, combined by the config
/// section's init table at 0xB8C13C; WORLD-01-01).
pub fn daylight(tick: u64, fixed: Option<FixedTime>) -> u16 {
    let f = u32::from(day_fraction(tick, fixed));
    let full = u32::from(FULL_DAY);
    let start = u32::from(LIGHT_START);
    let ramp = u32::from(LIGHT_RAMP).max(1);
    if full <= f && f <= 0x1_0000 - full {
        return 256;
    }
    if start < f && f < 0x1_0000 - start {
        let into = if f < 0x8000 {
            f - start
        } else {
            0x1_0000 - start - f
        };
        // The engine divides into * 0x10000 by the ramp and takes the result >> 8.
        ((into * 0x1_0000 / ramp) >> 8) as u16
    } else {
        0
    }
}

/// The `TimeOfDay` window test: `start` and `frame` in seconds.
pub fn in_window(now: f32, start: f32, frame: f32) -> bool {
    if frame >= 0.0 {
        start <= now && now < start + frame
    } else {
        start <= now || now < start + frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_is_full_by_day_none_at_night_and_ramps_at_dusk() {
        let at = |hour: f32| daylight(((hour - 7.0).rem_euclid(24.0) * 600.0) as u64, None);
        assert_eq!(at(7.0), 256);
        assert_eq!(at(18.5), 256);
        assert_eq!(at(23.0), 0);
        assert_eq!(at(2.0), 0);
        let dusk = at(20.0);
        assert!(dusk > 0 && dusk < 256, "{dusk}");
        assert!(at(20.5) < dusk);
    }

    /// The engine's own thresholds (WORLD-01-01): full day 04:48-19:12, ramps of 1 h 55 min on
    /// both sides, night from 21:07 to 02:53. 0x3333/0x10000 of a day is 4.8 h past midnight.
    #[test]
    fn the_light_switches_at_the_engine_s_thresholds() {
        let at = |hour: f32, minute: f32| {
            daylight(
                (((hour - 7.0) + minute / 60.0).rem_euclid(24.0) * 600.0) as u64,
                None,
            )
        };
        // Night before dawn, dawn ramp, full day from 04:48 (0x3333).
        assert_eq!(at(2.0, 0.0), 0);
        assert_eq!(at(3.0, 0.0), 15);
        assert_eq!(at(4.0, 0.0), 149);
        assert_eq!(at(5.0, 0.0), 256);
        assert_eq!(at(12.0, 0.0), 256);
        assert_eq!(at(19.0, 0.0), 256); // full until 0xCCCD = 19:12
        assert_eq!(at(19.5, 0.0), 216);
        assert_eq!(at(21.5, 0.0), 0); // 0xE148 = 21:07:07
                                      // The ramp value itself: 20:18 sees light 109 (T-001's aggro gains, FIG-JOB-T5).
        assert_eq!(at(20.0, 18.0), 109);
        assert_eq!(at(20.0, 44.0), 51);
        assert_eq!(at(21.0, 0.0), 16);
    }

    #[test]
    fn tick_0_is_seven_and_a_day_is_14400_ticks() {
        let h = |t| seconds_of_day(t, None) / 3600.0;
        assert!((h(0) - 7.0).abs() < 0.01);
        assert!((h(DAY_TICKS) - 7.0).abs() < 0.01);
        // 12 hours later
        assert!((h(7_200) - 19.0).abs() < 0.01);
        // midnight
        assert_eq!(day_fraction(DAY_TICKS - DAY_OFFSET, None), 0);
    }

    #[test]
    fn the_drawn_day_runs_between_the_ticks() {
        let tick = 1_000;
        let at = |alpha| day_fraction_between(tick, alpha);
        // The tick's own fraction at its start (the sim's, to its 16 bits), the next at its end.
        let sim = f32::from(day_fraction(tick, None)) / 65_536.0;
        assert!((at(0.0) - sim).abs() < 2.0 / 65_536.0, "{} {sim}", at(0.0));
        assert!((at(1.0) - day_fraction_between(tick + 1, 0.0)).abs() < 1e-6);
        assert!(at(0.0) < at(0.5) && at(0.5) < at(1.0));
        // Midnight wraps to 0.
        assert!(day_fraction_between(DAY_TICKS - DAY_OFFSET, 0.0) < 1e-6);
    }

    #[test]
    fn a_fixed_time_stops_the_clock() {
        let noon = Some(FixedTime {
            hour: 12,
            minute: 0,
        });
        assert_eq!(day_fraction(0, noon), day_fraction(5_000, noon));
        assert!((seconds_of_day(0, noon) / 3600.0 - 12.0).abs() < 0.01);
    }

    #[test]
    fn the_window_is_half_open_and_wraps_when_negative() {
        assert!(in_window(18_000.0, 18_000.0, 900.0));
        assert!(!in_window(18_900.0, 18_000.0, 900.0));
        assert!(in_window(100.0, 86_000.0, -86_000.0 + 200.0));
    }
}

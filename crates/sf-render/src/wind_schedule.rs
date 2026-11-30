// SPDX-License-Identifier: GPL-3.0-or-later
//! The wind's own weather (RENDER-04 §12, ours): a seeded schedule of low wind, moderate
//! windows and short gusts on top of the weather kind's wind row.
//!
//! **What the original does.** The engine carries no ground-wind rule of its own: the one wind
//! it knows is the cloud layer's triple, `WeatherCloudLayer("sky_layer_cirrus.msh", 1.2, 0.25,
//! 0.2)` (0x00879390, `script/ConWeatherInit.lua`), and every weather record ships a constant
//! one — no row in `Weather0..7.lua` names a gust, a lull or a timer for the air. The weather
//! setter (0x00879330, the tolua `CDrwAtmosphere:WeatherActivate`) changes the kind and, on the
//! roll case, re-arms the random-event deadline (0x006AD570); the atmosphere's update
//! (0x008791B0) only blends the two kinds' records over 300 ticks. So the original's air is
//! *constant* between weather changes, and the owner's "mostly low wind, smaller windows of
//! moderate wind, occasional short gusts" has no engine rule to reproduce. The model below is
//! therefore **ours**: a deterministic, seeded schedule, marked as ours in the spec.
//!
//! **The model.** Three layers:
//!
//! * the **base** — the weather kind's own wind speed (RENDER-03-02's `wind` row, the storm
//!   front included, the scenario/dev override over it). A clear day is the data's 6 u/s;
//! * the **drift** — a slow, seeded walk of the speed between [`DRIFT_LOW`] and [`DRIFT_HIGH`]
//!   times the base, on a [`DRIFT_PERIOD`] window. Most of the time it sits low (the curve is
//!   biased down: `u^2`, so the low end holds about two thirds of a window); now and then it
//!   rises into a moderate window — the owner's "smaller time windows of moderate wind";
//! * the **gusts** — short, seeded bursts ([`GUST_LIFE`] 3..7 s) every [`GUST_GAP`] 25..70 s,
//!   each a smooth rise and fall peaking at [`GUST_PEAK`] times the base. A gust is a gust:
//!   it also lifts the gustiness (the foliage's field mixes it in), so a crest crosses the
//!   grove rather than the whole world swelling at once.
//!
//! The schedule is a pure function of the sim second and the map's seed: [`WindSchedule::at`]
//! reads the same value everywhere, a replay replays it, and a capture at a pinned clock shows
//! one moment. It never reads the wall clock and never draws from a shared RNG.
//!
//! The schedule lives on the render side (it changes nothing in the sim: RENDER-03-19's
//! scheduler is the only weather the sim owns, and no sim rule reads the wind).

use crate::environment::Wind;

/// How long one drift window lasts, sim seconds (ours).
pub const DRIFT_PERIOD: f32 = 95.0;
/// The low end of the drift, as a share of the kind's own wind speed (ours).
pub const DRIFT_LOW: f32 = 0.45;
/// The high end of the drift — a moderate window, as a share of the kind's speed (ours).
pub const DRIFT_HIGH: f32 = 1.35;
/// The share of a drift window the low end holds (the curve's bias: `u^2`).
pub const DRIFT_BIAS: f32 = 2.0;
/// A gust's life, sim seconds: shortest, longest (ours).
pub const GUST_LIFE: [f32; 2] = [3.0, 7.0];
/// The gap between two gusts' starts, sim seconds: shortest, longest (ours).
pub const GUST_GAP: [f32; 2] = [25.0, 70.0];
/// A gust's peak, as a share of the kind's speed above the drift (ours).
pub const GUST_PEAK: f32 = 0.85;
/// How much a gust lifts the gustiness (ours).
pub const GUST_GUSTINESS: f32 = 0.35;
/// The schedule's own salt (any fixed u32; it only spreads the seed).
const SALT: u32 = 0x9E37_79B9;

/// A review's pin of the map's schedule (RENDER-04 §12, a scenario's `wind_schedule` step): the
/// drift's share and the gust's share, so a demo holds one state for the eye. `None` (the
/// default, and every run's start) lets the map's own seeded schedule run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScheduleOverride {
    /// The drift's share of the kind's wind (`DRIFT_LOW..DRIFT_HIGH` in the map's own walk).
    pub drift: f32,
    /// The gust's share, `0..=1` (0: no gust at all).
    pub gust: f32,
}

static OVERRIDE: std::sync::Mutex<Option<ScheduleOverride>> = std::sync::Mutex::new(None);

/// Pin the schedule for a review scenario (a `wind_schedule` step).
pub fn set_override(pin: Option<ScheduleOverride>) {
    if let Ok(mut slot) = OVERRIDE.lock() {
        *slot = pin.filter(|p| p.drift.is_finite() && p.gust.is_finite());
    }
}

/// The pinned schedule, if a scenario set one.
pub fn override_schedule() -> Option<ScheduleOverride> {
    OVERRIDE.lock().ok().and_then(|slot| *slot)
}

/// A hash mixer (a xorshift-multiply round set), `0..=1` out for a seed and a salt.
fn unit(seed: u32, salt: u32) -> f32 {
    let mut x = seed ^ SALT.wrapping_mul(salt.wrapping_add(1));
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x >> 8) as f32 / 16_777_216.0
}

/// The smooth interpolation weight `f f (3 - 2 f)`.
fn smooth(f: f32) -> f32 {
    let f = f.clamp(0.0, 1.0);
    f * f * (3.0 - 2.0 * f)
}

/// One moment of the schedule: the speed's share of the kind's wind and the gustiness lift.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Air {
    /// The speed's factor over the kind's own (the drift), `DRIFT_LOW..DRIFT_HIGH`.
    pub drift: f32,
    /// The gust's own share above the drift, `0..=1` at the peak (`0` between gusts).
    pub gust: f32,
    /// How much the gust lifts the gustiness, `0..=GUST_GUSTINESS`.
    pub gustiness: f32,
}

impl Air {
    /// The wind the schedule makes of a base wind at this moment: the direction is the kind's,
    /// the speed is the base's times the drift and the gust.
    pub fn apply(self, base: Wind) -> Wind {
        Wind {
            direction: base.direction,
            speed: base.speed.max(0.0) * self.drift * (1.0 + GUST_PEAK * self.gust),
        }
    }
}

/// The map's wind schedule (ours, RENDER-04 §12): seeded per map, read by the sim second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindSchedule {
    seed: u32,
}

impl WindSchedule {
    /// The schedule of a map.
    pub fn new(seed: u32) -> Self {
        WindSchedule {
            seed: seed ^ 0x51A3_7C2D,
        }
    }

    /// The drift at `now` (sim seconds): a smooth walk of one [`DRIFT_PERIOD`] window, biased
    /// to the low end (`u^2`).
    pub fn drift(&self, now: f32) -> f32 {
        let t = now.max(0.0) / DRIFT_PERIOD;
        let index = t.floor();
        let f = smooth(t - index);
        let at = |k: f32| -> f32 {
            let u = unit(self.seed, k as u32);
            DRIFT_LOW + (DRIFT_HIGH - DRIFT_LOW) * u.powf(DRIFT_BIAS)
        };
        let a = at(index);
        let b = at(index + 1.0);
        a + (b - a) * f
    }

    /// The gust at `now`: the burst whose start is the latest before `now`, if it is still
    /// alive, as its envelope `0..=1` (a rise over the first third, a fall over the rest).
    pub fn gust(&self, now: f32) -> f32 {
        let now = now.max(0.0);
        // The gusts are laid out one after another from the map's seed: each start is the
        // previous end plus a gap, so the sequence is a pure function of the index.
        let mut start = unit(self.seed, 0x51) * GUST_GAP[0];
        let mut index = 0u32;
        // A bound keeps a huge clock from looping forever (one gust a minute at most: 2000
        // gusts cover a day and a half; past it the schedule repeats its own pattern).
        while index < 4096 {
            let life =
                GUST_LIFE[0] + (GUST_LIFE[1] - GUST_LIFE[0]) * unit(self.seed, index * 3 + 1);
            if now < start {
                return 0.0;
            }
            if now < start + life {
                let age = (now - start) / life;
                // The rise over the first third, the fall over the rest: smooth at both ends.
                return if age < 0.33 {
                    smooth(age / 0.33)
                } else {
                    smooth((1.0 - age) / 0.67)
                };
            }
            let gap = GUST_GAP[0] + (GUST_GAP[1] - GUST_GAP[0]) * unit(self.seed, index * 3 + 2);
            start += life + gap;
            index += 1;
        }
        0.0
    }

    /// The air at `now`: the drift, the gust and the gustiness lift. A review's pin
    /// ([`override_schedule`]) holds one state instead of the map's own walk.
    pub fn at(&self, now: f32) -> Air {
        if let Some(pin) = override_schedule() {
            let gust = pin.gust.clamp(0.0, 1.0);
            return Air {
                drift: pin.drift.clamp(0.0, 3.0),
                gust,
                gustiness: GUST_GUSTINESS * gust,
            };
        }
        let gust = self.gust(now);
        Air {
            drift: self.drift(now),
            gust,
            gustiness: GUST_GUSTINESS * gust,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    const BASE: Wind = Wind {
        direction: [0.0, 1.0],
        speed: 6.0,
    };

    /// The schedule is a pure function of the seed and the second: two readers agree, and a
    /// different map walks its own air.
    #[test]
    fn the_schedule_replays_by_seed() {
        set_override(None);
        let a = WindSchedule::new(77);
        let b = WindSchedule::new(77);
        let c = WindSchedule::new(78);
        let mut differs = false;
        for step in 0..600 {
            let now = step as f32 * 0.7;
            assert_eq!(a.at(now), b.at(now), "at {now}");
            differs |= a.at(now) != c.at(now);
        }
        assert!(differs, "a different seed walks elsewhere");
    }

    /// Mostly low wind: over a long run the speed sits under the base most of the time, and a
    /// moderate window (above the base) is the smaller share.
    #[test]
    fn the_wind_is_mostly_low_with_smaller_moderate_windows() {
        set_override(None);
        let schedule = WindSchedule::new(4242);
        let (mut low, mut moderate, mut total) = (0u32, 0u32, 0u32);
        let mut now = 0.0f32;
        while now < 20_000.0 {
            let speed = schedule.at(now).apply(BASE).speed;
            total += 1;
            if speed < BASE.speed {
                low += 1;
            } else if speed > BASE.speed * 1.05 {
                moderate += 1;
            }
            now += 0.5;
        }
        let low = low as f32 / total as f32;
        let moderate = moderate as f32 / total as f32;
        assert!(low > 0.5, "the low end holds {low}");
        assert!(
            moderate < 0.35,
            "the moderate windows are the smaller share ({moderate})"
        );
    }

    /// The gusts are short and occasional: each is a few seconds long and the gaps between
    /// them are far longer than the gusts themselves.
    #[test]
    fn the_gusts_are_short_and_occasional() {
        set_override(None);
        let schedule = WindSchedule::new(9);
        let mut inside = 0u32;
        let mut runs = 0u32;
        let mut was = false;
        let mut run = 0.0f32;
        let mut longest = 0.0f32;
        let mut now = 0.0f32;
        let mut shortest_gap = f32::MAX;
        let mut last_end: Option<f32> = None;
        while now < 20_000.0 {
            let gusting = schedule.gust(now) > 0.0;
            if gusting {
                inside += 1;
                run += 0.5;
                if !was {
                    runs += 1;
                    if let Some(end) = last_end {
                        shortest_gap = shortest_gap.min(now - end);
                    }
                }
                longest = longest.max(run);
            } else {
                if was {
                    last_end = Some(now);
                }
                run = 0.0;
            }
            was = gusting;
            now += 0.5;
        }
        let share = inside as f32 / 40_000.0;
        assert!(share < 0.2, "the air gusts {share} of the time");
        assert!(runs > 200, "the gusts keep coming ({runs} in 20000 s)");
        assert!(
            longest <= GUST_LIFE[1] + 0.5,
            "a gust lasts {longest} s, longer than its life"
        );
        assert!(
            shortest_gap >= GUST_GAP[0] - 0.5,
            "two gusts start {shortest_gap} s apart"
        );
    }

    /// A gust's envelope rises and falls smoothly: no step from one sample to the next.
    #[test]
    fn a_gust_rises_and_falls_without_steps() {
        set_override(None);
        let schedule = WindSchedule::new(31);
        let mut prev = schedule.gust(0.0);
        let mut now = 0.0f32;
        let mut peak = 0.0f32;
        while now < 3000.0 {
            now += 0.01;
            let g = schedule.gust(now);
            assert!((g - prev).abs() < 0.02, "a step {prev} -> {g} at {now}");
            peak = peak.max(g);
            prev = g;
        }
        assert!(peak > 0.95, "a gust reaches its peak ({peak})");
    }

    /// The schedule scales the kind's own wind: a storm's 12 u/s stays a storm, a clear day's
    /// 6 stays a breeze, and the direction is the kind's.
    #[test]
    fn the_schedule_scales_the_kind_s_wind() {
        set_override(None);
        let schedule = WindSchedule::new(5);
        let storm = Wind {
            direction: [1.0, 0.0],
            speed: 12.0,
        };
        for step in 0..200 {
            let air = schedule.at(step as f32 * 3.0);
            let clear = air.apply(BASE);
            let gale = air.apply(storm);
            assert!((gale.speed - clear.speed * 2.0).abs() < 1e-3);
            assert_eq!(gale.direction, [1.0, 0.0]);
            assert!(clear.speed > 0.0);
        }
    }

    /// The gustiness lifts only inside a gust, and never past its cap.
    #[test]
    fn the_gust_lifts_the_gustiness() {
        set_override(None);
        let schedule = WindSchedule::new(12);
        for step in 0..4000 {
            let air = schedule.at(step as f32 * 0.5);
            assert!((0.0..=GUST_GUSTINESS + 1e-6).contains(&air.gustiness));
            if air.gust == 0.0 {
                assert_eq!(air.gustiness, 0.0);
            }
        }
    }

    /// A review's pin holds one state (the scenario's `wind_schedule` step), and letting it go
    /// hands the map's own walk back.
    #[test]
    fn a_review_pin_holds_one_state() {
        set_override(Some(ScheduleOverride {
            drift: 0.5,
            gust: 1.0,
        }));
        let schedule = WindSchedule::new(3);
        for now in [0.0, 12.0, 900.0] {
            let air = schedule.at(now);
            assert_eq!(air.drift, 0.5);
            assert_eq!(air.gust, 1.0);
            assert!((air.gustiness - GUST_GUSTINESS).abs() < 1e-6);
        }
        set_override(None);
        assert!(override_schedule().is_none());
        let a = schedule.at(0.0);
        let b = schedule.at(900.0);
        assert!(a != b, "the map's own walk moves again");
    }
}

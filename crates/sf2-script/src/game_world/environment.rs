// SPDX-License-Identifier: GPL-3.0-or-later
//! The scene's clock and weather (`SF2-SCRIPT-CMD-DAYTIME`, `SF2-SCRIPT-CMD-WEATHER`):
//! `TimeIsBetween` reads the world's one day counter, `WeatherChange`/`WeatherSetForever` set the
//! weather the picture shows.
//!
//! `TimeIsBetween{StartHour, EndHour}` builds `CScriptConditionIsDaytimeBetween(float, float)`
//! (`0x00D05BB0 [rtti]`); Evaluate `0x00A12AC0 [decomp]` multiplies the engine's day fraction by 24
//! and answers `start < hour < end` with strict float compares - the window does not wrap and both
//! ends are outside. The world owns the one counter (`SF2-WORLD-DAYTIME`), so the condition reads
//! [`sf2_game::World::day_time`] and every script on the map sees the same hour.
//!
//! `WeatherChange{Weather, FadeDuration}` and `WeatherSetForever{Weather, FadeDuration}` build
//! `CScriptActionWeatherSet(string, int, unsigned)` (`0x00CF1160`/`0x00CF1240 [rtti]`, the keep
//! word 0 for the change and 1 for the forever form); Execute `0x00A20930 [decomp]` hands the three
//! values to the map's weather manager, which stores the set and posts the transition timer
//! (`0x0083AC70 [decomp]`). The world records it for the picture (`sf2_game::weather::Weather`).

use crate::arg::Arg;

use super::GameWorld;

impl GameWorld {
    /// `TimeIsBetween{StartHour, EndHour}` (`CScriptConditionIsDaytimeBetween`, Evaluate
    /// `0x00A12AC0`): `start < hour < end`, the hour from the world's day counter.
    pub(crate) fn is_daytime_between(&mut self, args: &[Arg]) -> bool {
        let (Some(start), Some(end)) = (
            args.first().and_then(Arg::as_f64),
            args.get(1).and_then(Arg::as_f64),
        ) else {
            return false;
        };
        if !start.is_finite() || !end.is_finite() {
            return false;
        }
        self.world.day_time().is_between(start as f32, end as f32)
    }

    /// `WeatherChange{Weather, FadeDuration}` / `WeatherSetForever{Weather, FadeDuration}`
    /// (`CScriptActionWeatherSet`, Execute `0x00A20930`): record the set, the keep word (0 for the
    /// change form, 1 for the forever form) and the fade, stamped with the tick it happened on.
    pub(crate) fn set_weather(&mut self, args: &[Arg]) {
        let Some(file) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let keep = args.get(1).and_then(Arg::as_int).unwrap_or(0) != 0;
        let fade = args
            .get(2)
            .and_then(Arg::as_int)
            .and_then(|ms| u32::try_from(ms).ok())
            .unwrap_or(0);
        let tick = self.world.tick();
        self.world.weather_mut().set(file, keep, fade, tick);
    }
}

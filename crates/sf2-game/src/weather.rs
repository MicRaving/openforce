// SPDX-License-Identifier: GPL-3.0-or-later
//! The weather a script sets (`WeatherChange`, `WeatherSetForever`): `SF2-SCRIPT-CMD-WEATHER`.
//!
//! Both commands build the engine's one weather action `(string file, int keep, unsigned fade)`
//! (`0x00CF1160`/`0x00CF1240 [rtti]` for the two constructor arities; `WeatherChange` passes
//! `ktWeatherDontKeepConstant` 0, `WeatherSetForever` `ktWeatherKeepConstant` 1, and both pass
//! `ktWeatherFadeDurationParam`) and its Execute `0x00A20930 [decomp]` hands the three values to
//! the map's weather manager (`0x0083AC70 [decomp]`, the manager object at the global
//! `0x00D0DAD0`):
//!
//! - the new definition's path is stored on the manager,
//! - the keep word is stored,
//! - and a timer message (`0x18`, `0x007F10B0`) is posted for
//!   `clock + fade x 10 / 1000` - the fade in the engine's own clock units (10 per second), i.e.
//!   `fade / 100` of the world's 100 ms ticks.
//!
//! So a set is a **transition**, not an instant switch: the old weather runs until the fade is
//! over and only a `keep` set stays (a `WeatherChange` reverts afterwards, which is the map's own
//! manager that does it, not this action). The world records what the script asked for and when;
//! the picture that draws the weather reads it (`docs/spec/SF2-EFFECTS.md` owns the visuals, the
//! owner's direction: weather is OpenForce's own, no SpeedTree/oily reproduction).

/// One `WeatherChange` / `WeatherSetForever` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeatherSet {
    /// The weather definition's path as the parameter layer completed it
    /// (`ktWeatherFileParam`, `sModifyPath`).
    pub file: String,
    /// `WeatherSetForever` keeps it (1); `WeatherChange` returns to the map's own weather (0).
    pub keep: bool,
    /// The fade duration in milliseconds (`ktWeatherFadeDurationParam`).
    pub fade_ms: u32,
    /// The world tick the call ran on; the fade ends `fade_ms / 100` ticks later.
    pub since: u64,
}

impl WeatherSet {
    /// How many 100 ms world ticks the fade lasts (`fade x 10 / 1000`, `src: 0x0083AC70`).
    #[must_use]
    pub fn fade_ticks(&self) -> u64 {
        u64::from(self.fade_ms) / 100
    }

    /// Is the fade still running at `tick`?
    #[must_use]
    pub fn fading_at(&self, tick: u64) -> bool {
        tick < self.since.saturating_add(self.fade_ticks())
    }
}

/// The last weather a script set. Empty until a script asks for one: the map's own record
/// (chunk `1019`, `sf2_map::WeatherRecord`) is the base layer, and this is the override.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Weather {
    current: Option<WeatherSet>,
}

impl Weather {
    /// No script weather yet.
    #[must_use]
    pub fn new() -> Weather {
        Weather::default()
    }

    /// `WeatherChange` / `WeatherSetForever`: replace the current request (`src: 0x00A20930` ->
    /// `0x0083AC70`; the manager keeps one current set, so a second call overwrites the first).
    pub fn set(&mut self, file: &str, keep: bool, fade_ms: u32, tick: u64) {
        self.current = Some(WeatherSet {
            file: file.to_string(),
            keep,
            fade_ms,
            since: tick,
        });
    }

    /// What the last call asked for, or `None` before any.
    #[must_use]
    pub fn current(&self) -> Option<&WeatherSet> {
        self.current.as_ref()
    }
}

// The save format's encoding (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(WeatherSet {
    file,
    keep,
    fade_ms,
    since
});
crate::codec::codec_struct!(Weather { current });

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;

    #[test]
    fn a_set_stores_the_file_the_keep_word_and_the_fade() {
        let mut weather = Weather::new();
        assert!(weather.current().is_none());
        weather.set("./Weather/litAtmo_p301.xml", true, 2_000, 10);
        let set = weather.current().expect("a set");
        assert_eq!(set.file, "./Weather/litAtmo_p301.xml");
        assert!(set.keep);
        assert_eq!(set.fade_ticks(), 20, "2000 ms is 20 ticks");
        assert!(set.fading_at(10) && set.fading_at(29));
        assert!(!set.fading_at(30), "the fade is over");
    }

    /// The manager keeps one current set: a second call replaces the first, keep word and all.
    #[test]
    fn a_second_call_replaces_the_first() {
        let mut weather = Weather::new();
        weather.set("a.xml", true, 0, 1);
        weather.set("b.xml", false, 1_000, 2);
        let set = weather.current().expect("a set");
        assert_eq!(set.file, "b.xml");
        assert!(!set.keep);
        assert_eq!(set.since, 2);
    }

    #[test]
    fn the_weather_round_trips() {
        let mut weather = Weather::new();
        weather.set("./Weather/litAtmo_p305.xml", false, 1_500, 42);
        let mut writer = crate::codec::Writer::new();
        writer.put(&weather);
        let bytes = writer.finish();
        let mut reader = crate::codec::Reader::new(&bytes);
        assert_eq!(reader.get::<Weather>().unwrap(), weather);
    }
}

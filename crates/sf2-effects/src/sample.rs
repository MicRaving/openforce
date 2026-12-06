// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading a track's value at a parameter, the half of the format the renderer needs.
//!
//! A track is a table of keys (`Entry.index` → a scalar or three values) read in a time base
//! (`dim`) and with a rule for what happens outside its span (`mode`).
//!
//! # What is established and what is not
//!
//! * `dim` and `mode` are enums of the executable and of the successor format: `src: 0x00930170
//!   [decomp]` holds the `TimeAbsolute`/`TimeScaled`/`TimeRemaining`/`TimeElapsed`/`Size`/`Power`/
//!   `Random` strings, `TrackDim` and `TrackMode` name the same sets `[BF editor]`.
//! * the keys are `(index, value)` pairs with **no interpolation field in the XML** (measured over
//!   all 740 files: a track carries `type`, `length`, `dim` and `mode` and nothing else). The
//!   successor format has `TrackInterpolationType { Linear, Bezier }` `[BF editor]`, so the choice
//!   exists in the family; which one Gold's reader uses is **open** — this sampler interpolates
//!   **linearly**, the plain reading, and marks it.
//! * `mode` beyond the span: `Loop` wraps, `Bounce` reflects, `Clamp` holds. `[BF editor]` gives the
//!   three names; the arithmetic here is `[plain]`.
//! * `TimeAbsolute` and `TimeScaled` are the two the corpus uses nearly everywhere (78,596 and 249
//!   of 82,698 tracks); `TimeElapsed` (2,776) is a per-element clock, `Size` (1,005) and `Random`
//!   (72) are not a time at all and are left to the caller (the sampler takes the parameter already
//!   converted).

use crate::model::{Dim, Entry, Mode, Track};

/// A track's value at one parameter: one scalar or three.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sampled {
    /// A scalar track.
    Scalar(f32),
    /// A three-value track.
    Vector([f32; 3]),
}

impl Sampled {
    /// As three values (a scalar broadcasts).
    #[must_use]
    pub fn as_vec3(self) -> [f32; 3] {
        match self {
            Self::Scalar(value) => [value; 3],
            Self::Vector(values) => values,
        }
    }

    /// As one scalar (a vector averages, which is only meaningful for a grey value).
    #[must_use]
    pub fn as_scalar(self) -> f32 {
        match self {
            Self::Scalar(value) => value,
            Self::Vector(values) => (values[0] + values[1] + values[2]) / 3.0,
        }
    }
}

/// How far a track's own span reaches: the first and last key.
#[must_use]
pub fn span(track: &Track) -> Option<(f32, f32)> {
    let first = track.entries.first()?.index;
    let last = track.entries.last()?.index;
    Some((first, last))
}

/// Where in the track's span a parameter falls after `mode` and the track's `length` are applied.
///
/// `parameter` is already in the track's `dim` unit (seconds for the time dims, `0..=1` for
/// `TimeScaled`). `[plain]` arithmetic over the `[BF editor]` names.
#[must_use]
pub fn address(track: &Track, parameter: f32) -> Option<f32> {
    let (first, last) = span(track)?;
    let start = first;
    let end = if let Some(length) = track.length {
        if length > start {
            length
        } else {
            last
        }
    } else {
        last
    };
    let width = end - start;
    if width <= f32::EPSILON {
        return Some(start);
    }
    let mut at = parameter;
    match track.mode {
        Mode::Loop => {
            let mut offset = (at - start) % width;
            if offset < 0.0 {
                offset += width;
            }
            at = start + offset;
        }
        Mode::Bounce => {
            let mut offset = (at - start) % (2.0 * width);
            if offset < 0.0 {
                offset += 2.0 * width;
            }
            if offset > width {
                offset = 2.0 * width - offset;
            }
            at = start + offset;
        }
        Mode::Clamp | Mode::Unknown(_) => {
            at = at.clamp(start, end);
        }
    }
    Some(at)
}

/// Where on a track's normalized key clock (`0..=1`) a parameter falls: a time parameter is
/// divided by the track's `length` (1 when it has none) and folded by `mode`; `Size`, `Power` and
/// `Random` parameters are already such a value and are only clamped (`SF2-FX-CURVE`).
#[must_use]
pub fn key_clock(track: &Track, parameter: f32) -> f32 {
    if !parameter.is_finite() {
        return 0.0;
    }
    if matches!(track.dim, Dim::Size | Dim::Power | Dim::Random) {
        return parameter.clamp(0.0, 1.0);
    }
    let length = track.length.filter(|l| l.is_finite() && *l > f32::EPSILON);
    let at = parameter / length.unwrap_or(1.0);
    match track.mode {
        Mode::Loop => at.rem_euclid(1.0),
        Mode::Bounce => {
            let at = at.rem_euclid(2.0);
            if at > 1.0 {
                2.0 - at
            } else {
                at
            }
        }
        Mode::Clamp | Mode::Unknown(_) => at.clamp(0.0, 1.0),
    }
}

/// The engine's read of a track (`SF2-FX-CURVE`, `src: 0x00909A40`, `0x00909AA0` \[decomp\]): the
/// value of the last key at or before the clock, held; zero when no key is at or before it. `None`
/// only for a track without keys.
#[must_use]
pub fn hold(track: &Track, parameter: f32) -> Option<Sampled> {
    let first = track.entries.first()?;
    let at = key_clock(track, parameter);
    let held = track
        .entries
        .iter()
        .take_while(|entry| entry.index <= at)
        .last();
    Some(match held {
        Some(entry) => value_of(entry),
        None => match value_of(first) {
            Sampled::Scalar(_) => Sampled::Scalar(0.0),
            Sampled::Vector(_) => Sampled::Vector([0.0; 3]),
        },
    })
}

/// The value at `parameter`, linearly interpolated between the two keys around it.
#[must_use]
pub fn sample(track: &Track, parameter: f32) -> Option<Sampled> {
    let at = address(track, parameter)?;
    let entries = &track.entries;
    let first = entries.first()?;
    if entries.len() == 1 {
        return Some(value_of(first));
    }
    // the key at or before `at`
    let mut index = 0usize;
    for (position, entry) in entries.iter().enumerate() {
        if entry.index <= at {
            index = position;
        } else {
            break;
        }
    }
    let left = entries.get(index)?;
    let right = entries.get(index + 1);
    let Some(right) = right else {
        return Some(value_of(left));
    };
    let width = right.index - left.index;
    let t = if width > f32::EPSILON {
        ((at - left.index) / width).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some(interpolate(value_of(left), value_of(right), t))
}

/// The sampler of a track whose keys are scalars and whose entries are three values, as one type.
fn value_of(entry: &Entry) -> Sampled {
    match entry.values {
        Some(values) => Sampled::Vector(values),
        None => Sampled::Scalar(entry.value.unwrap_or(0.0)),
    }
}

/// Linear blend between two samples (a scalar and a vector mix per component).
#[must_use]
pub fn interpolate(left: Sampled, right: Sampled, t: f32) -> Sampled {
    match (left, right) {
        (Sampled::Scalar(a), Sampled::Scalar(b)) => Sampled::Scalar(a + (b - a) * t),
        (a, b) => {
            let a = a.as_vec3();
            let b = b.as_vec3();
            Sampled::Vector([
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
            ])
        }
    }
}

/// The parameter a `dim` needs, given the clocks a caller keeps.
///
/// `TimeAbsolute` is seconds since the effect began, `TimeScaled` the effect's progress `0..=1`,
/// `TimeElapsed` seconds since the element began, `TimeRemaining` the (negative) seconds to the
/// end. `Size`, `Power` and `Random` are not clocks and come straight from the caller.
#[must_use]
pub fn parameter(dim: &Dim, clock: Clock) -> Option<f32> {
    match dim {
        Dim::TimeAbsolute => Some(clock.effect_time),
        Dim::TimeScaled => Some(clock.effect_progress),
        Dim::TimeElapsed => Some(clock.element_time),
        Dim::TimeRemaining => Some(clock.element_time - clock.element_length),
        Dim::Size => clock.size,
        Dim::Power => Some(clock.power),
        Dim::Random => clock.random,
        Dim::Unknown(_) => None,
    }
}

/// The clocks and parameters a track's `dim` may read. The caller fills what it has.
#[derive(Debug, Clone, Copy, Default)]
pub struct Clock {
    /// Seconds since the effect began.
    pub effect_time: f32,
    /// The effect's progress from begin to end, `0..=1`.
    pub effect_progress: f32,
    /// Seconds since the element began.
    pub element_time: f32,
    /// The element's own length in seconds.
    pub element_length: f32,
    /// The particle's size parameter, for `dim="Size"`.
    pub size: Option<f32>,
    /// The effect's power, `0..=1`.
    pub power: f32,
    /// A value hashed from the clock, for `dim="Random"`.
    pub random: Option<f32>,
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
    use crate::attrs::Attrs;
    use crate::model::{Dim, Entry};

    fn track(mode: Mode, length: f32, keys: &[(f32, f32)]) -> Track {
        Track {
            attrs: Attrs::default(),
            kind_name: "Translate".to_string(),
            length: Some(length),
            dim: Dim::TimeAbsolute,
            mode,
            entries: keys
                .iter()
                .map(|(index, value)| Entry {
                    attrs: Attrs::default(),
                    index: *index,
                    value: Some(*value),
                    values: None,
                })
                .collect(),
        }
    }

    #[test]
    fn a_clamped_track_holds_at_the_ends_and_blends_between_keys() {
        let path = track(Mode::Clamp, 1.0, &[(0.0, 0.0), (1.0, 10.0)]);
        assert_eq!(sample(&path, -5.0).map(Sampled::as_scalar), Some(0.0));
        assert_eq!(sample(&path, 0.5).map(Sampled::as_scalar), Some(5.0));
        assert_eq!(sample(&path, 9.0).map(Sampled::as_scalar), Some(10.0));
    }

    #[test]
    fn a_looping_track_wraps_and_a_bouncing_one_reflects() {
        let looping = track(Mode::Loop, 1.0, &[(0.0, 0.0), (1.0, 10.0)]);
        assert!((sample(&looping, 1.25).map(Sampled::as_scalar).unwrap() - 2.5).abs() < 1e-4);
        let bouncing = track(Mode::Bounce, 1.0, &[(0.0, 0.0), (1.0, 10.0)]);
        assert!((sample(&bouncing, 1.25).map(Sampled::as_scalar).unwrap() - 7.5).abs() < 1e-4);
    }

    #[test]
    fn the_engine_holds_the_last_key_on_a_normalized_clock() {
        let path = track(Mode::Clamp, 2.0, &[(0.0, 1.0), (0.5, 3.0), (0.99, 4.0)]);
        // 0.5 s of a 2 s track is 0.25: still the first key.
        assert_eq!(hold(&path, 0.5).map(Sampled::as_scalar), Some(1.0));
        assert_eq!(hold(&path, 1.0).map(Sampled::as_scalar), Some(3.0));
        assert_eq!(hold(&path, 1.9).map(Sampled::as_scalar), Some(3.0));
        assert_eq!(hold(&path, 9.0).map(Sampled::as_scalar), Some(4.0));
        let looping = track(Mode::Loop, 1.0, &[(0.0, 1.0), (0.5, 3.0)]);
        assert_eq!(hold(&looping, 1.2).map(Sampled::as_scalar), Some(1.0));
        let bouncing = track(Mode::Bounce, 1.0, &[(0.0, 1.0), (0.5, 3.0)]);
        assert_eq!(hold(&bouncing, 1.8).map(Sampled::as_scalar), Some(1.0));
        // No key at or before the query: zero.
        let late = track(Mode::Clamp, 1.0, &[(0.5, 3.0)]);
        assert_eq!(hold(&late, 0.1).map(Sampled::as_scalar), Some(0.0));
    }

    #[test]
    fn a_single_key_is_its_value() {
        let single = track(Mode::Loop, 1.0, &[(0.0, 3.0)]);
        assert_eq!(sample(&single, 4.0).map(Sampled::as_scalar), Some(3.0));
    }

    #[test]
    fn the_time_dims_pick_their_clock() {
        let clock = Clock {
            effect_time: 2.0,
            effect_progress: 0.5,
            element_time: 1.0,
            element_length: 4.0,
            size: Some(7.0),
            power: 0.25,
            random: Some(0.75),
        };
        assert_eq!(parameter(&Dim::TimeAbsolute, clock), Some(2.0));
        assert_eq!(parameter(&Dim::TimeScaled, clock), Some(0.5));
        assert_eq!(parameter(&Dim::TimeElapsed, clock), Some(1.0));
        assert_eq!(parameter(&Dim::Size, clock), Some(7.0));
        assert_eq!(parameter(&Dim::Power, clock), Some(0.25));
        assert_eq!(parameter(&Dim::Random, clock), Some(0.75));
        assert_eq!(parameter(&Dim::TimeRemaining, clock), Some(-3.0));
    }
}

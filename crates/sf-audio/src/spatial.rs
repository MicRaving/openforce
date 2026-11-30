// SPDX-License-Identifier: GPL-3.0-or-later
//! The engine's own per-cue spatial data, and the rule it feeds.
//!
//! **Established, not invented.** Every cue in the shipped `script\DrwSound.lua` (a GPL release
//! of the game's own scripts) carries three numbers:
//!
//! ```lua
//! water = { File = {"atmo_water_loop_01", ...}, Volume=0.6, FallOffMin=2, FallOffMax=25, ... }
//! object_colosseum_cheers = { File = {"object_colosseum_cheers3"}, Volume=3, FallOffMin=3000, FallOffMax=4000 }
//! ```
//!
//! and the script applies defaults for the fields a cue omits (`DrwSound.lua:978-982`):
//! `FallOffMin = 15`, `FallOffMax = 100`, `Volume = 1`, `Length = 0`, `Atmo = 0`. The engine also
//! has a **standard-camera override** (`SndSystemInit.lua:511-516`): when `iCamStd == 1` every
//! Drw sound is played with `fallofmin = 10`, `fallofmax = 70` instead of its own pair.
//!
//! So the two distances and the volume are **data**; the curve *between* them is not recovered
//! and stays ours ([`crate::playback::Rolloff`], `docs/PARITY.md` §4 / E-18).
//!
//! The rewrite (`..\rewrite\`, `docs/archive/REWRITE_INGESTION.md` E-18, archived, local only) reaches the same split: it
//! decoded a fade envelope and refuted a `4→3` bus mapping, and its own audio plan states plainly
//! that its spatialisation constants are rewrite policy, *not* Miles reference distance / rolloff
//! / pan law (`rewrite\docs\plan\P08_audio_runtime.md` §2.3 R2, §3.8). The rewrite's source and
//! prose are read-only evidence here; no rewrite code is ported.

use sf_core::error::{Error, ErrorKind, R};

use crate::playback::{PositionalRule, Rolloff};

/// `DrwSound.lua:978-982`: the defaults the script applies to a cue that omits a field.
pub const DEFAULT_FALLOFF_MIN: f32 = 15.0;
/// See [`DEFAULT_FALLOFF_MIN`].
pub const DEFAULT_FALLOFF_MAX: f32 = 100.0;
/// See [`DEFAULT_FALLOFF_MIN`].
pub const DEFAULT_VOLUME: f32 = 1.0;

/// `SndSystemInit.lua:511-516`: the `iCamStd == 1` override pair, `(fallofmin, fallofmax)`.
pub const STANDARD_CAMERA_FALLOFF: (f32, f32) = (10.0, 70.0);

/// The three spatial fields one shipped cue carries: its gain multiplier and its attenuation
/// endpoints. Units are the engine's own; the project does not invent a world scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CueSpatial {
    /// The cue's `Volume` (a multiplier; the shipped data carries values above `1`).
    pub volume: f32,
    /// The cue's `FallOffMin` — the near endpoint of the attenuation.
    pub falloff_min: f32,
    /// The cue's `FallOffMax` — the distance at and beyond which the cue is silent.
    pub falloff_max: f32,
}

impl Default for CueSpatial {
    /// The script's own defaults (`DrwSound.lua:978-982`).
    fn default() -> Self {
        Self {
            volume: DEFAULT_VOLUME,
            falloff_min: DEFAULT_FALLOFF_MIN,
            falloff_max: DEFAULT_FALLOFF_MAX,
        }
    }
}

impl CueSpatial {
    /// A cue's spatial data. All three must be finite, `volume` non-negative, and the two
    /// distances positive with `falloff_max > falloff_min` — the invariant the engine's own
    /// clamp (`[0, 1.0]` per `rewrite\docs\plan\P08_audio_runtime.md` §3.5) and the
    /// `SetAndUseFadeDistance` pair imply, checked rather than trusted.
    pub fn new(volume: f32, falloff_min: f32, falloff_max: f32) -> R<Self> {
        if !volume.is_finite() || volume < 0.0 {
            return Err(Error::new(ErrorKind::Schema)
                .context("cue spatial: volume must be finite and non-negative"));
        }
        if !falloff_min.is_finite() || falloff_min <= 0.0 {
            return Err(Error::new(ErrorKind::Schema)
                .context("cue spatial: falloff_min must be positive and finite"));
        }
        if !falloff_max.is_finite() || falloff_max <= falloff_min {
            return Err(Error::new(ErrorKind::Schema)
                .context("cue spatial: falloff_max must exceed falloff_min"));
        }
        Ok(Self {
            volume,
            falloff_min,
            falloff_max,
        })
    }

    /// The script's defaults, as data (`DrwSound.lua:978-982`).
    pub const fn defaults() -> Self {
        Self {
            volume: DEFAULT_VOLUME,
            falloff_min: DEFAULT_FALLOFF_MIN,
            falloff_max: DEFAULT_FALLOFF_MAX,
        }
    }

    /// The `iCamStd == 1` override (`SndSystemInit.lua:511-516`): the two distances replaced, the
    /// cue's own volume kept (the override does not touch `Volume`).
    pub fn standard_camera(volume: f32) -> R<Self> {
        Self::new(volume, STANDARD_CAMERA_FALLOFF.0, STANDARD_CAMERA_FALLOFF.1)
    }

    /// The positional rule this cue's data gives, with the project's default shape. The endpoints
    /// are the cue's own; the shape is [`Rolloff::InverseDistance`], which is ours.
    pub fn rule(&self) -> R<PositionalRule> {
        self.rule_with(Rolloff::default())
    }

    /// The positional rule with an explicit shape.
    pub fn rule_with(&self, rolloff: Rolloff) -> R<PositionalRule> {
        PositionalRule::shaped(self.falloff_min, self.falloff_max, self.volume, rolloff)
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

    #[test]
    fn the_scripts_defaults_are_the_default() {
        let d = CueSpatial::default();
        assert_eq!(d, CueSpatial::defaults());
        assert_eq!(d.falloff_min, 15.0);
        assert_eq!(d.falloff_max, 100.0);
        assert_eq!(d.volume, 1.0);
    }

    #[test]
    fn a_degenerate_cue_is_refused() {
        assert!(CueSpatial::new(1.0, 0.0, 10.0).is_err());
        assert!(CueSpatial::new(1.0, 10.0, 10.0).is_err());
        assert!(CueSpatial::new(-1.0, 1.0, 10.0).is_err());
        assert!(CueSpatial::new(f32::NAN, 1.0, 10.0).is_err());
    }

    #[test]
    fn a_cue_rule_uses_the_cues_own_endpoints() {
        // The shipped `water` cue: Volume 0.6, FallOffMin 2, FallOffMax 25.
        let cue = CueSpatial::new(0.6, 2.0, 25.0).unwrap();
        let rule = cue.rule().unwrap();
        assert_eq!(rule.ref_distance, 2.0);
        assert_eq!(rule.max_distance, 25.0);
        assert_eq!(rule.volume, 0.6);
    }
}

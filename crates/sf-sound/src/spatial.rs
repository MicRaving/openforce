// SPDX-License-Identifier: GPL-3.0-or-later
//! 3D voice maths: distance attenuation and stereo pan from a listener.
//!
//! The attenuation endpoints (`Volume`, `FallOffMin`, `FallOffMax`, the `iCamStd` override) are
//! the engine's own cue data via [`sf_audio::CueSpatial`]; the curve between them
//! ([`sf_audio::Rolloff`]), the pan projection and the constant-power pan law are the rules
//! `sf_audio::playback` already ships, which are **ours** (the original's Miles 3D model is not
//! recovered). This module only adds the per-ear split the mixer needs.

use sf_audio::{CueSpatial, Listener, PositionalRule, Source, Vec3};

/// The constant-power split of a `(gain, pan)` pair: `left = gain * sqrt((1 - pan) / 2)`,
/// `right = gain * sqrt((1 + pan) / 2)`. `pan` is clamped to `[-1, 1]`.
pub fn pan_gains(gain: f32, pan: f32) -> (f32, f32) {
    let pan = if pan.is_finite() {
        pan.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (
        gain * ((1.0 - pan) * 0.5).sqrt(),
        gain * ((1.0 + pan) * 0.5).sqrt(),
    )
}

/// The **linear balance** of a 2-D voice: a `pan` in `[-1, 1]` fades the far ear without touching
/// the near one, and `0` leaves both channels at `gain` (so every existing centred 2-D sound plays
/// exactly as before). Miles' own pan law is not recovered (`docs/PARITY.md` §4); this is ours,
/// used for the environment collection's one-shots (`AIL_set_sample_volume_pan`, SOUND-01-9).
pub fn balance_gains(gain: f32, pan: f32) -> (f32, f32) {
    if !gain.is_finite() {
        return (0.0, 0.0);
    }
    let pan = if pan.is_finite() {
        pan.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (gain * (1.0 - pan).min(1.0), gain * (1.0 + pan).min(1.0))
}

/// The `(left, right)` ear gains for a source at `position`, heard by `listener` under `rule`.
pub fn ear_gains(listener: &Listener, position: Vec3, rule: &PositionalRule) -> (f32, f32) {
    let (gain, pan) = rule.gains(listener, &Source { position });
    pan_gains(gain, pan)
}

/// The positional rule a cue's spatial data gives. `standard_camera` applies the engine's
/// `iCamStd == 1` override (`FallOffMin = 10`, `FallOffMax = 70`, volume kept).
pub fn rule_for(spatial: CueSpatial, standard_camera: bool) -> PositionalRule {
    let data = if standard_camera {
        CueSpatial::standard_camera(spatial.volume).unwrap_or(spatial)
    } else {
        spatial
    };
    data.rule().unwrap_or_default()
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

    fn facing_z() -> Listener {
        Listener::new(
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 1.0, 0.0),
        )
        .unwrap()
    }

    #[test]
    fn centre_is_equal_power_and_hard_pans_are_one_sided() {
        let (l, r) = pan_gains(1.0, 0.0);
        assert!((l - r).abs() < 1e-6);
        assert!((l * l + r * r - 1.0).abs() < 1e-6);
        let (l, r) = pan_gains(1.0, 1.0);
        assert!(l.abs() < 1e-6 && (r - 1.0).abs() < 1e-6);
        let (l, r) = pan_gains(1.0, -1.0);
        assert!((l - 1.0).abs() < 1e-6 && r.abs() < 1e-6);
        // Garbage pan is centre, not NaN.
        let (l, r) = pan_gains(1.0, f32::NAN);
        assert!(l.is_finite() && (l - r).abs() < 1e-6);
    }

    #[test]
    fn the_two_d_balance_keeps_centre_and_fades_the_far_ear() {
        // Centre is untouched: every existing 2-D sound plays at its gain on both ears.
        assert_eq!(balance_gains(0.8, 0.0), (0.8, 0.8));
        // A hard pan silences the far ear and keeps the near one.
        let (l, r) = balance_gains(1.0, 1.0);
        assert!((l - 0.0).abs() < 1e-6 && (r - 1.0).abs() < 1e-6);
        let (l, r) = balance_gains(1.0, -1.0);
        assert!((l - 1.0).abs() < 1e-6 && (r - 0.0).abs() < 1e-6);
        // In between the far ear only fades.
        let (l, r) = balance_gains(1.0, 0.25);
        assert!((l - 0.75).abs() < 1e-6 && (r - 1.0).abs() < 1e-6);
        // Garbage is centre, not NaN or a doubled gain.
        assert_eq!(balance_gains(0.5, f32::NAN), (0.5, 0.5));
        assert_eq!(balance_gains(f32::NAN, 0.5), (0.0, 0.0));
    }

    #[test]
    fn a_source_to_the_right_pans_right_and_to_the_left_pans_left() {
        let rule = PositionalRule::new(2.0, 50.0).unwrap();
        let (l, r) = ear_gains(&facing_z(), Vec3::new(5.0, 0.0, 0.0), &rule);
        assert!(r > l, "right source: {l} {r}");
        let (l, r) = ear_gains(&facing_z(), Vec3::new(-5.0, 0.0, 0.0), &rule);
        assert!(l > r, "left source: {l} {r}");
        let (l, r) = ear_gains(&facing_z(), Vec3::new(0.0, 0.0, 5.0), &rule);
        assert!((l - r).abs() < 1e-5, "ahead is centred");
    }

    #[test]
    fn turning_the_listener_swaps_the_ears() {
        let rule = PositionalRule::new(2.0, 50.0).unwrap();
        let facing_back = Listener::new(
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, -1.0),
            Vec3::new(0.0, 1.0, 0.0),
        )
        .unwrap();
        let (l, r) = ear_gains(&facing_back, Vec3::new(5.0, 0.0, 0.0), &rule);
        assert!(l > r);
    }

    #[test]
    fn attenuation_falls_with_distance_and_is_silent_at_the_far_endpoint() {
        let rule = rule_for(CueSpatial::new(1.0, 2.0, 25.0).unwrap(), false);
        let at = |d: f32| {
            let (l, r) = ear_gains(&facing_z(), Vec3::new(0.0, 0.0, d), &rule);
            l.max(r)
        };
        assert!(at(1.0) > at(5.0));
        assert!(at(5.0) > at(20.0));
        assert!(at(20.0) > 0.0);
        assert_eq!(at(25.0), 0.0);
        assert_eq!(at(1000.0), 0.0);
    }

    #[test]
    fn the_cue_volume_scales_and_the_standard_camera_overrides_the_endpoints() {
        let loud = rule_for(CueSpatial::new(3.0, 3000.0, 4000.0).unwrap(), false);
        assert_eq!(loud.volume, 3.0);
        assert_eq!(loud.max_distance, 4000.0);
        let cam = rule_for(CueSpatial::new(3.0, 3000.0, 4000.0).unwrap(), true);
        assert_eq!(
            (cam.ref_distance, cam.max_distance, cam.volume),
            (10.0, 70.0, 3.0)
        );
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! How smoothly the sun's shadow moves (ours, RENDER-01-71): the shadow light and the shadow
//! box of every frame of the last ten seconds, and the largest step between two frames. A
//! scenario prints it (`print render.shadow_motion`).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::math::{Mat4, Vec3};

/// How long a frame stays in the record.
const WINDOW: Duration = Duration::from_secs(10);
/// The height of the point whose shadow the step is measured on, metres above the box's centre.
const CASTER_HEIGHT: f32 = 10.0;

/// One frame's shadow light and box.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    /// Towards the shadow light, unit length.
    pub light: Vec3,
    /// The box's view-projection.
    pub matrix: Mat4,
    /// What the box is built round, and its half width.
    pub centre: Vec3,
    pub radius: f32,
}

impl Sample {
    /// Where the shadow of a point [`CASTER_HEIGHT`] over `at` falls on the level ground
    /// through `at`.
    fn shadow_tip(&self, at: Vec3) -> Vec3 {
        let top = at + Vec3::new(0.0, CASTER_HEIGHT, 0.0);
        top - self
            .light
            .scale(CASTER_HEIGHT / self.light.y.abs().max(1e-3))
    }

    /// The fraction of a map texel the world point `at` stands at, per axis.
    fn texel_phase(&self, at: Vec3, side: f32) -> (f32, f32) {
        let p = self.matrix.transform_point4(at);
        let phase = |ndc: f32| (ndc * 0.5 * side).rem_euclid(1.0);
        (phase(p[0]), phase(p[1]))
    }
}

/// The largest steps between two successive frames.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Steps {
    /// Frames compared, and those whose light moved.
    pub frames: u32,
    pub moved: u32,
    /// The largest turn of the shadow light in one frame, degrees.
    pub max_degrees: f32,
    /// The largest move of the shadow of a point 10 m up in one frame, centimetres.
    pub max_shadow_cm: f32,
    /// The longest run of frames the light stood still between two moves, as a share of the
    /// record's time in seconds.
    pub longest_still_seconds: f32,
    /// The largest change in one frame of where a fixed world point at the box's centre sits
    /// inside its map texel (0..0.5 per axis): what makes an edge crawl.
    pub max_texel_phase: f32,
}

/// The steps of a series of `(seconds, sample)` frames; `side` is the map's side in texels.
pub fn steps(frames: &[(f64, Sample)], side: u32) -> Steps {
    let mut out = Steps::default();
    let mut last_move: Option<f64> = None;
    for pair in frames.windows(2) {
        let [(_, a), (at, b)] = pair else {
            continue;
        };
        out.frames += 1;
        // The angle by the chord: `acos` of a dot near 1 loses the small angles measured here.
        let chord = (b.light - a.light).length();
        let degrees = (2.0 * (chord * 0.5).clamp(0.0, 1.0).asin()).to_degrees();
        if degrees <= 1e-6 {
            continue;
        }
        out.moved += 1;
        out.max_degrees = out.max_degrees.max(degrees);
        let tip = (b.shadow_tip(b.centre) - a.shadow_tip(b.centre)).length() * 100.0;
        out.max_shadow_cm = out.max_shadow_cm.max(tip);
        if let Some(previous) = last_move {
            out.longest_still_seconds = out.longest_still_seconds.max((at - previous) as f32);
        }
        last_move = Some(*at);
        // The same box size only: a zoom changes the texel itself.
        if (a.radius - b.radius).abs() < 1e-3 {
            let (ax, ay) = a.texel_phase(b.centre, side as f32);
            let (bx, by) = b.texel_phase(b.centre, side as f32);
            let wrap = |d: f32| {
                let d = d.abs();
                d.min(1.0 - d)
            };
            out.max_texel_phase = out.max_texel_phase.max(wrap(ax - bx)).max(wrap(ay - by));
        }
    }
    out
}

static FRAMES: Mutex<VecDeque<(Instant, Sample)>> = Mutex::new(VecDeque::new());

/// Record a drawn frame's shadow light and box.
pub(crate) fn record(light: Vec3, matrix: &Mat4, centre: Vec3, radius: f32) {
    let now = Instant::now();
    let mut frames = FRAMES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    frames.push_back((
        now,
        Sample {
            light,
            matrix: *matrix,
            centre,
            radius,
        },
    ));
    while frames
        .front()
        .is_some_and(|(at, _)| now.duration_since(*at) > WINDOW)
    {
        frames.pop_front();
    }
}

/// The last frame's sun box: its half width in metres and its map's texel in centimetres
/// (across the light; on a floor the sun meets at elevation `e` the texel is up to `1 / sin e`
/// as long along the sun's direction).
pub fn last_box() -> Option<(f32, f32)> {
    let frames = FRAMES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (_, last) = frames.back()?;
    let side = crate::gpu::shadow_map_size() as f32;
    Some((last.radius, 200.0 * last.radius / side))
}

/// The steps over the last ten seconds, and the seconds the record spans.
pub fn last_ten_seconds() -> (Steps, f32) {
    let frames = FRAMES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(start) = frames.front().map(|(at, _)| *at) else {
        return (Steps::default(), 0.0);
    };
    let series: Vec<(f64, Sample)> = frames
        .iter()
        .map(|(at, s)| (at.duration_since(start).as_secs_f64(), *s))
        .collect();
    let span = series.last().map_or(0.0, |(t, _)| *t as f32);
    (steps(&series, crate::gpu::shadow_map_size()), span)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{
        held_shadow_sun, shadow_light_direction, shadow_map_size, sun_box_half_width,
        sun_box_matrix, sun_view_projection_snapped, SHADOW_SNAP,
    };
    use crate::lighting::SceneLight;
    use crate::quality::Shadows;

    const FPS: f64 = 90.0;

    /// RENDER-01-81: our box follows the standard camera's zoom, so a close zoom draws
    /// the same map over less ground; it never leaves out what the original's own box (zoom
    /// distance plus 7) covers. A scripted or dialog camera takes the base mode's 64 m box.
    #[test]
    fn our_box_follows_the_zoom_and_covers_the_originals() {
        assert_eq!(sun_box_half_width(15.0), 40.0);
        assert_eq!(sun_box_half_width(45.0), 80.0);
        for focus in [15.0_f32, 20.0, 30.0, 45.0] {
            assert!(sun_box_half_width(focus) >= crate::gpu::standard_shadow_half(focus));
        }
        let texel = crate::gpu::original_shadow_texel_world(crate::gpu::BASE_SHADOW_HALF);
        assert!((texel - 0.125).abs() < 1e-6, "{texel}");
    }

    /// Ten seconds of 90 fps frames from `hour` at `speed` times the game's pace (10 ticks a
    /// second), as the app draws them: the day between two ticks, the light of that day, the
    /// shadow box of the High level round a point 300 m and more from the map's origin.
    fn run(hour: f64, speed: f64, until_shadow26: bool) -> Steps {
        let centre = Vec3::new(272.0, 20.0, 410.0);
        let radius = sun_box_half_width(30.0);
        let start = ((hour - 7.0).rem_euclid(24.0) * 600.0) as u64;
        let mut held = None;
        let frames: Vec<(f64, Sample)> = (0..=900)
            .map(|k| {
                let seconds = f64::from(k) / FPS;
                let ticks = seconds * 10.0 * speed;
                let (tick, alpha) = (start + ticks as u64, ticks.fract() as f32);
                let day = if until_shadow26 {
                    f32::from(sf_game::daytime::day_fraction(tick, None)) / 65_536.0
                } else {
                    sf_game::daytime::day_fraction_between(tick, alpha)
                };
                let sun = Vec3::from_array(SceneLight::at_day_fraction(day).0.sun_dir);
                let (light, matrix) = if until_shadow26 {
                    // The 1/512 rounding the High level had.
                    let q = |v: f32| (v * 512.0).round() / 512.0;
                    let sun = Vec3::new(q(sun.x), q(sun.y), q(sun.z)).normalize_or(Vec3::Y);
                    let cast = shadow_light_direction(sun);
                    (
                        cast,
                        sun_view_projection_snapped(cast, centre, radius, SHADOW_SNAP),
                    )
                } else {
                    // As the renderer holds it between its steps.
                    let sun = *held.insert(held_shadow_sun(held, sun));
                    let sun = Vec3::from_array(sun);
                    (
                        shadow_light_direction(sun),
                        sun_box_matrix(sun, Shadows::High, centre, radius),
                    )
                };
                (
                    seconds,
                    Sample {
                        light,
                        matrix,
                        centre,
                        radius,
                    },
                )
            })
            .collect();
        steps(&frames, shadow_map_size())
    }

    /// RENDER-01-71 (owner 2026-11-30, "shadows update visibly every second"):
    /// over ten seconds at 90 fps the shadow never stands longer than a few frames, at every
    /// speed, and never moves in a step an eye reads as a jump. The rounding it had held it for
    /// half a second and then jumped.
    #[test]
    fn the_shadow_glides_in_steps_under_half_a_texel() {
        for hour in [8.0, 12.0, 17.0] {
            let old = run(hour, 1.0, true);
            println!("until shadow26, {hour} h, 1x: {old:?}");
            assert!(old.longest_still_seconds > 0.3, "{old:?}");
            assert!(old.max_degrees > 0.08, "{old:?}");
            for speed in [0.5, 1.0, 3.0] {
                let now = run(hour, speed, false);
                println!("now, {hour} h, {speed}x: {now:?}");
                // The box's own step and what the sun turns past it within a frame (about
                // 0.21 degrees a second at the game's pace).
                let per_frame = 0.4 * speed as f32 / FPS as f32;
                assert!(
                    now.max_degrees < 0.01 + per_frame,
                    "{hour} {speed}: {now:?}"
                );
                assert!(now.longest_still_seconds < 0.13, "{hour} {speed}: {now:?}");
                let cm = 1.6 + 0.4 * speed as f32;
                assert!(now.max_shadow_cm < cm, "{hour} {speed}: {now:?}");
            }
            // A texel under the view's middle turns by a fraction of itself (the grid hangs on
            // a point near the view, not on the map's origin).
            let now = run(hour, 1.0, false);
            assert!(now.max_texel_phase < 0.25, "{hour}: {now:?}");
        }
    }

    /// A held game does not move the shadow at all.
    #[test]
    fn a_held_frame_leaves_the_shadow_where_it_is() {
        let day = sf_game::daytime::day_fraction_between(1_234, 0.4);
        let sun = Vec3::from_array(SceneLight::at_day_fraction(day).0.sun_dir);
        let at = || sun_box_matrix(sun, Shadows::High, Vec3::new(10.0, 0.0, 10.0), 56.0);
        assert_eq!(at(), at());
    }

    /// A camera that moves moves the box in whole texels: the grid stays on the world.
    #[test]
    fn a_moving_camera_moves_the_box_in_whole_texels() {
        let sun = Vec3::new(0.5, 0.6, 0.0).normalize_or(Vec3::Y);
        let probe = Vec3::new(280.0, 20.0, 412.0);
        let phase = |x: f32| {
            let centre = Vec3::new(x, 20.0, 410.0);
            let sample = Sample {
                light: sun,
                matrix: sun_box_matrix(sun, Shadows::High, centre, 56.0),
                centre,
                radius: 56.0,
            };
            sample.texel_phase(probe, shadow_map_size() as f32)
        };
        let (ax, ay) = phase(265.0);
        for k in 1..30 {
            // Inside one anchor cell (256..320).
            let (bx, by) = phase(265.0 + k as f32 * 1.7);
            let off = |a: f32, b: f32| {
                let d = (a - b).abs();
                d.min(1.0 - d)
            };
            assert!(
                off(ax, bx) < 0.02 && off(ay, by) < 0.02,
                "{k}: {ax} {ay} {bx} {by}"
            );
        }
    }

    /// RENDER-01-70 (owner 2026-11-30, "ground shadows are too soft"): across a straight edge
    /// the ground's taps go from 10 % to 90 % over the original's own width, about 3.4 texels
    /// of its map. The two rings they replaced spanned 6.3.
    #[test]
    fn the_ground_taps_draw_the_originals_edge_width() {
        let taps = crate::shaders::GROUND_TAPS_ALL;
        let mut total = 0.0;
        let mut count = 0.0;
        for degrees in (0..360).step_by(5) {
            let (sin, cos) = (degrees as f32).to_radians().sin_cos();
            let mut across: Vec<f32> = taps.iter().map(|t| t[0] * cos + t[1] * sin).collect();
            across.sort_by(f32::total_cmp);
            // The 2nd and the 15th of 16: where the cover passes 10 % and 90 %.
            if let (Some(low), Some(high)) = (across.get(1), across.get(14)) {
                total += high - low;
                count += 1.0;
            }
        }
        let texels = total / count;
        println!("the ground edge, 10..90 %: {texels:.2} original texels");
        assert!((3.0..3.7).contains(&texels), "{texels}");
        for focus in [15.0_f32, 20.0, 30.0, 45.0] {
            let half = crate::gpu::standard_shadow_half(focus);
            let texel = crate::gpu::original_shadow_texel_world(half);
            assert!((texel - 2.0 * (focus + 7.0) / 1024.0).abs() < 1e-6);
            println!("focus {focus} m: edge {:.1} cm", texels * texel * 100.0);
        }
        let terrain = crate::shaders::terrain_source();
        assert!(
            terrain.contains("GROUND_SHADOW_TAPS[k] * texel"),
            "the taps in original texels"
        );
        assert!(terrain.contains("let texel = frame.reflection.w;"));
    }
}

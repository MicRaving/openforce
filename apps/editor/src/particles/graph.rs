// SPDX-License-Identifier: GPL-3.0-or-later
//! The particle editor's track curves: a track's value over its parameter, with its keyframes and
//! its two ends draggable.
//!
//! A track's parameter is the engine's own ([`sf_render::effects::movie::parameter`]): the timing's
//! range, play mode, curve and clock turn the effect's clock into `0..=1`, and the track's kind
//! turns that into a value. The graph plots that value against the parameter:
//!
//! * a **float** track its value, a **colour** track its luminance, a **translation** or **scale**
//!   the length of the vector, a **rotation** its angle in degrees;
//! * a **path table** its keyframes, joined the way the engine joins them ([`table_at`]: from
//!   `(0, 0)` to the first point, straight lines between, level after the last).
//!
//! What the graph changes: a table's keyframes (drag a point; the ends' parameter stays inside
//! `0..=1` and the points stay sorted), and the two ends of a ranged track (drag the left or right
//! handle up and down). The range, play mode, curve and clock are numbers in the parameter panel;
//! the graph's job is to make the shape of the motion visible while it is edited.

use egui::{Pos2, Rect, Sense, Stroke};

use sf_render::effects::movie::{parameter, Moment, Track, TrackKind};

/// How many points a curve is sampled at (a pixel column per point at the usual panel width).
pub const SAMPLES: usize = 160;

/// A curve's value range, as the graph draws it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axes {
    pub min: f32,
    pub max: f32,
}

impl Axes {
    /// The range of a track's values: a float track's ends, a colour's luminance, a vector's
    /// length, a table's values. A flat track gets a range around it, so its line is not on the
    /// frame.
    pub fn of(track: &Track) -> Axes {
        let (mut low, mut high) = match &track.kind {
            TrackKind::Float { from, to } => (from.min(*to), from.max(*to)),
            TrackKind::Colour { from, to } => (
                luminance(*from).min(luminance(*to)),
                luminance(*from).max(luminance(*to)),
            ),
            TrackKind::Translation { from, to } | TrackKind::Scale { from, to } => (
                length(*from).min(length(*to)),
                length(*from).max(length(*to)),
            ),
            TrackKind::Rotation { from, to, .. } => {
                (angle(*from).min(angle(*to)), angle(*from).max(angle(*to)))
            }
            TrackKind::Table { points } => {
                let mut low = 0.0f32;
                let mut high = 0.0f32;
                for (_, value) in points {
                    low = low.min(*value);
                    high = high.max(*value);
                }
                (low, high)
            }
            TrackKind::Choose | TrackKind::Other | TrackKind::Sound { .. } => (0.0, 1.0),
        };
        if !(low.is_finite() && high.is_finite()) {
            return Axes { min: 0.0, max: 1.0 };
        }
        if (high - low).abs() < 1e-5 {
            low -= 0.5;
            high += 0.5;
        }
        Axes {
            min: low,
            max: high,
        }
    }

    /// The y position of `value` in `rect` (0 at the bottom).
    pub fn y_of(&self, rect: Rect, value: f32) -> f32 {
        let span = (self.max - self.min).max(1e-6);
        let t = ((value - self.min) / span).clamp(0.0, 1.0);
        rect.bottom() - t * rect.height()
    }

    /// The value at the y position `y` in `rect`.
    pub fn value_of(&self, rect: Rect, y: f32) -> f32 {
        let height = rect.height().max(1e-6);
        let t = ((rect.bottom() - y) / height).clamp(0.0, 1.0);
        self.min + t * (self.max - self.min)
    }
}

/// A path table's value at `x`, the rule of `sf_render::effects::movie::table_value`
/// (EFFECT-01-04): from `(0, 0)` to the first point, straight lines between the points, level
/// after the last.
pub fn table_at(points: &[(f32, f32)], x: f32) -> f32 {
    let (mut x0, mut y0) = (0.0f32, 0.0f32);
    for (px, py) in points {
        if x < *px {
            let span = px - x0;
            return if span != 0.0 {
                (x - x0) / span * (py - y0) + y0
            } else {
                *py
            };
        }
        (x0, y0) = (*px, *py);
    }
    y0
}

/// A track's value at the parameter `t` (`0..=1`), as the graph's y axis reads it.
pub fn value_at(track: &Track, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match &track.kind {
        TrackKind::Float { from, to } => from + (to - from) * t,
        TrackKind::Colour { from, to } => luminance(lerp4(*from, *to, t)),
        TrackKind::Translation { from, to } | TrackKind::Scale { from, to } => {
            length(lerp3(*from, *to, t))
        }
        TrackKind::Rotation { from, to, .. } => {
            let a = angle(*from);
            let b = angle(*to);
            a + (b - a) * t
        }
        TrackKind::Table { points } => table_at(points, t),
        TrackKind::Choose | TrackKind::Other | TrackKind::Sound { .. } => t,
    }
}

/// The curve the graph draws: `samples + 1` points over the parameter `0..=1`.
pub fn curve(track: &Track, samples: usize) -> Vec<(f32, f32)> {
    let samples = samples.max(2);
    (0..=samples)
        .map(|index| {
            let t = index as f32 / samples as f32;
            (t, value_at(track, t))
        })
        .collect()
}

/// The track's parameter at `now` seconds of the effect, for the readout under the graph (`None`
/// while the track's clock has not started or has run out).
pub fn parameter_now(track: &Track, tracks: &[Track], now: f32, duration: f32) -> Option<f32> {
    let moment = Moment {
        now,
        begin: 0.0,
        end: duration,
        power: 1.0,
        index: 0,
        count: 1,
        size: 1.0,
        seed: 0.0,
    };
    let p = parameter(tracks, track, &moment);
    (p >= 0.0).then_some(p)
}

/// Move one keyframe of a path table: the time stays inside `0..=1` and the points stay sorted
/// (a point dragged past its neighbour takes the neighbour's place). Returns whether anything
/// moved.
pub fn drag_keyframe(points: &mut [(f32, f32)], index: usize, time: f32, value: f32) -> bool {
    let Some(point) = points.get(index).copied() else {
        return false;
    };
    let target = (time.clamp(0.0, 1.0), value);
    if (point.0 - target.0).abs() < 1e-6 && (point.1 - target.1).abs() < 1e-6 {
        return false;
    }
    if let Some(slot) = points.get_mut(index) {
        *slot = target;
    }
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    true
}

/// Add a keyframe to a path table at `(time, value)`; a time that is already a keyframe replaces
/// its value (the engine's `AddValue` does the same, EFFECT-01-04).
pub fn add_keyframe(points: &mut Vec<(f32, f32)>, time: f32, value: f32) {
    let time = time.clamp(0.0, 1.0);
    match points.binary_search_by(|point| point.0.total_cmp(&time)) {
        Ok(index) => {
            if let Some(point) = points.get_mut(index) {
                point.1 = value;
            }
        }
        Err(index) => points.insert(index, (time, value)),
    }
}

/// The graph: the curve, the axes' grid and the draggable handles. Returns whether a drag changed
/// `track`.
pub fn plot(ui: &mut egui::Ui, track: &mut Track, height: f32) -> bool {
    let width = ui.available_width().max(120.0);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, height.max(60.0)), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, crate::ui::style::EMBER_FORGE.bg0);
    painter.rect_stroke(
        rect,
        2.0,
        Stroke::new(1.0, crate::ui::style::EMBER_FORGE.line),
        egui::StrokeKind::Inside,
    );
    let axes = Axes::of(track);
    // Three horizontal guides (bottom, middle, top) with their values.
    for (t, value) in [
        (0.0, axes.min),
        (0.5, (axes.min + axes.max) * 0.5),
        (1.0, axes.max),
    ] {
        let y = rect.bottom() - t * rect.height();
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(1.0, crate::ui::style::EMBER_FORGE.bg2),
        );
        painter.text(
            Pos2::new(rect.left() + 4.0, y - 2.0),
            egui::Align2::LEFT_BOTTOM,
            format!("{value:.2}"),
            egui::FontId::proportional(9.0),
            crate::ui::style::EMBER_FORGE.dim,
        );
    }
    let x_of = |t: f32| rect.left() + t.clamp(0.0, 1.0) * rect.width();
    // The curve.
    let points: Vec<Pos2> = curve(track, SAMPLES)
        .into_iter()
        .map(|(t, value)| Pos2::new(x_of(t), axes.y_of(rect, value)))
        .collect();
    painter.add(egui::Shape::line(
        points,
        Stroke::new(1.5, crate::ui::style::EMBER_FORGE.blue),
    ));

    let mut changed = false;
    let pointer = response.interact_pointer_pos();
    match &mut track.kind {
        TrackKind::Table { points } => {
            for (time, value) in points.clone().into_iter() {
                let at = Pos2::new(x_of(time), axes.y_of(rect, value));
                let handle = Rect::from_center_size(at, egui::vec2(9.0, 9.0));
                let hovered = pointer.is_some_and(|p| handle.contains(p));
                painter.circle_filled(
                    at,
                    4.0,
                    if hovered {
                        crate::ui::style::EMBER_FORGE.accent_light
                    } else {
                        crate::ui::style::EMBER_FORGE.accent
                    },
                );
            }
            if let (Some(position), true) = (pointer, response.dragged()) {
                // The nearest keyframe to the press takes the drag.
                if let Some((index, _)) = points
                    .iter()
                    .enumerate()
                    .map(|(index, (time, value))| {
                        let at = Pos2::new(x_of(*time), axes.y_of(rect, *value));
                        (index, at.distance(position))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                {
                    let time = (position.x - rect.left()) / rect.width().max(1.0);
                    let value = axes.value_of(rect, position.y);
                    changed |= drag_keyframe(points, index, time, value);
                }
            }
        }
        TrackKind::Float { from, to } => {
            for (at_x, value) in [(rect.left(), *from), (rect.right(), *to)] {
                let at = Pos2::new(at_x, axes.y_of(rect, value));
                painter.circle_filled(at, 4.0, crate::ui::style::EMBER_FORGE.accent);
            }
            if let (Some(position), true) = (pointer, response.dragged()) {
                let left = position.x < rect.center().x;
                let value = axes.value_of(rect, position.y);
                if left && (value - *from).abs() > 1e-6 {
                    *from = value;
                    changed = true;
                } else if !left && (value - *to).abs() > 1e-6 {
                    *to = value;
                    changed = true;
                }
            }
        }
        TrackKind::Translation { from, to } | TrackKind::Scale { from, to } => {
            if let (Some(position), true) = (pointer, response.dragged()) {
                let left = position.x < rect.center().x;
                let value = axes.value_of(rect, position.y);
                // Dragging the end moves the vector along its own direction (its length is what
                // the graph shows); a zero vector is left alone.
                if left && length(*from) > 1e-6 {
                    let k = (value / length(*from)).clamp(0.0, 20.0);
                    *from = (*from).map(|v| v * k);
                    changed = true;
                } else if !left && length(*to) > 1e-6 {
                    let k = (value / length(*to)).clamp(0.0, 20.0);
                    *to = (*to).map(|v| v * k);
                    changed = true;
                }
            }
        }
        _ => {}
    }
    // Where the effect's clock is (the host draws a play line when it plays).
    changed
}

fn luminance(colour: [f32; 4]) -> f32 {
    0.299 * colour[0] + 0.587 * colour[1] + 0.114 * colour[2]
}

fn length(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// A rotation's angle in degrees (from the quaternion's `w`).
fn angle(q: [f32; 4]) -> f32 {
    let w = q[0].clamp(-1.0, 1.0);
    2.0 * w.acos().to_degrees()
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

/// The word a play mode, a curve or a clock is shown by (the panel's labels).
pub fn play_label(play: sf_render::effects::movie::Play) -> &'static str {
    use sf_render::effects::movie::Play;
    match play {
        Play::Once => "once",
        Play::Looped => "repeated",
        Play::Bounce => "back and forth",
        Play::Clamped => "held at both ends",
        Play::Stretched => "stretched",
        Play::Continuous => "continuous",
    }
}

/// The word a curve is shown by, with what it does in the engine's units.
pub fn shape_label(shape: sf_render::effects::movie::Shape) -> &'static str {
    use sf_render::effects::movie::Shape;
    match shape {
        Shape::Linear => "straight",
        Shape::Cosine => "eased (cosine)",
        Shape::Sine => "overshooting (sine)",
        Shape::Parabola => "accelerating (square)",
        Shape::NegParabola => "slowing (inverse square)",
        Shape::Random => "random",
    }
}

/// The word a clock is shown by.
pub fn dim_label(dim: sf_render::effects::movie::Dim) -> &'static str {
    use sf_render::effects::movie::Dim;
    match dim {
        Dim::Time => "seconds since the effect began",
        Dim::Particle => "the particle's index",
        Dim::Power => "the effect's power",
        Dim::TimeToEnd => "seconds to the effect's end",
        Dim::TimeScaled => "the effect's progress",
        Dim::TimeAbsolute => "the world clock",
        Dim::Random => "a random value",
        Dim::TargetSize => "the target figure's size",
        Dim::Player => "the owner's colour",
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
    use sf_render::effects::movie::{Play, Shape, Timing, Trail};

    fn table(points: Vec<(f32, f32)>) -> Track {
        Track {
            kind: TrackKind::Table { points },
            timing: Timing::default(),
        }
    }

    #[test]
    fn a_path_table_is_joined_the_way_the_engine_joins_it() {
        let points = vec![(0.25, 0.5), (0.75, 1.5)];
        assert_eq!(
            table_at(&points, 0.0),
            0.0,
            "from the origin to the first point"
        );
        assert!((table_at(&points, 0.25) - 0.5).abs() < 1e-6);
        assert!(
            (table_at(&points, 0.5) - 1.0).abs() < 1e-6,
            "halfway between"
        );
        assert!(
            (table_at(&points, 1.0) - 1.5).abs() < 1e-6,
            "level after the last"
        );
        assert_eq!(
            table_at(&[], 0.4),
            0.0,
            "an empty table is level at nothing"
        );
    }

    #[test]
    fn a_float_curve_runs_from_its_start_to_its_end() {
        let track = Track {
            kind: TrackKind::Float { from: 2.0, to: 6.0 },
            timing: Timing::default(),
        };
        let points = curve(&track, 8);
        assert_eq!(points.len(), 9);
        assert!((points[0].1 - 2.0).abs() < 1e-6);
        assert!((points[4].1 - 4.0).abs() < 1e-6);
        assert!((points[8].1 - 6.0).abs() < 1e-6);
        let axes = Axes::of(&track);
        assert_eq!((axes.min, axes.max), (2.0, 6.0));
    }

    #[test]
    fn a_colour_curve_is_its_luminance_and_a_rotation_its_degrees() {
        let colour = Track {
            kind: TrackKind::Colour {
                from: [1.0, 1.0, 1.0, 1.0],
                to: [0.0, 0.0, 0.0, 1.0],
            },
            timing: Timing::default(),
        };
        assert!((value_at(&colour, 0.0) - 1.0).abs() < 1e-5);
        assert!(value_at(&colour, 1.0).abs() < 1e-5);
        let rotation = Track {
            kind: TrackKind::Rotation {
                from: sf_render::effects::movie::axis_angle([0.0, 0.0, 1.0], 0.0),
                to: sf_render::effects::movie::axis_angle([0.0, 0.0, 1.0], std::f32::consts::PI),
                spin: sf_render::effects::movie::Spin::Near,
            },
            timing: Timing::default(),
        };
        assert!(
            (value_at(&rotation, 1.0) - 180.0).abs() < 0.5,
            "a half turn is 180 degrees, got {}",
            value_at(&rotation, 1.0)
        );
        assert!(value_at(&rotation, 0.0).abs() < 0.5);
    }

    #[test]
    fn a_dragged_keyframe_stays_sorted_and_inside_the_table() {
        let mut points = vec![(0.2, 0.0), (0.8, 1.0)];
        assert!(drag_keyframe(&mut points, 0, 0.5, 2.0));
        assert_eq!(points, vec![(0.5, 2.0), (0.8, 1.0)]);
        assert!(
            !drag_keyframe(&mut points, 0, 0.5, 2.0),
            "no move, no change"
        );
        // Past its neighbour: the order follows the time.
        drag_keyframe(&mut points, 0, 0.9, 3.0);
        assert_eq!(points[1], (0.9, 3.0));
        // Outside the parameter: clamped, not dropped.
        drag_keyframe(&mut points, 0, -1.0, 0.0);
        assert_eq!(points[0].0, 0.0);
        assert!(!drag_keyframe(&mut points, 9, 0.5, 0.5));
    }

    #[test]
    fn a_keyframe_at_a_time_already_in_the_table_replaces_its_value() {
        let mut points = vec![(0.5, 1.0)];
        add_keyframe(&mut points, 0.5, 4.0);
        assert_eq!(points, vec![(0.5, 4.0)]);
        add_keyframe(&mut points, 1.5, 2.0);
        assert_eq!(points, vec![(0.5, 4.0), (1.0, 2.0)]);
    }

    #[test]
    fn the_axes_map_a_value_to_the_pixel_and_back() {
        let axes = Axes {
            min: -2.0,
            max: 4.0,
        };
        let rect = Rect::from_min_size(Pos2::new(10.0, 20.0), egui::vec2(200.0, 100.0));
        let y = axes.y_of(rect, 1.0);
        assert!((axes.value_of(rect, y) - 1.0).abs() < 1e-4);
        assert!((axes.y_of(rect, -2.0) - rect.bottom()).abs() < 1e-4);
        assert!((axes.y_of(rect, 4.0) - rect.top()).abs() < 1e-4);
        // A flat track gets a range around it.
        let flat = Track {
            kind: TrackKind::Float { from: 1.0, to: 1.0 },
            timing: Timing::default(),
        };
        let axes = Axes::of(&flat);
        assert!(axes.max > axes.min);
    }

    #[test]
    fn the_graph_draws_headless() {
        let ctx = egui::Context::default();
        let mut track = table(vec![(0.2, 0.0), (0.6, 1.0)]);
        let mut last = true;
        let mut drawn = 0usize;
        for _ in 0..2 {
            let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| {
                ctx.root_ui(|ui| {
                    last = plot(ui, &mut track, 90.0);
                });
            });
            drawn = drawn.max(output.shapes.len());
            output.textures_delta.clear();
        }
        assert!(drawn > 0, "the graph draws its frame, grid and curve");
        assert!(!last, "a frame without input changes nothing");
    }

    #[test]
    fn labels_are_words_not_numbers() {
        assert_eq!(play_label(Play::Looped), "repeated");
        assert_eq!(shape_label(Shape::Cosine), "eased (cosine)");
        assert!(dim_label(sf_render::effects::movie::Dim::Time).contains("seconds"));
    }

    #[test]
    fn the_parameter_of_a_time_track_follows_the_effect_clock() {
        let track = Track {
            kind: TrackKind::Float { from: 0.0, to: 1.0 },
            timing: Timing {
                start: 0.0,
                end: 2.0,
                ..Timing::default()
            },
        };
        let tracks = vec![track.clone()];
        let p = parameter_now(&track, &tracks, 1.0, 2.0).expect("on the clock");
        assert!((p - 0.5).abs() < 1e-5);
        // A trail is not part of the effect's own clock reading.
        let mut trailed = track.clone();
        trailed.timing.trail = Trail::Constant(1.0);
        let tracks = vec![trailed.clone()];
        let p = parameter_now(&trailed, &tracks, 2.0, 2.0).expect("on the clock");
        assert!(p > 0.99);
    }
}

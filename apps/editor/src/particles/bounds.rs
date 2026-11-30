// SPDX-License-Identifier: GPL-3.0-or-later
//! Framing the preview: where the effect is actually drawn, measured from what the renderer's own
//! evaluation emits, so the camera can fill the view with the burst.
//!
//! **Measured, not derived.** The first version of this module read the translation and scale
//! tracks of each object. That is wrong for the shipped effects: a track's value is applied inside
//! its parents' frames, and those frames carry scale and rotation (the shipped fire burst's root
//! object scales the whole tree to a tenth, and a sub-object turns it a quarter turn), so a
//! track's own numbers say little about where a particle lands. [`drawn`] instead runs
//! [`sf_render::effects::evaluate`] over the effect's length, with the placement the preview
//! uses, and takes the box around every billboard, mesh and decal it emits.
//!
//! * A billboard is a sphere around its centre of its half-width: [`BILLBOARD_HALF_EXTENT`] (the
//!   shipped particle quads are two units across; `effect_spell_smoke` measures 1.999) times the
//!   width the evaluation reports (the frame's scale).
//! * A mesh or a decal is a sphere around its frame's origin of half its largest axis length.
//!
//! **The bounding radius is not used.** [`sf_render::effects::library::EffectObject::radius`] is
//! what the scripts read through `GetBoundingRadius`; the evaluator never places or draws a
//! particle with it (a flown object carries 130 units of it).
//!
//! **Flight.** A flown object (the `AIM`, `PROJECTILE` or `SPAN` restrictions) travels from a
//! source placement to its target. The preview supplies a caster for such effects (see
//! [`has_flight`]) and passes it as `source`; the box then holds the whole flight. Without a
//! source the flown object is drawn where its own tracks put it.
//!
//! The positions are converted from the game's space (z up) to the renderer's (y up) the way the
//! effect pass does: y and z swap.
//!
//! [`framed_distance`] turns a radius into a camera distance: the sphere fills [`FRAME_FILL`] of
//! the view's smaller half-extent.

use sf_render::effects::eval::Draw;
use sf_render::effects::{evaluate, EffectInstance, Emitted, Placement};

use super::doc::FxDoc;

/// The smallest radius, world units: a still effect is framed at least this large.
pub const MIN_RADIUS: f32 = 0.1;
/// The share of the view the effect's radius fills (`0..=1`).
pub const FRAME_FILL: f32 = 0.7;
/// The closest and the farthest the orbit camera may be, world units.
pub const MIN_DISTANCE: f32 = 0.5;
/// See [`MIN_DISTANCE`].
pub const MAX_DISTANCE: f32 = 200.0;
/// How many moments across the effect's length are measured (a 5.5 s effect is then measured
/// about every tenth of a second).
const SAMPLES: usize = 64;
/// A billboard's half-width at the evaluation's reported width 1, world units: the shipped
/// particle billboards are two units across.
const BILLBOARD_HALF_EXTENT: f32 = 1.0;

/// Where an effect is drawn over its whole length, in the renderer's space (y up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drawn {
    /// The middle of the box around everything drawn.
    pub centre: [f32; 3],
    /// Half the box's diagonal: the sphere around `centre` that holds everything drawn.
    pub radius: f32,
    /// The lowest point drawn (renderer y), so the ground can sit below it.
    pub lowest: f32,
    /// The moment (seconds) at which the drawing is at its widest.
    pub peak: f32,
}

/// Whether any object of the effect is flown (the `AIM`, `PROJECTILE` or `SPAN` restrictions): it
/// needs a caster placement to be drawn along a line.
pub fn has_flight(doc: &FxDoc) -> bool {
    use sf_render::effects::library::restriction;
    doc.objects_in_tree().into_iter().any(|id| {
        doc.object(id).is_some_and(|object| {
            object.restriction & (restriction::AIM | restriction::PROJECTILE | restriction::SPAN)
                != 0
        })
    })
}

/// Where the drawing is at one sampled moment: the sphere around everything drawn then.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    /// Seconds into the effect.
    pub time: f32,
    /// The middle of the box around what is drawn at this moment (renderer space).
    pub centre: [f32; 3],
    /// Half the box's diagonal.
    pub radius: f32,
}

/// The drawing measured moment by moment, so the preview can frame each moment on its own: a
/// small burst fills the view while it burns instead of sitting in the middle of the box its
/// widest moment needs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    /// The moments at which something is drawn, in time order.
    pub moments: Vec<Moment>,
}

/// The colour alpha below which a particle is taken as not drawn when a moment is framed.
const VISIBLE_ALPHA: f32 = 0.05;
/// How many neighbouring samples either side a moment's radius looks at: the framing follows the
/// envelope of the drawing, so a particle that flickers out for one sample does not pump the
/// camera in and out.
const ENVELOPE: usize = 2;

impl Track {
    /// The framing at `time`: the centre and radius, interpolated between the measured moments
    /// (held before the first and after the last one), `None` when nothing is ever drawn.
    pub fn at(&self, time: f32) -> Option<([f32; 3], f32)> {
        let first = self.moments.first()?;
        let last = self.moments.last()?;
        if time <= first.time {
            return Some((first.centre, self.envelope(0)));
        }
        if time >= last.time {
            return Some((last.centre, self.envelope(self.moments.len() - 1)));
        }
        let after = self.moments.iter().position(|m| m.time >= time)?;
        let before = after.checked_sub(1)?;
        let (a, b) = (self.moments.get(before)?, self.moments.get(after)?);
        let span = (b.time - a.time).max(f32::EPSILON);
        let t = ((time - a.time) / span).clamp(0.0, 1.0);
        let mix = |x: f32, y: f32| x + (y - x) * t;
        let centre = [
            mix(a.centre[0], b.centre[0]),
            mix(a.centre[1], b.centre[1]),
            mix(a.centre[2], b.centre[2]),
        ];
        Some((centre, mix(self.envelope(before), self.envelope(after))))
    }

    /// The radius at sample `index`: the largest of it and its neighbours.
    fn envelope(&self, index: usize) -> f32 {
        let from = index.saturating_sub(ENVELOPE);
        let to = (index + ENVELOPE + 1).min(self.moments.len());
        self.moments
            .get(from..to)
            .unwrap_or(&[])
            .iter()
            .map(|m| m.radius)
            .fold(0.0, f32::max)
    }
}

/// Measure what `doc` draws when placed at `target` (flown from `source`, when there is one), or
/// `None` when it draws nothing at any sampled moment.
pub fn drawn(doc: &FxDoc, target: &Placement, source: Option<&Placement>) -> Option<Drawn> {
    measure(doc, target, source).map(|(drawn, _)| drawn)
}

/// [`drawn`] and the moment-by-moment [`Track`] it was taken from.
pub fn measure(
    doc: &FxDoc,
    target: &Placement,
    source: Option<&Placement>,
) -> Option<(Drawn, Track)> {
    let mut track = Track::default();
    let library = doc.to_library();
    let duration = doc.duration().max(0.1);
    let instance = EffectInstance {
        object: doc.root,
        key: 7,
        begin: 0.0,
        end: duration,
        power: 1.0,
        alpha: 1.0,
        kind: 0,
        line: 0,
        target: target.clone(),
        source: source.cloned(),
    };
    let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
    let mut any = false;
    let mut all_points: Vec<([f32; 3], f32)> = Vec::new();
    let mut widest = (0.0f32, 0.0f32);
    for step in 0..=SAMPLES {
        let now = duration * step as f32 / SAMPLES as f32;
        let mut emitted = Emitted::default();
        evaluate(&library, &instance, now, &|_, _| 0.0, &mut emitted);
        let (mut moment_low, mut moment_high) = ([f32::MAX; 3], [f32::MIN; 3]);
        let mut some = false;
        let mut points: Vec<([f32; 3], f32)> = Vec::new();
        for draw in &emitted.draws {
            let (position, half, alpha) = match draw {
                Draw::Billboard {
                    centre,
                    width,
                    height,
                    colour,
                    ..
                } => (
                    *centre,
                    width.max(*height) * BILLBOARD_HALF_EXTENT,
                    colour[3],
                ),
                Draw::Mesh { frame, colour, .. } | Draw::Decal { frame, colour, .. } => (
                    frame.pos,
                    0.5 * frame
                        .axis_length(0)
                        .max(frame.axis_length(1))
                        .max(frame.axis_length(2)),
                    colour[3],
                ),
            };
            let at = to_render(position);
            if !(at.iter().all(|v| v.is_finite()) && half.is_finite()) {
                continue;
            }
            any = true;
            all_points.push((at, half));
            if alpha > VISIBLE_ALPHA {
                points.push((at, half));
            }
            for k in 0..3 {
                let (Some(a), Some(b), Some(c), Some(d), Some(v)) = (
                    low.get_mut(k),
                    high.get_mut(k),
                    moment_low.get_mut(k),
                    moment_high.get_mut(k),
                    at.get(k),
                ) else {
                    continue;
                };
                *a = a.min(v - half);
                *b = b.max(v + half);
                // The moment's own box holds only what can be seen: a particle faded out (or
                // not yet in) does not push the camera away from the ones that are drawn.
                if alpha > VISIBLE_ALPHA {
                    some = true;
                    *c = c.min(v - half);
                    *d = d.max(v + half);
                }
            }
        }
        if some {
            let centre = [
                (moment_low[0] + moment_high[0]) * 0.5,
                (moment_low[1] + moment_high[1]) * 0.5,
                (moment_low[2] + moment_high[2]) * 0.5,
            ];
            let radius = sphere_radius(centre, &points);
            if radius > widest.0 {
                widest = (radius, now);
            }
            track.moments.push(Moment {
                time: now,
                centre,
                radius,
            });
        }
    }
    if !any {
        return None;
    }
    let centre = [
        (low[0] + high[0]) * 0.5,
        (low[1] + high[1]) * 0.5,
        (low[2] + high[2]) * 0.5,
    ];
    let drawn = Drawn {
        centre,
        radius: sphere_radius(centre, &all_points).max(MIN_RADIUS),
        lowest: low[1],
        peak: widest.1,
    };
    Some((drawn, track))
}

/// Game space (x, y, z up) to the renderer's (x, y up, z): y and z swap.
fn to_render(p: [f32; 3]) -> [f32; 3] {
    [p[0], p[2], p[1]]
}

/// The radius of the sphere around `centre` that holds every `(position, half size)` point: the
/// farthest point plus its own half size. The half diagonal of the box around them is not that:
/// a flat ring of radius R has a box diagonal of R * sqrt(2), so the camera framed it half as big
/// as it could have (the AreaHitFire ring filled about half of its share of the view).
fn sphere_radius(centre: [f32; 3], points: &[([f32; 3], f32)]) -> f32 {
    points
        .iter()
        .map(|(at, half)| {
            let d = [at[0] - centre[0], at[1] - centre[1], at[2] - centre[2]];
            (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() + half
        })
        .fold(0.0, f32::max)
}

/// The camera distance at which a sphere of `radius` around the camera's target fills
/// [`FRAME_FILL`] of the view, for a view whose vertical field of view is `fov_y_degrees` and
/// whose width over its height is `aspect`. The distance is kept inside
/// [`MIN_DISTANCE`]..=[`MAX_DISTANCE`].
pub fn framed_distance(radius: f32, fov_y_degrees: f32, aspect: f32) -> f32 {
    // Half the view's height at unit distance; a view narrower than it is square limits the frame.
    let half_height = (fov_y_degrees.to_radians() * 0.5).tan();
    let half_view = if aspect.is_finite() && aspect > 0.0 {
        half_height * aspect.min(1.0)
    } else {
        half_height
    };
    (radius.max(MIN_RADIUS) / (FRAME_FILL * half_view)).clamp(MIN_DISTANCE, MAX_DISTANCE)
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
    use sf_render::effects::library::{restriction, Element};
    use sf_render::effects::movie::{Frame, TrackKind};

    use super::super::doc::Role;

    fn origin() -> Placement {
        Placement::Point(Frame::at([0.0, 0.0, 0.0]))
    }

    /// A one-particle effect with a billboard and no transform of its own.
    fn bare() -> FxDoc {
        let mut doc = FxDoc::scratch("Bare", Some("effect_spell_flare"));
        doc.objects[0].radius = 130.0;
        doc.movies[0].transforms.clear();
        doc.movies[0].particles = 1;
        doc
    }

    fn travel(doc: &mut FxDoc, to: [f32; 3]) {
        doc.add_track(
            0,
            Role::Transform,
            TrackKind::Translation { from: [0.0; 3], to },
        );
    }

    #[test]
    fn a_burst_is_measured_where_it_is_drawn_in_the_renderers_space() {
        let mut doc = bare();
        // Game z is up: a travel of 6 along z is 6 up in the renderer.
        travel(&mut doc, [0.0, 0.0, 6.0]);
        let measured = drawn(&doc, &origin(), None).expect("it draws");
        assert!(measured.radius > 2.5, "radius {}", measured.radius);
        assert!(measured.centre[1] > 2.0, "centre {:?}", measured.centre);
        assert!(measured.centre[0].abs() < 1.0 && measured.centre[2].abs() < 1.0);
    }

    #[test]
    fn a_parents_scale_shrinks_what_a_child_track_draws() {
        // The shipped fire burst's shape: a root that scales the whole tree to a tenth. The
        // child's travel of 6 then draws 0.6 out, and the measure follows the drawing.
        let mut plain = bare();
        travel(&mut plain, [0.0, 0.0, 6.0]);
        let plain = drawn(&plain, &origin(), None).expect("it draws");

        let mut shrunk = FxDoc::scratch("Shrunk", None);
        shrunk.movies[0].transforms.clear();
        shrunk.movies[0].particles = 1;
        shrunk.add_track(
            0,
            Role::Transform,
            TrackKind::Scale {
                from: [0.1; 3],
                to: [0.1; 3],
            },
        );
        let child = shrunk.new_sub_object();
        if let Some(movie) = shrunk.movie_mut(child) {
            movie.particles = 1;
        }
        shrunk.add_element(child, Element::Billboard("effect_spell_flare".to_string()));
        shrunk.add_element(0, Element::Sub(child));
        shrunk.add_track(
            child,
            Role::Transform,
            TrackKind::Translation {
                from: [0.0; 3],
                to: [0.0, 0.0, 6.0],
            },
        );
        let shrunk = drawn(&shrunk, &origin(), None).expect("it draws");
        assert!(
            shrunk.radius < plain.radius * 0.3,
            "shrunk {} against plain {}",
            shrunk.radius,
            plain.radius
        );
    }

    #[test]
    fn a_flown_sub_object_with_a_big_bounding_radius_does_not_widen_the_frame() {
        let mut plain = bare();
        travel(&mut plain, [0.0, 0.0, 2.0]);
        let before = drawn(&plain, &origin(), None).expect("it draws");
        // The shipped flight shape: a flown sub-object with a 130-unit bounding radius.
        let flown = plain.new_sub_object();
        plain.objects[flown].radius = 130.0;
        plain.objects[flown].restriction = restriction::PROJECTILE;
        plain.add_element(0, Element::Sub(flown));
        let after = drawn(&plain, &origin(), None).expect("it draws");
        assert!(
            (after.radius - before.radius).abs() < 1e-3,
            "radius {} against {}",
            after.radius,
            before.radius
        );
    }

    #[test]
    fn a_flown_object_is_drawn_along_the_line_from_the_caster() {
        // A flown sub-object with a billboard of its own.
        let mut doc = FxDoc::scratch("Flown", None);
        doc.movies[0].transforms.clear();
        doc.movies[0].particles = 1;
        let flown = doc.new_sub_object();
        doc.objects[flown].restriction = restriction::PROJECTILE;
        doc.add_element(flown, Element::Billboard("effect_spell_flare".to_string()));
        doc.add_element(0, Element::Sub(flown));
        assert!(has_flight(&doc));
        assert!(!has_flight(&bare()));
        let still = drawn(&doc, &origin(), None).expect("it draws");
        // The caster stands 8 units behind the target (game y is horizontal).
        let caster = Placement::Point(Frame::at([0.0, -8.0, 0.0]));
        let flown_from = drawn(&doc, &origin(), Some(&caster)).expect("it draws");
        assert!(
            flown_from.radius > still.radius + 2.0,
            "flown {} against still {}",
            flown_from.radius,
            still.radius
        );
    }

    /// A burst that is small for most of its length and only grows at the end is framed small
    /// while it is small: the moment's radius stays far under the union's.
    #[test]
    fn a_small_moment_is_framed_on_its_own_not_on_the_union() {
        let mut doc = bare();
        doc.add_track(
            0,
            Role::Transform,
            TrackKind::Scale {
                from: [0.1; 3],
                to: [4.0; 3],
            },
        );
        let (union, track) = measure(&doc, &origin(), None).expect("it draws");
        let duration = doc.duration();
        let (_, early) = track.at(0.0).expect("an early moment");
        let (_, late) = track.at(duration).expect("a late moment");
        assert!(
            early < union.radius * 0.5,
            "the first moment ({early}) fills the view, not the union ({})",
            union.radius
        );
        assert!(
            late > early * 2.0,
            "the late moment is wider: {late} vs {early}"
        );
        // Between two measured moments the framing is interpolated, never outside them.
        let (_, middle) = track.at(duration * 0.5).expect("a middle moment");
        assert!(middle >= early.min(late) && middle <= early.max(late) + 1e-3);
        // An effect that draws nothing has no track.
        assert!(measure(&FxDoc::scratch("Empty", None), &origin(), None).is_none());
    }

    /// A flat ring is framed by its radius, not by the diagonal of the box around it.
    #[test]
    fn a_flat_ring_is_framed_by_its_radius() {
        let ring: Vec<([f32; 3], f32)> = (0..32)
            .map(|i| {
                let a = i as f32 / 32.0 * std::f32::consts::TAU;
                ([4.0 * a.cos(), 0.0, 4.0 * a.sin()], 0.3)
            })
            .collect();
        let radius = sphere_radius([0.0; 3], &ring);
        assert!((radius - 4.3).abs() < 1e-3, "radius {radius}");
        // The box's half diagonal would have said about 6.
        assert!(radius < 4.6);
    }

    #[test]
    fn an_effect_that_draws_nothing_has_no_frame() {
        let doc = FxDoc::scratch("Empty", None);
        assert!(drawn(&doc, &origin(), None).is_none());
    }

    #[test]
    fn the_peak_is_the_moment_the_drawing_is_widest() {
        let mut doc = bare();
        // A scale that grows over the second: the widest moment is its end.
        doc.add_track(
            0,
            Role::Transform,
            TrackKind::Scale {
                from: [0.1; 3],
                to: [2.0; 3],
            },
        );
        let measured = drawn(&doc, &origin(), None).expect("it draws");
        assert!(
            measured.peak > 0.8,
            "the widest moment is at {} s",
            measured.peak
        );
    }

    #[test]
    fn the_framed_sphere_fills_seventy_percent_of_the_height() {
        let radius = 3.0;
        for aspect in [16.0 / 9.0, 1.0, 0.5] {
            let distance = framed_distance(radius, 45.0, aspect);
            let half_height = distance * (45.0f32.to_radians() * 0.5).tan();
            let half_view = half_height * aspect.min(1.0);
            let fill = radius / half_view;
            assert!(
                (fill - FRAME_FILL).abs() < 1e-4,
                "aspect {aspect}: fill {fill}"
            );
        }
        // A still effect and a huge one stay inside the orbit's range.
        assert!(framed_distance(0.0, 45.0, 1.0) >= MIN_DISTANCE);
        assert!(framed_distance(1.0e6, 45.0, 1.0) <= MAX_DISTANCE);
    }

    /// The shipped fire burst, copied: measured where it is drawn. Prints the box and the peak
    /// moment for the capture. Skipped without the install.
    #[test]
    fn corpus_the_shipped_fire_burst_is_measured_where_it_is_drawn() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from)
        else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let Ok(library) = crate::spells::cues::load(&install, &db) else {
            println!("skip: the effect library does not load");
            return;
        };
        let Some(object) = library.named("FireBurst") else {
            println!("skip: the library has no FireBurst");
            return;
        };
        let Some(doc) = FxDoc::from_library(&library, object, "FireBurstCopy") else {
            println!("skip: the effect does not copy");
            return;
        };
        let (measured, track) = measure(&doc, &origin(), None).expect("the fire burst draws");
        println!("fire burst drawn: {measured:?}");
        for t in [0.0f32, 0.25, 0.5, 0.9, 2.0, 4.0] {
            println!("  at {t} s: {:?}", track.at(t));
        }
        assert!(
            measured.radius < 40.0,
            "the box is where it is drawn, not its 130-unit bounding radius: {measured:?}"
        );
    }
}

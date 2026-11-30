// SPDX-License-Identifier: GPL-3.0-or-later
//! The shape driver (FACE-02-04, G4): a [`LipTrack`] becomes weights of the ARKit shapes the
//! template face has.
//!
//! Everything here is **ours** - the original game has no facial animation. Three layers:
//!
//! - [`PoseLibrary`] reads `data/visemes.json`: one pose per mouth class, as a weighted
//!   combination of the ARKit shapes (and our four tongue shapes), with the jaw dial the class
//!   needs and the time its shapes take to arrive and to leave.
//! - [`weights_at`] and [`Curves`] blend the segments of a track by **dominance** (Cohen-Massaro):
//!   each class owns the mouth with its own magnitude (`strength` in the library), its dominance
//!   peaks in the middle of the sound and eases in and out around it, and a rounded class is half
//!   rounded before its onset, so rounding always leads the vowel it belongs to. A bilabial
//!   closure is widened if need be and forced to full `mouthClose`/`mouthPress`: a P that does not
//!   close is not a P. The jaw is JALI's independent dial - the class says how far it must open,
//!   the track's prosody channel says how far a loud or mumbled line opens it, and the larger one
//!   wins.
//! - [`face_at`] adds the rest of the face from pure functions of (time, seed, gaze target):
//!   blinks (`eyeBlink_L/R`, FACE-01's slots with the left lid leading), saccades and
//!   `eyeLook*` weights plus the eyeballs' own rotation, and brows on the emphasis channel.
//!
//! The shape names follow ARKit's set as ICT-FaceKit's `FaceXModel` (MIT) names it; the weights,
//! the dominance windows, the dials and every threshold below are ours.

use crate::blend::blink_at;
use crate::track::{Class, LipTrack};
use crate::v3::smoothstep;
use sf_core::error::{Error, ErrorKind, R};

/// The shape names the template face has, in the order ICT-FaceKit's `FaceXModel` lists them:
/// its 55 expression shapes, then the four tongue shapes FACE-02-01 adds (ICT has none). The
/// renderer's morph target order is this order; never renumber.
pub const SHAPES: [&str; N_SHAPES] = [
    "browDown_L",
    "browDown_R",
    "browInnerUp_L",
    "browInnerUp_R",
    "browOuterUp_L",
    "browOuterUp_R",
    "cheekPuff_L",
    "cheekPuff_R",
    "cheekRaiser_L",
    "cheekRaiser_R",
    "cheekSquint_L",
    "cheekSquint_R",
    "eyeBlink_L",
    "eyeBlink_R",
    "eyeLookDown_L",
    "eyeLookDown_R",
    "eyeLookIn_L",
    "eyeLookIn_R",
    "eyeLookOut_L",
    "eyeLookOut_R",
    "eyeLookUp_L",
    "eyeLookUp_R",
    "eyeSquint_L",
    "eyeSquint_R",
    "eyeWide_L",
    "eyeWide_R",
    "jawForward",
    "jawLeft",
    "jawOpen",
    "jawRight",
    "mouthClose",
    "mouthDimple_L",
    "mouthDimple_R",
    "mouthFrown_L",
    "mouthFrown_R",
    "mouthFunnel",
    "mouthLeft",
    "mouthLowerDown_L",
    "mouthLowerDown_R",
    "mouthPress_L",
    "mouthPress_R",
    "mouthPucker",
    "mouthRight",
    "mouthRollLower",
    "mouthRollUpper",
    "mouthShrugLower",
    "mouthShrugUpper",
    "mouthSmile_L",
    "mouthSmile_R",
    "mouthStretch_L",
    "mouthStretch_R",
    "mouthUpperUp_L",
    "mouthUpperUp_R",
    "noseSneer_L",
    "noseSneer_R",
    "tongueTipUp",
    "tongueTipOut",
    "tongueBackUp",
    "tongueOut",
];

/// How many shapes there are (keep in step with [`SHAPES`]).
pub const N_SHAPES: usize = 59;

/// A rounded class's rounding starts this long before its onset in the worst case (ours), and it
/// is half rounded [`HALF_LEAD`] before the onset whatever the sound's length: that is the
/// measured rounding anticipation, and it is what makes the lips lead the vowel.
pub const ROUND_RISE: f32 = 0.14;
/// Half of a rounded class's rounding is there this long before its onset (ours).
pub const HALF_LEAD: f32 = 0.12;
/// No attack is stretched further back than this (ours: a gesture older than 300 ms is no longer
/// anticipation but a resting position).
pub const RISE_CAP: f32 = 0.30;
/// Half the track's frame: the dominance holds its peak over this either side of a sound's
/// middle, so a 60 ms vowel is sampled at full at 50 Hz (ours).
pub const PEAK_PLATEAU: f32 = 0.01;
/// The shares of the blended classes are raised to this power (ours): a class that holds 57 % of
/// the dominance takes 78 % of the mouth, so a vowel next to a closing consonant keeps its own
/// shape instead of averaging itself away. Two classes at equal dominance still blend half and
/// half, and the windows (not this exponent) keep the motion smooth.
pub const BLEND_SHARE_POWER: f32 = 4.0;
/// A closure is widened to at least this long, so its dominance reaches 1 and the lips really
/// meet (ours: a bilabial held for 20 ms is invisible at 50 Hz).
pub const MIN_CLOSURE: f32 = 0.05;
/// Share of `mouthClose` above which the closure is forced shut.
const FORCE_CLOSE: f32 = 0.5;
/// A stressed open vowel flicks this much `mouthSmile` and `cheekSquint` (ours).
pub const STRESS_SMILE: f32 = 0.12;
/// The same for `cheekSquint`.
pub const STRESS_CHEEK: f32 = 0.10;
/// How much of the emphasis channel the brows follow (ours).
pub const BROW_EMPHASIS: f32 = 0.55;
/// A closure takes the jaw down by this share of its own weight (ours).
pub const CLOSURE_JAW: f32 = 1.0;
/// The left lid shuts this much before the right (ours: a lid asymmetry of one frame).
pub const EYE_LEAD: f32 = 0.015;
/// How long the eyes take to reach a new fixation (ours: 20-40 ms saccades).
pub const SACCADE: f32 = 0.035;
/// A fixation lasts this long before the eyes dart again (ours: 0.3-2 s fixations).
pub const GAZE_SLOT: f32 = 0.45;
/// The most the eyeballs turn from straight ahead, radians (ours: +-32 degrees).
pub const GAZE_MAX: f32 = 0.55;
/// A fixation's small dart away from the target, radians (ours).
pub const GAZE_JITTER: f32 = 0.06;

/// The index of a shape name, `None` when the template has no such shape.
pub fn shape_index(name: &str) -> Option<usize> {
    SHAPES.iter().position(|s| *s == name)
}

/// The indices this driver needs, resolved once when the library is read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Ids {
    jaw_open: usize,
    mouth_close: usize,
    press: [usize; 2],
    smile: [usize; 2],
    cheek: [usize; 2],
    brow_inner: [usize; 2],
    brow_outer: [usize; 2],
    blink: [usize; 2],
    look_out: [usize; 2],
    look_in: [usize; 2],
    look_up: [usize; 2],
    look_down: [usize; 2],
    /// The shapes that are rounding (funnel and pucker): the only ones a rounded class
    /// anticipates with.
    rounding: [usize; 2],
}

impl Ids {
    /// Resolve the names [`SHAPES`] is known to contain; an absent name would be a bug in the
    /// table above, so it falls back to shape 0 rather than failing at runtime.
    fn resolve() -> Self {
        let i = |n: &str| shape_index(n).unwrap_or(0);
        Self {
            jaw_open: i("jawOpen"),
            mouth_close: i("mouthClose"),
            press: [i("mouthPress_L"), i("mouthPress_R")],
            smile: [i("mouthSmile_L"), i("mouthSmile_R")],
            cheek: [i("cheekSquint_L"), i("cheekSquint_R")],
            brow_inner: [i("browInnerUp_L"), i("browInnerUp_R")],
            brow_outer: [i("browOuterUp_L"), i("browOuterUp_R")],
            blink: [i("eyeBlink_L"), i("eyeBlink_R")],
            look_out: [i("eyeLookOut_L"), i("eyeLookOut_R")],
            look_in: [i("eyeLookIn_L"), i("eyeLookIn_R")],
            look_up: [i("eyeLookUp_L"), i("eyeLookUp_R")],
            look_down: [i("eyeLookDown_L"), i("eyeLookDown_R")],
            rounding: [i("mouthFunnel"), i("mouthPucker")],
        }
    }
}

/// A full set of shape weights (0..1), indexed like [`SHAPES`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Weights([f32; N_SHAPES]);

impl Default for Weights {
    fn default() -> Self {
        Self([0.0; N_SHAPES])
    }
}

impl Weights {
    /// The weight of one shape by name (0 when the template does not have it).
    pub fn get(&self, name: &str) -> f32 {
        shape_index(name)
            .and_then(|i| self.0.get(i))
            .copied()
            .unwrap_or(0.0)
    }

    /// Set one shape's weight by name; `false` when the name is not a template shape.
    pub fn set(&mut self, name: &str, v: f32) -> bool {
        match shape_index(name).and_then(|i| self.0.get_mut(i)) {
            Some(w) => {
                *w = v.clamp(0.0, 1.0);
                true
            }
            None => false,
        }
    }

    /// The weight at a shape index, 0 when out of range.
    pub fn at(&self, index: usize) -> f32 {
        self.0.get(index).copied().unwrap_or(0.0)
    }

    /// Add to one shape, holding the result to 0..1.
    fn add(&mut self, index: usize, v: f32) {
        if let Some(w) = self.0.get_mut(index) {
            *w = (*w + v).clamp(0.0, 1.0);
        }
    }

    /// Every weight (the renderer's upload order).
    pub fn as_slice(&self) -> &[f32] {
        &self.0
    }
}

/// One class's pose (a row of `data/visemes.json`).
#[derive(Clone, Debug, PartialEq)]
pub struct ClassPose {
    pub class: Class,
    /// The jaw dial the class asks for (0..1).
    pub jaw: f32,
    /// The class's dominance magnitude (ours, relative): how much of the mouth it owns.
    pub strength: f32,
    /// Seconds the shapes take to arrive.
    pub rise: f32,
    /// Seconds they take to leave.
    pub fall: f32,
    /// `(shape index, weight)` at full articulation, sorted by index.
    pub shapes: Vec<(usize, f32)>,
}

/// The pose library: one pose per mouth class.
#[derive(Clone, Debug, PartialEq)]
pub struct PoseLibrary {
    poses: Vec<ClassPose>,
    ids: Ids,
    fallback: ClassPose,
}

impl PoseLibrary {
    /// The library shipped with the game (`data/visemes.json`), validated.
    pub fn builtin() -> R<Self> {
        Self::parse(include_str!("../data/visemes.json"))
    }

    /// Read a library from JSON. Every class must appear once, every shape name must be a
    /// template shape and every number must be in range; anything else is refused, so a tuning
    /// mistake is a load error rather than a strange face.
    pub fn parse(json: &str) -> R<Self> {
        let root: serde_json::Value = serde_json::from_str(json)
            .map_err(|e| Error::new(ErrorKind::Parse).context(format!("visemes: {e}")))?;
        let version = root.get("version").and_then(serde_json::Value::as_u64);
        if version != Some(1) {
            return Err(bad(format!("visemes: version {version:?}, expected 1")));
        }
        let entries = root
            .get("classes")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| bad("visemes: no classes array"))?;
        if entries.len() != Class::ALL.len() {
            return Err(bad(format!(
                "visemes: {} classes, expected {}",
                entries.len(),
                Class::ALL.len()
            )));
        }
        let mut poses = Vec::with_capacity(Class::ALL.len());
        for class in Class::ALL {
            let e = entries
                .iter()
                .find(|e| e.get("class").and_then(serde_json::Value::as_str) == Some(class.label()))
                .ok_or_else(|| bad(format!("visemes: class {} missing", class.label())))?;
            let number = |key: &str, lo: f32, hi: f32| -> R<f32> {
                let v = e
                    .get(key)
                    .and_then(serde_json::Value::as_f64)
                    .ok_or_else(|| bad(format!("visemes: {} has no {key}", class.label())))?;
                let v = v as f32;
                if !v.is_finite() || v < lo || v > hi {
                    return Err(bad(format!(
                        "visemes: {} {key} = {v}, expected {lo}..{hi}",
                        class.label()
                    )));
                }
                Ok(v)
            };
            let jaw = number("jaw", 0.0, 1.0)?;
            let strength = number("strength", 0.0, 2.0)?;
            let rise = number("rise_ms", 1.0, 400.0)? / 1000.0;
            let fall = number("fall_ms", 1.0, 400.0)? / 1000.0;
            let map = e
                .get("shapes")
                .and_then(serde_json::Value::as_object)
                .ok_or_else(|| bad(format!("visemes: {} has no shapes", class.label())))?;
            let mut shapes = Vec::with_capacity(map.len());
            for (name, value) in map {
                let index = shape_index(name)
                    .ok_or_else(|| bad(format!("visemes: {} names shape {name}", class.label())))?;
                let w = value.as_f64().unwrap_or(f64::NAN) as f32;
                if !w.is_finite() || w < 0.0 || w > 1.0 {
                    return Err(bad(format!(
                        "visemes: {} {name} = {w}, expected 0..1",
                        class.label()
                    )));
                }
                shapes.push((index, w));
            }
            shapes.sort_unstable_by_key(|(i, _)| *i);
            poses.push(ClassPose {
                class,
                jaw,
                strength,
                rise,
                fall,
                shapes,
            });
        }
        let fallback = poses
            .first()
            .cloned()
            .ok_or_else(|| bad("visemes: empty library"))?;
        Ok(Self {
            poses,
            ids: Ids::resolve(),
            fallback,
        })
    }

    /// One class's pose.
    pub fn class(&self, class: Class) -> &ClassPose {
        self.poses.get(class as usize).unwrap_or(&self.fallback)
    }
}

fn bad(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::Parse).context(msg)
}

/// A segment prepared for blending: its time span, class and stress.
#[derive(Clone, Copy, Debug)]
struct Span {
    t0: f32,
    t1: f32,
    class: Class,
    stress: f32,
}

/// The spans of a track's segments in seconds, with closures widened to [`MIN_CLOSURE`] but never
/// into the sounds on either side of them.
fn spans(track: &LipTrack) -> Vec<Span> {
    let rate = f32::from(track.frame_rate.max(1));
    let mut out: Vec<Span> = track
        .segments
        .iter()
        .filter(|s| s.class != Class::Rest && s.frames > 0)
        .map(|s| {
            let t0 = s.start as f32 / rate;
            let t1 = s.range().end as f32 / rate;
            Span {
                t0,
                t1,
                class: s.class,
                stress: f32::from(s.stress),
            }
        })
        .collect();
    let n = out.len();
    for i in 0..n {
        let Some(s) = out.get(i).copied() else {
            continue;
        };
        if s.class != Class::Mbp {
            continue;
        }
        // A closure is widened to MIN_CLOSURE if it is shorter, but it never reaches into the
        // sounds on either side of it (the 50 Hz segments can overlap by a frame, and a vowel that
        // has started is not closed any more).
        let mut t0 = s.t0;
        let mut t1 = s.t1;
        if t1 - t0 < MIN_CLOSURE {
            let mid = 0.5 * (t0 + t1);
            t0 = mid - 0.5 * MIN_CLOSURE;
            t1 = mid + 0.5 * MIN_CLOSURE;
        }
        let floor = out.get(i.wrapping_sub(1)).map_or(0.0, |p| p.t1);
        let ceiling = out.get(i + 1).map_or(track.seconds(), |p| p.t0);
        let t0 = t0.max(floor).max(0.0);
        let t1 = t1.min(ceiling).min(track.seconds());
        if let Some(slot) = out.get_mut(i) {
            slot.t0 = t0;
            slot.t1 = t1.max(t0);
        }
    }
    out
}

/// A span's own envelope at time `t` for a gesture that arrives over `rise` and leaves over the
/// class's fall: 0 before the sound, 1 from the peak hold to the middle of it, 0 again after it.
/// A closure is a plateau, not a bell: a P held for 60 ms is closed for all 60 ms (and the forced
/// closure below needs a sample inside it at 50 Hz).
fn window_with(lib: &PoseLibrary, s: Span, t: f32, rise: f32) -> f32 {
    let p = lib.class(s.class);
    let centre = 0.5 * (s.t0 + s.t1);
    let (up, down) = if s.class.is_closure() {
        (
            smoothstep(s.t0 - rise, s.t0, t),
            1.0 - smoothstep(s.t1, s.t1 + p.fall, t),
        )
    } else {
        // The peak is a point in the mathematics and a sample in the track: hold it over one
        // frame's half-width either side of the centre so a 60 ms vowel is sampled at full.
        let top0 = (centre - PEAK_PLATEAU).max(s.t0);
        let top1 = (centre + PEAK_PLATEAU).min(s.t1);
        (
            smoothstep(s.t0 - rise, top0, t),
            1.0 - smoothstep(top1, s.t1 + p.fall, t),
        )
    };
    (up * down).clamp(0.0, 1.0)
}

/// The class's ordinary envelope: its shapes arrive over the class's own rise.
fn window_of(lib: &PoseLibrary, s: Span, t: f32) -> f32 {
    window_with(lib, s, t, lib.class(s.class).rise)
}

/// The class's rounding envelope: the lips round before the jaw opens, so a rounded class's
/// rounding arrives over [`ROUND_RISE`] and is half there [`HALF_LEAD`] before its onset whatever
/// the sound's length. Nothing else about the class anticipates like that.
fn round_window(lib: &PoseLibrary, s: Span, t: f32) -> f32 {
    let p = lib.class(s.class);
    if !s.class.is_rounded() {
        return window_of(lib, s, t);
    }
    let half = 0.5 * (s.t1 - s.t0);
    let rise = (half + 2.0 * HALF_LEAD)
        .min(RISE_CAP)
        .max(p.rise)
        .max(ROUND_RISE);
    window_with(lib, s, t, rise)
}

/// How strongly a span owns the mouth at time `t`: its [`ClassPose::strength`] times its own
/// envelope.
fn dominance(lib: &PoseLibrary, s: Span, t: f32) -> f32 {
    lib.class(s.class).strength * window_of(lib, s, t)
}

/// The dominance of every class active at `t`, largest first: the diagnostic a tuning pass reads.
/// Silence gives an empty list.
pub fn contributions(lib: &PoseLibrary, track: &LipTrack, t: f32) -> Vec<(Class, f32)> {
    let mut out: Vec<(Class, f32)> = spans(track)
        .into_iter()
        .map(|s| (s.class, dominance(lib, s, t)))
        .filter(|(_, d)| *d > 0.0)
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

/// The shapes of one instant of a track, without the blinks and the gaze: dominance-blended
/// class poses, the JALI jaw dial, a forced closure and the stress accents.
pub fn weights_at(lib: &PoseLibrary, track: &LipTrack, t: f32) -> Weights {
    weights_from(lib, &spans(track), track, t)
}

fn weights_from(lib: &PoseLibrary, spans: &[Span], track: &LipTrack, t: f32) -> Weights {
    let ids = lib.ids;
    // Who is speaking this instant, how much of the mouth they ask for, and how far into their
    // own envelopes they are - one envelope for the ordinary shapes, one for the rounding, which
    // arrives earlier.
    let mut active: Vec<(Class, f32, f32, f32, f32)> = Vec::new(); // class, d, d_round, w, w_round
    let mut total = 0.0f32;
    let mut total_round = 0.0f32;
    let mut envelope = 0.0f32;
    let mut round_envelope = 0.0f32;
    let mut jaw_need = 0.0f32;
    let mut closure = 0.0f32;
    let mut stress = 0.0f32;
    for &s in spans {
        let window = window_of(lib, s, t);
        let around = round_window(lib, s, t);
        let p = lib.class(s.class);
        let d = p.strength * window;
        let d_round = p.strength * around;
        if d <= 0.0 && d_round <= 0.0 {
            continue;
        }
        active.push((s.class, d, d_round, window, around));
        total += d;
        total_round += if d_round > 0.0 { d_round } else { d };
        envelope = envelope.max(window);
        round_envelope = round_envelope.max(around);
        // JALI's jaw dial: the jaw opens as far as any leading class needs, not as an average of
        // classes that disagree (a stop's closed jaw must not drag the vowel's open one shut).
        jaw_need = jaw_need.max(p.jaw * window);
        if s.class.is_closure() {
            closure = closure.max(window);
        }
        if s.stress > 0.0 && is_open(s.class) {
            stress = stress.max(s.stress / 2.0 * window);
        }
    }
    // The pose is a weighted average of the speakers' poses, with the shares sharpened (ours,
    // [`BLEND_SHARE_POWER`]): a class at 57 % of the dominance takes 78 % of the mouth, not 57 %,
    // so a vowel next to a closing consonant is still the vowel's own shape. The rounding shapes
    // are averaged on their own dial, so a rounded neighbour can anticipate without stealing the
    // other sounds' lips.
    let mut body = [0.0f32; N_SHAPES];
    let mut round = [0.0f32; N_SHAPES];
    if total > 0.0 {
        let mut weight_sum = 0.0f32;
        for &(class, d, _, _, _) in &active {
            let weight = (d / total).powf(BLEND_SHARE_POWER);
            if weight <= 0.0 {
                continue;
            }
            weight_sum += weight;
            for &(i, v) in &lib.class(class).shapes {
                if ids.rounding.contains(&i) {
                    continue;
                }
                if let Some(a) = body.get_mut(i) {
                    *a += weight * v;
                }
            }
        }
        if weight_sum > 0.0 {
            for a in &mut body {
                *a /= weight_sum;
            }
        }
    }
    if total_round > 0.0 {
        let mut weight_sum = 0.0f32;
        for &(class, _, d_round, _, _) in &active {
            let weight = (d_round / total_round).powf(BLEND_SHARE_POWER);
            if weight <= 0.0 {
                continue;
            }
            weight_sum += weight;
            for &(i, v) in &lib.class(class).shapes {
                if !ids.rounding.contains(&i) {
                    continue;
                }
                if let Some(a) = round.get_mut(i) {
                    *a += weight * v;
                }
            }
        }
        if weight_sum > 0.0 {
            for a in &mut round {
                *a /= weight_sum;
            }
        }
    }
    // A single class in silence arrives and leaves with its own envelope; with no sound at all
    // the face falls back to the neutral.
    let mut acc = [0.0f32; N_SHAPES];
    for (k, a) in acc.iter_mut().enumerate() {
        if ids.rounding.contains(&k) {
            *a = round.get(k).copied().unwrap_or(0.0) * round_envelope;
        } else {
            *a = body.get(k).copied().unwrap_or(0.0) * envelope;
        }
    }
    let mut w = Weights(acc);
    // The jaw the classes ask for, or the prosody channel's, whichever is more.
    let prosody_jaw = track
        .sample(crate::track::Channel::JawOpen, t)
        .clamp(0.0, 1.0);
    // A bilabial must close: only while the closure is the leading sound (at the edges of a stop
    // the lips are on their way, and a consonant that merely overlaps a vowel must not shut it),
    // and from half its envelope on the lips are forced shut and the jaw with them.
    let leading = closure >= envelope - 1e-4;
    let forced = if leading {
        ((closure - FORCE_CLOSE) / (1.0 - FORCE_CLOSE)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let jaw = jaw_need.max(prosody_jaw) * (1.0 - CLOSURE_JAW * forced);
    w.add(ids.jaw_open, jaw - w.at(ids.jaw_open));
    if forced > 0.0 {
        w.add(ids.mouth_close, forced - w.at(ids.mouth_close));
        for i in ids.press {
            let v = forced * 0.9;
            w.add(i, v - w.at(i));
        }
    }
    // A stressed open vowel is not only a mouth: the cheek and the corner of the mouth work a
    // little (ours: the cue that the face is not a mask).
    let accent = stress * w.at(ids.jaw_open);
    for i in ids.smile {
        w.add(i, STRESS_SMILE * accent);
    }
    for i in ids.cheek {
        w.add(i, STRESS_CHEEK * accent);
    }
    // Brows follow the emphasis channel (pitch and loudness), not the articulation.
    let emphasis = track
        .sample(crate::track::Channel::Emphasis, t)
        .clamp(0.0, 1.0);
    for i in ids.brow_inner {
        w.add(i, BROW_EMPHASIS * emphasis);
    }
    for i in ids.brow_outer {
        w.add(i, 0.45 * BROW_EMPHASIS * emphasis);
    }
    w
}

/// A vowel whose jaw opens far enough for the cheeks to show.
fn is_open(c: Class) -> bool {
    matches!(c, Class::Aa | Class::Ae | Class::Eh | Class::Oh)
}

/// A line's shape curves, sampled once at the track's rate (the cached form FACE-02-04 asks
/// for): the whole table is built at load, and a frame is two lookups and a lerp.
#[derive(Clone, Debug, PartialEq)]
pub struct Curves {
    rate: u16,
    frames: usize,
    seconds: f32,
    /// `frames x N_SHAPES`, quantised to u8 like the track's own channels.
    table: Vec<u8>,
    ids: Ids,
}

impl Curves {
    /// Sample `track` with `lib` into the cached table.
    pub fn build(lib: &PoseLibrary, track: &LipTrack) -> Self {
        let rate = track.frame_rate.max(1);
        let frames = track.frame_count();
        let spans = spans(track);
        let mut table = Vec::with_capacity(frames * N_SHAPES);
        for f in 0..frames {
            let t = f as f32 / f32::from(rate);
            let w = weights_from(lib, &spans, track, t);
            for v in w.0 {
                table.push((v.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
        Self {
            rate,
            frames,
            seconds: track.seconds(),
            table,
            ids: lib.ids,
        }
    }

    /// The line's length in seconds.
    pub fn seconds(&self) -> f32 {
        self.seconds
    }

    /// The rate the table was sampled at.
    pub fn frame_rate(&self) -> u16 {
        self.rate
    }

    /// The speech shapes at time `t`, linearly interpolated; the nearest frame outside the line.
    pub fn at(&self, t: f32) -> Weights {
        let mut out = [0.0f32; N_SHAPES];
        if self.frames == 0 {
            return Weights(out);
        }
        let last = (self.frames - 1) as f32;
        let x = (t * f32::from(self.rate)).clamp(0.0, last);
        let i = x.floor() as usize;
        let f = x - i as f32;
        let j = (i + 1).min(self.frames - 1);
        for (k, o) in out.iter_mut().enumerate() {
            let a = self.row(i, k);
            let b = self.row(j, k);
            *o = a + (b - a) * f;
        }
        Weights(out)
    }

    fn row(&self, frame: usize, shape: usize) -> f32 {
        self.table
            .get(frame.saturating_mul(N_SHAPES).saturating_add(shape))
            .map_or(0.0, |&v| f32::from(v) / 255.0)
    }

    /// How many frames the table holds.
    pub fn frame_count(&self) -> usize {
        self.frames
    }
}

/// Where the figure is looking at: a direction in the head's own frame, radians, `+yaw` toward
/// the figure's left and `+pitch` up.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GazeTarget {
    pub yaw: f32,
    pub pitch: f32,
}

/// Where the eyes actually are this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EyeGaze {
    /// The eyeballs' own turn, radians (`+yaw` to the figure's left, `+pitch` up).
    pub yaw: f32,
    pub pitch: f32,
    /// Lid closure per eye, left then right.
    pub blink: [f32; 2],
}

/// A whole face at one instant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub weights: Weights,
    pub eyes: EyeGaze,
}

fn hash(seed: u32, slot: i64) -> u32 {
    let mut h = seed ^ 0x9e37_79b9;
    for b in slot.to_le_bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h ^ (h >> 15)
}

/// The small dart a fixation makes away from the target: `+-GAZE_JITTER` radians.
fn jitter(h: u32, scale: f32) -> f32 {
    ((f64::from(h % 2001) / 1000.0 - 1.0) as f32) * scale
}

/// The eyes at time `now` (seconds into the line) for figure `seed`, looking at `target`:
/// fixations of [`GAZE_SLOT`] with a small dart, a [`SACCADE`] to the next one, and now and then
/// a blink on a large shift (ours; the saccade blink is a real cue).
pub fn gaze_at(now: f32, seed: u32, target: GazeTarget) -> EyeGaze {
    let slot = (now / GAZE_SLOT).floor() as i64;
    let h = hash(seed, slot);
    let previous = hash(seed, slot - 1);
    let start = slot as f32 * GAZE_SLOT + (h % 300) as f32 / 1000.0;
    let k = smoothstep(start, start + SACCADE, now);
    let yaw_here = target.yaw + jitter(h, GAZE_JITTER);
    let yaw_there = target.yaw + jitter(previous, GAZE_JITTER);
    let pitch_here = target.pitch + jitter(h >> 7, GAZE_JITTER * 0.6);
    let pitch_there = target.pitch + jitter(previous >> 7, GAZE_JITTER * 0.6);
    let yaw = (yaw_there + (yaw_here - yaw_there) * k).clamp(-GAZE_MAX, GAZE_MAX);
    let pitch = (pitch_there + (pitch_here - pitch_there) * k).clamp(-GAZE_MAX, GAZE_MAX);
    // One large shift in two is followed by a blink (ours: people blink on a big saccade).
    let mut blink = 0.0f32;
    if (yaw_here - yaw_there).abs() > 0.8 * GAZE_JITTER && h.is_multiple_of(2) {
        let t = (now - start) / 0.16;
        if (0.0..1.0).contains(&t) {
            blink = if t < 0.4 {
                t / 0.4
            } else {
                1.0 - (t - 0.4) / 0.6
            };
        }
    }
    EyeGaze {
        yaw,
        pitch,
        blink: [blink, blink],
    }
}

/// The whole face at time `now` (seconds into the line): the cached speech curves plus the
/// blinks, the saccades and the `eyeLook*` weights that follow the eyeballs.
pub fn face_at(curves: &Curves, now: f32, seed: u32, target: Option<GazeTarget>) -> Pose {
    let mut w = curves.at(now);
    let gaze = gaze_at(now, seed, target.unwrap_or_default());
    let ids = curves.ids;
    // FACE-01's blink slots, one lid slightly ahead of the other, and the saccade blink on top.
    let left = blink_at(now - EYE_LEAD, seed).max(gaze.blink[0]);
    let right = blink_at(now, seed).max(gaze.blink[1]);
    for (i, v) in ids.blink.into_iter().zip([left, right]) {
        w.add(i, v - w.at(i));
    }
    // The lids follow the eyeballs' turn: ARKit's eyeLook* shapes are the lid's, not the ball's.
    let across = (gaze.yaw.abs() / GAZE_MAX).clamp(0.0, 1.0) * 0.8;
    let up = (gaze.pitch.abs() / GAZE_MAX).clamp(0.0, 1.0) * 0.8;
    let (out, inside) = if gaze.yaw > 0.0 {
        (ids.look_out[0], ids.look_in[1])
    } else {
        (ids.look_in[0], ids.look_out[1])
    };
    w.add(out, across);
    w.add(inside, across);
    let vertical = if gaze.pitch > 0.0 {
        ids.look_up
    } else {
        ids.look_down
    };
    for i in vertical {
        w.add(i, up);
    }
    combination_rules(&mut w);
    // The eyeballs come back to straight under a closing lid (FACE-02-13).
    let hold = gaze_hold(left.max(right));
    Pose {
        weights: w,
        eyes: EyeGaze {
            yaw: gaze.yaw * hold,
            pitch: gaze.pitch * hold,
            ..gaze
        },
    }
}

/// How much of the eyeballs' turn is kept at lid closure `blink` (FACE-02-13, ours): all of it
/// up to half closed, then easing to none at a closed lid. A cornea turned to the gaze limit
/// stands through the template's closed lid; behind a lid more than half closed the eye's turn
/// is not seen anyway.
pub fn gaze_hold(blink: f32) -> f32 {
    let t = ((blink - 0.5) / 0.5).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// The rules for shapes that are not made to be summed (FACE-02-12, FACE-02-13; ours), applied
/// by [`face_at`] before the weights go to a head:
///
/// - `mouthClose` closes the lips *against* `jawOpen` (ICT's `mouthClose` alone pushes the lips
///   through each other), so it never exceeds `jawOpen`; a closure with the jaw shut is the
///   neutral lips plus `mouthPress`.
/// - A blink closes the lid over a turned eye as it is: the `eyeLook*` lid shapes of that eye
///   fade as the blink comes in (`x (1 - blink)`), so a closed lid stays closed while the eyeball
///   turns under it (summed, `eyeLookDown` pushed the closed upper lid through the lower one and
///   `eyeLookUp` opened it again).
pub fn combination_rules(w: &mut Weights) {
    let ids = Ids::resolve();
    let jaw = w.at(ids.jaw_open);
    if let Some(c) = w.0.get_mut(ids.mouth_close) {
        *c = c.min(jaw);
    }
    let eyes = ids
        .blink
        .into_iter()
        .zip(ids.look_up)
        .zip(ids.look_down)
        .zip(ids.look_in)
        .zip(ids.look_out);
    for ((((blink, up), down), inward), out) in eyes {
        let open = 1.0 - w.at(blink).clamp(0.0, 1.0);
        for i in [up, down, inward, out] {
            if let Some(x) = w.0.get_mut(i) {
                *x *= open;
            }
        }
    }
}

/// The dominance magnitude of a coarse class for [`coarse_pose`], which has no library at hand:
/// the same idea as `data/visemes.json`'s `strength`, one value per coarse class.
fn coarse_strength(c: Class) -> f32 {
    match c {
        Class::Rest => 0.0,
        Class::Mbp | Class::Fv | Class::Aa | Class::Ae | Class::Oh | Class::Uw => 1.0,
        Class::Eh | Class::Iy | Class::W | Class::Er => 0.85,
        Class::Sh | Class::Th => 0.6,
        Class::Sz | Class::L | Class::R => 0.35,
        Class::Tdn | Class::Kg => 0.25,
    }
}

/// FACE-01's six-shape pose for a track that has no articulation channels of its own (a v3
/// track): the coarse classes blended onto the old five targets the way `weights_from` blends
/// the fine ones (envelope, sharpened shares), with the jaw from the leading class or the prosody
/// channel, whichever is more. It keeps the FACE-01 renderer working until the insert renderer
/// replaces it (FACE-02-03).
pub fn coarse_pose(track: &LipTrack, t: f32) -> [f32; 6] {
    let spans = spans(track);
    let mut active: Vec<(Class, f32, f32)> = Vec::new(); // class, dominance, envelope
    let mut total = 0.0f32;
    let mut envelope = 0.0f32;
    let mut jaw_need = 0.0f32;
    let mut closure = 0.0f32;
    for s in &spans {
        let centre = 0.5 * (s.t0 + s.t1);
        let rise = if s.class.is_rounded() {
            ROUND_RISE
        } else {
            0.05
        };
        let (up, down) = if s.class.is_closure() {
            (
                smoothstep(s.t0 - rise, s.t0, t),
                1.0 - smoothstep(s.t1, s.t1 + 0.07, t),
            )
        } else {
            (
                smoothstep(s.t0 - rise, s.t0, t),
                1.0 - smoothstep(centre, s.t1 + 0.07, t),
            )
        };
        let window = (up * down).clamp(0.0, 1.0);
        let d = coarse_strength(s.class) * window;
        if d <= 0.0 {
            continue;
        }
        active.push((s.class, d, window));
        total += d;
        envelope = envelope.max(window);
        jaw_need = jaw_need.max(crate::lipsync::targets(s.class.coarse())[0] * window);
        if s.class.is_closure() {
            closure = closure.max(window);
        }
    }
    let mut targets = [0.0f32; 5];
    if total > 0.0 {
        let mut weight_sum = 0.0f32;
        for &(class, d, _) in &active {
            let weight = (d / total).powf(BLEND_SHARE_POWER);
            if weight <= 0.0 {
                continue;
            }
            weight_sum += weight;
            let tt = crate::lipsync::targets(class.coarse());
            for (a, v) in targets.iter_mut().zip(tt) {
                *a += weight * v;
            }
        }
        if weight_sum > 0.0 {
            for a in &mut targets {
                *a /= weight_sum;
                *a *= envelope;
            }
        }
    }
    // A closure closes here too.
    let forced = if closure >= envelope - 1e-4 {
        ((closure - FORCE_CLOSE) / (1.0 - FORCE_CLOSE)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    targets[3] = targets[3].max(forced);
    let jaw_channel = track.sample(crate::track::Channel::JawOpen, t);
    let emphasis = track.sample(crate::track::Channel::Emphasis, t);
    [
        jaw_need.max(jaw_channel) * (1.0 - forced),
        targets[1],
        targets[2],
        targets[3],
        targets[4],
        emphasis * 0.6,
    ]
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::track::{Segment, Viseme};

    /// A track of `(class, frames, stress)` at 50 Hz, one second long.
    fn track(segs: &[(Class, u32, u8)]) -> LipTrack {
        let rate = 50u16;
        let frames = 60usize;
        let mut segments = Vec::new();
        let mut start = 0u32;
        for &(class, len, stress) in segs {
            segments.push(Segment::new(start, len, class, stress));
            start += len;
        }
        LipTrack {
            frame_rate: rate,
            analyzer_version: 3,
            source_hash: 0,
            channel_ids: vec![0, 5, crate::track::LOUDNESS_ID],
            values: vec![0u8; frames * 3],
            segments,
        }
    }

    fn library() -> PoseLibrary {
        PoseLibrary::builtin().expect("the shipped library parses")
    }

    #[test]
    fn the_shipped_library_covers_every_class_and_shape_name() {
        let lib = library();
        assert_eq!(SHAPES.len(), N_SHAPES);
        for c in Class::ALL {
            let p = lib.class(c);
            assert_eq!(p.class, c);
            for &(i, w) in &p.shapes {
                assert!(i < N_SHAPES && (0.0..=1.0).contains(&w), "{c:?}");
            }
            assert!((0.0..=1.0).contains(&p.jaw));
        }
        // Every shape the driver pokes at by name exists.
        for name in [
            "jawOpen",
            "mouthClose",
            "mouthPress_L",
            "eyeLookOut_R",
            "cheekSquint_L",
            "browInnerUp_R",
            "tongueBackUp",
        ] {
            assert!(shape_index(name).is_some(), "{name}");
        }
    }

    #[test]
    fn a_broken_library_is_refused() {
        let good = include_str!("../data/visemes.json");
        let value: serde_json::Value = serde_json::from_str(good).unwrap();
        // An unknown shape name.
        let mut bad_name = value.clone();
        bad_name["classes"][0]["shapes"] = serde_json::json!({"mouthWiggle": 0.5});
        assert!(PoseLibrary::parse(&bad_name.to_string()).is_err());
        // A weight out of range.
        let mut bad_weight = value.clone();
        bad_weight["classes"][0]["shapes"] = serde_json::json!({"mouthClose": 1.5});
        assert!(PoseLibrary::parse(&bad_weight.to_string()).is_err());
        // A missing class.
        let mut short = value.clone();
        short["classes"].as_array_mut().unwrap().pop();
        assert!(PoseLibrary::parse(&short.to_string()).is_err());
        // A wrong version and plain rubbish.
        assert!(PoseLibrary::parse(r#"{"version": 2, "classes": []}"#).is_err());
        assert!(PoseLibrary::parse("not json").is_err());
    }

    #[test]
    fn a_closure_always_closes() {
        let lib = library();
        // MBP for 60 ms, in the middle of a second of rest.
        let t = track(&[(Class::Aa, 10, 1), (Class::Mbp, 3, 0), (Class::Aa, 10, 1)]);
        let seg = t.segments[1];
        let mid = (seg.start as f32 + 0.5 * seg.frames as f32) / 50.0;
        let w = weights_at(&lib, &t, mid);
        assert!(w.get("mouthClose") >= 0.9, "{}", w.get("mouthClose"));
        assert!(w.get("mouthPress_L") >= 0.9, "{}", w.get("mouthPress_L"));
        assert!(w.get("jawOpen") < 0.05, "{}", w.get("jawOpen"));
    }

    #[test]
    fn rounding_leads_the_vowel() {
        let lib = library();
        let t = track(&[(Class::Sz, 15, 0), (Class::Uw, 15, 0)]);
        let onset = 15.0 / 50.0;
        let centre = onset + 0.15; // the middle of the 300 ms UW
        let before = weights_at(&lib, &t, onset - 0.06);
        let at = weights_at(&lib, &t, onset);
        let peak = weights_at(&lib, &t, centre);
        // Half of the rounding is there 60 ms before the sound, and it keeps rising into it.
        assert!(
            before.get("mouthPucker") >= 0.5 * peak.get("mouthPucker"),
            "pucker before the U: {} of {}",
            before.get("mouthPucker"),
            peak.get("mouthPucker")
        );
        assert!(at.get("mouthPucker") > before.get("mouthPucker"));
        assert!(peak.get("mouthPucker") > at.get("mouthPucker"));
        // The jaw does not anticipate: it opens with the vowel, not before it.
        assert!(before.get("jawOpen") <= at.get("jawOpen") + 1e-6);
    }

    #[test]
    fn a_vowel_reaches_its_library_pose_at_its_centre() {
        let lib = library();
        // A 200 ms AA between two short coronal consonants: the consonants must not dilute it.
        let t = track(&[(Class::Tdn, 3, 0), (Class::Aa, 10, 2), (Class::Tdn, 3, 0)]);
        let seg = t.segments[1];
        let centre = (seg.start as f32 + 0.5 * seg.frames as f32) / 50.0;
        let w = weights_at(&lib, &t, centre);
        let want_jaw = lib.class(Class::Aa).jaw;
        assert!(
            w.get("jawOpen") >= 0.8 * want_jaw,
            "jaw {} of {}",
            w.get("jawOpen"),
            want_jaw
        );
        let want_lip = let_w(&lib, Class::Aa, "mouthLowerDown_L");
        assert!(
            w.get("mouthLowerDown_L") >= 0.75 * want_lip,
            "lip {} of {want_lip}",
            w.get("mouthLowerDown_L")
        );
    }

    #[test]
    fn a_short_vowel_is_full_at_its_centre_in_the_cached_table() {
        let lib = library();
        // A 60 ms (3 frame) AA between two consonants, at an odd frame offset like the corpus.
        let mut t = track(&[(Class::Tdn, 3, 0), (Class::Aa, 3, 0), (Class::Tdn, 3, 0)]);
        // Shift the whole thing one frame later: the centre then falls between two table frames.
        for s in &mut t.segments {
            s.start += 1;
        }
        let curves = Curves::build(&lib, &t);
        let seg = t.segments[1];
        let centre = (seg.start as f32 + 0.5 * seg.frames as f32) / 50.0;
        let direct = weights_at(&lib, &t, centre).get("jawOpen");
        let cached = curves.at(centre).get("jawOpen");
        assert!(
            (direct - cached).abs() < 0.05,
            "direct {direct} cached {cached} at {centre}"
        );
        assert!(cached >= 0.6 * lib.class(Class::Aa).jaw, "{cached}");
    }

    /// One shape's library weight for a class.
    fn let_w(lib: &PoseLibrary, c: Class, name: &str) -> f32 {
        let Some(index) = shape_index(name) else {
            return 0.0;
        };
        lib.class(c)
            .shapes
            .iter()
            .find(|(i, _)| *i == index)
            .map_or(0.0, |(_, w)| *w)
    }

    #[test]
    fn a_pause_is_still_but_for_the_blinks_and_the_eyes() {
        let lib = library();
        // Half a second of rest between two vowels.
        let t = track(&[(Class::Aa, 10, 1), (Class::Rest, 25, 0), (Class::Aa, 10, 1)]);
        let curves = Curves::build(&lib, &t);
        let quiet = 0.45; // 250 ms into the pause
        let pose = face_at(&curves, quiet, 7, None);
        for name in ["mouthClose", "mouthPucker", "mouthFunnel", "jawOpen"] {
            let v = pose.weights.get(name);
            assert!(v < 0.05, "{name} = {v} in the pause");
        }
        // Blinks and gaze are the only things that move there.
        assert!(pose.weights.get("eyeBlink_L") <= 1.0);
        assert!(pose.eyes.yaw.abs() <= GAZE_MAX);
    }

    #[test]
    fn the_cached_curves_match_the_function_and_are_deterministic() {
        let lib = library();
        let t = track(&[
            (Class::Mbp, 3, 0),
            (Class::Aa, 8, 2),
            (Class::Uw, 6, 1),
            (Class::L, 6, 0),
        ]);
        let a = Curves::build(&lib, &t);
        let b = Curves::build(&lib, &t);
        assert_eq!(a, b);
        for f in 0..t.frame_count() {
            let time = f as f32 / 50.0;
            let direct = weights_at(&lib, &t, time);
            let cached = a.at(time);
            for k in 0..N_SHAPES {
                assert!(
                    (direct.at(k) - cached.at(k)).abs() <= 1.5 / 255.0,
                    "shape {k} at {time}"
                );
            }
        }
        let p = face_at(&a, 0.2, 3, None);
        assert_eq!(p, face_at(&a, 0.2, 3, None));
        assert_ne!(p, face_at(&a, 0.2, 4, None));
    }

    #[test]
    fn mouth_close_never_exceeds_the_jaw() {
        let mut w = Weights::default();
        w.set("mouthClose", 1.0);
        w.set("jawOpen", 0.3);
        combination_rules(&mut w);
        assert!((w.get("mouthClose") - 0.3).abs() < 1e-6);
        // A forced closure (jaw shut) is the neutral lips plus the press.
        let mut p = Weights::default();
        p.set("mouthClose", 1.0);
        p.set("mouthPress_L", 0.9);
        combination_rules(&mut p);
        assert_eq!(p.get("mouthClose"), 0.0);
        assert!((p.get("mouthPress_L") - 0.9).abs() < 1e-6);
        // Under the jaw it is left alone.
        let mut q = Weights::default();
        q.set("mouthClose", 0.2);
        q.set("jawOpen", 0.6);
        combination_rules(&mut q);
        assert!((q.get("mouthClose") - 0.2).abs() < 1e-6);
    }

    #[test]
    fn a_blink_fades_the_gaze_lid_shapes_of_its_own_eye() {
        let mut w = Weights::default();
        for n in [
            "eyeLookDown_L",
            "eyeLookDown_R",
            "eyeLookOut_L",
            "eyeLookIn_R",
        ] {
            w.set(n, 0.8);
        }
        w.set("eyeBlink_L", 1.0);
        w.set("eyeBlink_R", 0.5);
        combination_rules(&mut w);
        assert_eq!(w.get("eyeLookDown_L"), 0.0);
        assert_eq!(w.get("eyeLookOut_L"), 0.0);
        assert!((w.get("eyeLookDown_R") - 0.4).abs() < 1e-6);
        assert!((w.get("eyeLookIn_R") - 0.4).abs() < 1e-6);
        // The blink itself is untouched.
        assert_eq!(w.get("eyeBlink_L"), 1.0);
    }

    #[test]
    fn face_at_applies_the_rules_over_a_whole_line() {
        let lib = library();
        let t = track(&[
            (Class::Mbp, 4, 1),
            (Class::Aa, 10, 2),
            (Class::Mbp, 3, 0),
            (Class::Oh, 10, 1),
            (Class::Rest, 1000, 0),
        ]);
        let curves = Curves::build(&lib, &t);
        let target = GazeTarget::default();
        let mut blinked = 0;
        // Every 5 ms over 20 s (a blink lasts 160 ms, one per 4 s slot).
        let steps = 4000;
        for f in 0..steps {
            let p = face_at(&curves, f as f32 / 200.0, 11, Some(target));
            let w = &p.weights;
            assert!(w.get("mouthClose") <= w.get("jawOpen") + 1e-6, "step {f}");
            for s in ["_L", "_R"] {
                let b = w.get(&format!("eyeBlink{s}"));
                if b > 0.5 {
                    blinked += 1;
                }
                // The gaze's lid weight is at most 0.8 (FACE-02-11 8), times what the blink
                // leaves open.
                for d in ["Up", "Down", "In", "Out"] {
                    let look = w.get(&format!("eyeLook{d}{s}"));
                    assert!(look <= 0.8 * (1.0 - b) + 1e-5, "step {f}: {look} under {b}");
                }
            }
            // A closed lid holds the eyes straight.
            let b = w.get("eyeBlink_L").max(w.get("eyeBlink_R"));
            if b >= 0.999 {
                assert!(p.eyes.yaw.abs() < 1e-6 && p.eyes.pitch.abs() < 1e-6);
            }
            assert!(
                p.eyes.yaw.abs() <= GAZE_MAX * gaze_hold(b) + 1e-5,
                "step {f}"
            );
        }
        assert!(blinked > 0, "the line has a blink");
    }

    #[test]
    fn gaze_follows_the_target_and_blinks_are_pure() {
        let straight = gaze_at(1.0, 5, GazeTarget::default());
        let left = gaze_at(
            1.0,
            5,
            GazeTarget {
                yaw: 0.4,
                pitch: 0.0,
            },
        );
        assert!(left.yaw > straight.yaw);
        assert!(straight.yaw.abs() <= GAZE_JITTER + 1e-6);
        let t = track(&[(Class::Aa, 10, 0)]);
        let lib = library();
        let curves = Curves::build(&lib, &t);
        let p = face_at(
            &curves,
            0.1,
            9,
            Some(GazeTarget {
                yaw: 0.4,
                pitch: 0.0,
            }),
        );
        assert!(
            p.weights.get("eyeLookOut_L") > 0.2 && p.weights.get("eyeLookIn_R") > 0.2,
            "{:?}",
            p.weights
        );
        // A blink is a function of (time, seed) only.
        assert_eq!(
            gaze_at(2.0, 5, GazeTarget::default()),
            gaze_at(2.0, 5, GazeTarget::default())
        );
    }

    #[test]
    fn the_fallback_pose_still_speaks_face_ones_language() {
        let t = track(&[(Class::Mbp, 3, 0), (Class::Aa, 10, 0), (Class::Uw, 8, 0)]);
        let close = coarse_pose(&t, 1.5 / 50.0);
        let open = coarse_pose(&t, 10.0 / 50.0);
        let round = coarse_pose(&t, 20.0 / 50.0);
        assert!(close[3] > 0.8, "closure {close:?}");
        assert!(open[0] > 0.3, "jaw {open:?}");
        assert!(round[2] > 0.3, "round {round:?}");
        // A v3 track read by the old sampler still has its jaw channel.
        assert_eq!(t.viseme_at(10.0 / 50.0), Viseme::Aa);
    }
}

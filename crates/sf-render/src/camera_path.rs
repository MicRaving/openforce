// SPDX-License-Identifier: GPL-3.0-or-later
//! The camera path a cutscene's script program describes — **the numbers, not the lens**.
//!
//! # The claim this module is built to keep (D20, `docs/PARITY.md` §4)
//!
//! The owner fixed the camera scope on 2026-10-20: **the script's camera path and its timing are
//! faithful; the visuals are free.** So a flight's *waypoints, durations and targets* are
//! reproduced from the data, and lens character, filters and render quality carry no obligation.
//! Concretely, this module guarantees:
//!
//! * every window (`since`, `until`) and every coordinate the program states is carried **as
//!   written** into [`CameraCue`], and [`FlightSample`] reproduces them exactly at the cue
//!   boundaries;
//! * the verb table is closed and every verb outside it is **refused by name**
//!   ([`REFUSED_VERBS`] plus a catch-all), never approximated;
//! * nothing here reads a clock, a thread or the environment, so the same program and the same
//!   `seconds` always give the same sample bit for bit (`AGENTS.md`, rule "Determinism").
//!
//! **What is ours, and says so:** the *law between two stated numbers*. The program states a
//! window and a speed; it does not state a curve. [`progress`] is a linear ramp over
//! `duration × speed` seconds, and [`CameraProgram::with_initial`] is the camera the program
//! does not state. Both are recorded in `evidence/wave-ad-11-camera.md` as the local reading; a
//! later trace of the original can replace the law without touching the parsed numbers.
//!
//! **The frame rate is ours too.** The per-point blend of `ScriptSplineLookAtApproachingModifier`
//! (and the cut scene's) is **per frame** in the engine, and the engine's frame rate is not
//! established (`evidence/wave-ak-11-rea-verbs.md` §7.2). [`DEFAULT_FRAME_RATE`] is a stated
//! 30 Hz assumption; [`CameraProgram::with_frame_rate`] lets a caller state the rate it wants,
//! and only a flight that carries one of those verbs depends on it.
//!
//! # The grammar, as the shipped source states it
//!
//! The program is a list of `Camera:<verb>(<args>)` calls (`sf_script::camera_program` lexes
//! them). The argument order below is what `script/GdsCameraHelper.lua` **emits**, which is the
//! specification available in this tree; the quoted wording is translated from the shipped German
//! doc strings beside each helper (`doc[...] = [[ … ]]`), not verbatim:
//!
//! | verb | arguments | what the helper does with them | citation |
//! |---|---|---|---|
//! | `ScriptReset` | — | clears every accumulator; "must be the first command of a flight" | `:200-219` |
//! | `ScriptStart` | — | "the actual command that starts the flight" | `:224-228` |
//! | `ScriptAddDeploy` | `since, until, x, y, z, lookX, lookY, lookZ` | a **hard cut** to a position and a look point, held for the window | `:177-191` |
//! | `ScriptAddLookAt` | `since, until, speed, x, y, z` | the point the camera *looks at* over the window | `:40-51` |
//! | `ScriptAddMoveTo` | `since, until, speed, x, y, z` | the point the camera *moves to* over the window | `:98-109` |
//! | `ScriptAddLookAtRelative` | `since, until, speed, npcId, xOff, yOff, zOff` | the look point is a **figure's position plus an offset** | `:72-83` |
//! | `ScriptAddMoveToRelative` | `since, until, speed, npcId, xOff, yOff, zOff` | the move target is a figure plus an offset | `:130-141` |
//!
//! **Units.** `since` and `until` are **seconds of program time** (`duration` is added straight to
//! the previous `until` at `:44-45`, `:102-103`, and the docs say "in Sekunden", `:165`; a
//! fractional duration is explicit at `:191`: "0.3 Sekunden"). They are **not** the cutscene's GD
//! steps: a GD step is `seconds × 10`, and the one place the shipped code converts between them
//! divides by ten (`IsNpcTimeElapsed{Seconds = timediff / 10}`, `:430`; "GD Steps = Sekunden *
//! 10", `:500`). Reading a window as GD steps is the planted error
//! `tests/camera_path.rs::a_window_read_as_gd_steps_fails_the_same_assertion` must catch.
//!
//! `speed` is a **time multiplier on the traverse**, and the source says it in both directions
//! (`:109`, translated): a value of 1 arrives "after exactly 'duration' seconds"; *smaller* values
//! move the camera *faster*, so it "then waits at the target until 'duration' seconds are over";
//! *larger* ones are slower, so it "does not reach the target in time and flies to the next point
//! earlier". So `travel = (until − since) × speed`, and that is the single law
//! [`progress`] implements. `ScriptAddLookAt`'s doc gives the same direction ("speed at most 1 to
//! keep the point in view during the fly-by", `:51`), and `ScriptAddMoveToFigure`'s explains the
//! consequence for a moving target ("a little more than 1 … the figure slowly runs away from the
//! camera", `:141`).
//!
//! Coordinates are world units in the same frame the rest of the renderer uses; the map's own
//! axis order is `x, y, z` with `z` up (`ScriptAddDeploy(0,0.2, 300,100,44, …)` places an eye
//! 44 units high, `script/p59/n1363.lua:3`).
//!
//! # What it refuses, and why refusing is the right answer
//!
//! [`REFUSED_VERBS`] names each verb this module will not evaluate, with the reason: the spline
//! family. (`Restore` is an empty function in the engine, 0x007E8600, and is accepted as no
//! effect; the two control verbs `CutSceneEnd_StopAnyCamera` sends, `ScriptDeactivateControllers`
//! 0x007E8E00 and `SetViewAngles` 0x007E9CC0, are accepted as [`Accepted::Stop`] and
//! [`Accepted::ViewAngles`], CUTSCENE-01-06 / CAM-01-08.) A refusal names the verb, so a caller can say "this cutscene's camera is
//! `ScriptAddSpline` and its path is not established yet" instead of playing a guessed flight.
//!
//! **The honest headline, measured over the shipped corpus** (`crates/sf-render/tests/
//! camera_corpus.rs`): there are **827 flight programs in 130 files** and **every one of them
//! uses `ScriptAddSpline`**. `ScriptAddSpline` itself is still refused here — its path is a
//! *file*, and a `(verb, numbers)` call carries only the name — so the spline arrives through
//! [`CameraProgram::push_spline`] instead, and the grammar that reads it is
//! [`crate::motion_spline`]. Under the engine's established rules (constant speed along the
//! Catmull-Rom curve over the window, the per-point times never read, and the six per-point verbs
//! of `evidence/wave-ak-11-rea-verbs.md`) **814 of the 827 flights are evaluable**; the census is
//! in `crates/sf-render/tests/spline_corpus.rs`. The 13 that remain are **4** refused by content
//! (3 one-point spline files and 1 `<MODIFIER[0..1]>` placeholder), **5** unparsed files and
//! **4** absent files.

use crate::camera::Camera;
use crate::error::{err, ErrorKind, R};
use crate::math::Vec3;
use crate::motion_spline::SplinePath;

/// The most cues one program may hold — the same bound the lexer applies to calls.
pub const MAX_CUES: usize = 4096;

/// The frame rate a per-frame blend is evaluated at, when the caller states none.
///
/// **OURS, and stated as such.** The engine applies `ScriptSplineLookAtApproachingModifier` (and
/// the cut scene's blend) once per frame, and its frame rate is **not** established
/// (`evidence/wave-ak-11-rea-verbs.md` §3.2, §7.2). 30 Hz is a period-plausible assumption, not a
/// measurement; a result that depends on it says so, and
/// [`CameraProgram::with_frame_rate`] replaces it.
pub const DEFAULT_FRAME_RATE: f64 = 30.0;

/// The fastest frame rate a caller may state.
///
/// A bound, so a stated rate cannot make one sample step unboundedly many frames (§4.4).
pub const MAX_FRAME_RATE: f64 = 1000.0;

/// Why `ScriptAddSpline` is refused here. The window is readable; the path is not — a path is a
/// *file*, and this call carries only its name.
const SPLINE: &str = "the window is readable but the path is not, because the path is a file: \
`Camera:ScriptAddSpline(since, until, speed, path)` names a motion-spline program and its \
fourth argument carries only the name. Read the file with `sf_script::motion_spline::parse` and \
hand the path to `CameraProgram::push_spline`, which reads it. The engine's rule - the window is \
the duration (`until - since` overwrites the file's movement length), the speed is not stored, \
and the cursor walks the Catmull-Rom curve at constant speed with the per-point times never read \
- is in `evidence/wave-ah-rea-spline.md`";

/// The control verbs a cutscene end sends (0x007E8E00, 0x007E9CC0) and the engine's empty
/// `Restore` (0x007E8600): accepted, never cues (SCRIPT-02-32).
pub const VERB_DEACTIVATE: &str = "ScriptDeactivateControllers";
/// See [`VERB_DEACTIVATE`].
pub const VERB_VIEW_ANGLES: &str = "SetViewAngles";
/// See [`VERB_DEACTIVATE`].
pub const VERB_RESTORE: &str = "Restore";

/// The verbs this evaluator will not turn into a cue, with the reason it gives.
///
/// Every other verb is refused too, by the catch-all in [`CameraProgram::push_verb`]; this table
/// is for the ones a shipped program actually uses and that deserve their own sentence.
pub const REFUSED_VERBS: &[(&str, &str)] = &[("ScriptAddSpline", SPLINE)];

/// A cue's window on the program's own clock, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraWindow {
    /// When the cue begins, in seconds of program time.
    pub since: f64,
    /// When the cue ends, in seconds of program time.
    pub until: f64,
}

impl CameraWindow {
    /// The stated length of the window, in seconds.
    pub fn duration(self) -> f64 {
        (self.until - self.since).max(0.0)
    }

    /// Is `seconds` inside `[since, until)`?
    pub fn contains(self, seconds: f64) -> bool {
        seconds >= self.since && seconds < self.until
    }
}

/// Where a relative verb's target sits: a stated point, or a figure plus an offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// A coordinate the program states (`ScriptAddLookAt`, `ScriptAddMoveTo`).
    Point(Vec3),
    /// A figure's position plus an offset (`ScriptAddLookAtRelative`,
    /// `ScriptAddMoveToRelative`); the figure is named by the script's own npc id.
    Figure {
        /// The script's npc id, exactly the number the program carries.
        npc_id: i32,
        /// The offset the program carries, added to the figure's position.
        offset: Vec3,
    },
}

impl Target {
    /// Resolve the target, given something that knows where figures are.
    ///
    /// A figure with no known position is `None`, never a guess: the host already refuses to
    /// invent a script-id to entity-id mapping (retired sfkit `simhost.rs`, `CGdsFigureGoto`).
    pub fn resolve<A: FigureAnchors + ?Sized>(self, anchors: &A) -> Option<Vec3> {
        match self {
            Target::Point(point) => Some(point),
            Target::Figure { npc_id, offset } => anchors.position(npc_id).map(|base| base + offset),
        }
    }
}

/// What a cue does to one of the camera's two channels.
#[derive(Clone, Debug, PartialEq)]
pub enum CueBody {
    /// A hard cut: place the eye and the look point here and hold (`:191`).
    Deploy {
        /// The eye position.
        eye: Vec3,
        /// The point looked at.
        look: Vec3,
    },
    /// Travel to a point over the window (`:98-109`).
    MoveTo {
        /// The program's `speed`, a time multiplier on the traverse (`:109`).
        speed: f64,
        /// Where the eye is heading.
        target: Target,
    },
    /// Turn towards a point over the window (`:40-51`).
    LookAt {
        /// The program's `speed`, a time multiplier on the turn (`:51`).
        speed: f64,
        /// What the camera looks at.
        target: Target,
    },
    /// Fly along a motion spline over the window (`:152-166`).
    ///
    /// The path is a *file*, so it cannot come through `push_verb`: it comes through
    /// [`CameraProgram::push_spline`], which takes the parsed path.
    Spline {
        /// The path: the waypoints and the curve's arc-length table.
        path: SplinePath,
    },
}

/// One parsed cue: a window and what happens in it.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraCue {
    /// The window, in seconds of program time.
    pub window: CameraWindow,
    /// The verb's effect.
    pub body: CueBody,
}

/// What a [`CameraProgram::push_verb`] call did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Accepted {
    /// A cue was appended; its index is the payload.
    Cue(usize),
    /// `ScriptReset`: every cue before it is gone (`:200-219`).
    Reset,
    /// `ScriptStart`: the flight is armed (`:228`).
    Start,
    /// `ScriptDeactivateControllers` (0x007E8E00, CUTSCENE-01-06): the scripted mode ends; the
    /// cues stay as stated.
    Stop,
    /// `SetViewAngles(fx, fy)` (0x007E9CC0, CAM-01-08): the lens pair, radians. Not a path element.
    ViewAngles(f64, f64),
    /// `Restore` (0x007E8600): an empty function in the engine - it does nothing, and so do we.
    NoEffect,
}

/// A program's camera state at one instant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlightSample {
    /// The time asked for, in seconds of program time.
    pub time: f64,
    /// The eye.
    pub eye: Vec3,
    /// The point the eye looks at.
    pub look: Vec3,
}

impl FlightSample {
    /// The sample as the renderer's camera, with the world's up axis.
    ///
    /// The field of view and clip range are the renderer's own defaults: the program states
    /// neither, and lens character carries no fidelity obligation (D20).
    pub fn camera(&self) -> Camera {
        Camera::look_at(self.eye, self.look, Vec3::Y)
    }
}

/// Somewhere that knows where a script's figures are.
///
/// Implemented for any `Fn(i32) -> Option<Vec3>`, so a caller passes a closure over its own
/// world, and for [`NoAnchors`]. A relative cue against an unknown figure is an error at
/// [`CameraProgram::sample`], not a fallback.
pub trait FigureAnchors {
    /// The figure's position in world units, or `None` when the id is not bound.
    fn position(&self, npc_id: i32) -> Option<Vec3>;
}

/// Knows no figures: every relative cue fails to resolve.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoAnchors;

impl FigureAnchors for NoAnchors {
    fn position(&self, _npc_id: i32) -> Option<Vec3> {
        None
    }
}

impl<F: Fn(i32) -> Option<Vec3>> FigureAnchors for F {
    fn position(&self, npc_id: i32) -> Option<Vec3> {
        self(npc_id)
    }
}

/// A camera flight: the cues a program stated, in program order, and whether it was started.
///
/// Built by pushing the lexer's calls in order ([`CameraProgram::push_verb`]) — the parser is
/// the script layer's (`sf_script::camera_program`), the meaning is here.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CameraProgram {
    cues: Vec<CameraCue>,
    started: bool,
    initial_eye: Option<Vec3>,
    initial_look: Option<Vec3>,
    frame_rate: Option<f64>,
}

impl CameraProgram {
    /// An empty program: no cues, not started, no initial state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Supply the camera the program does not state.
    ///
    /// A program's first `ScriptAddMoveTo` *travels from wherever the camera is* (`:106`: it
    /// changes the position "in the direction of the point"); the string does not carry that
    /// position. Supplying it is the caller's job — the live camera at `ScriptStart` — and
    /// without it a travel is refused rather than started from a guess.
    pub fn with_initial(mut self, eye: Vec3, look: Vec3) -> Self {
        self.initial_eye = Some(eye);
        self.initial_look = Some(look);
        self
    }

    /// State the frame rate a **per-frame** verb is evaluated at.
    ///
    /// The blend of `ScriptSplineLookAtApproachingModifier` / `ScriptSplineCutSceneApproachingModifier`
    /// is applied once per frame in the engine (`D+0x58`, `CS+0x30`), and the engine's frame rate
    /// is not established, so it is an explicit input rather than a hidden constant
    /// (`evidence/wave-ak-11-rea-verbs.md` §3.2). Without a call the program uses
    /// [`DEFAULT_FRAME_RATE`]. A rate that is not finite, not positive, or above
    /// [`MAX_FRAME_RATE`] is refused.
    pub fn with_frame_rate(mut self, frames_per_second: f64) -> R<Self> {
        if !frames_per_second.is_finite()
            || frames_per_second <= 0.0
            || frames_per_second > MAX_FRAME_RATE
        {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "a camera program's frame rate must be in (0, {MAX_FRAME_RATE}], got \
                     {frames_per_second}"
                ),
            ));
        }
        self.frame_rate = Some(frames_per_second);
        Ok(self)
    }

    /// The frame rate the per-frame verbs are evaluated at: the stated one, else
    /// [`DEFAULT_FRAME_RATE`].
    pub fn frame_rate(&self) -> f64 {
        self.frame_rate.unwrap_or(DEFAULT_FRAME_RATE)
    }

    /// The cues, in program order.
    pub fn cues(&self) -> &[CameraCue] {
        &self.cues
    }

    /// Has a `ScriptStart()` been seen?
    pub fn is_started(&self) -> bool {
        self.started
    }

    /// The last second the program says anything about (`0` for an empty program).
    pub fn duration(&self) -> f64 {
        self.cues
            .iter()
            .map(|cue| cue.window.until)
            .fold(0.0f64, f64::max)
    }

    /// Push one lexed call, with its numbers when every argument is a number.
    ///
    /// This is the seam's whole glue: `sf-script` produces `(verb, numeric_args)` and this side
    /// decides what the verb means. A call carrying a text argument passes `None` — no modelled
    /// verb takes text, so it reaches [`CameraProgram::push_verb`] with no numbers and is either
    /// refused by name ([`REFUSED_VERBS`], which is where `ScriptAddSpline` lands) or fails its
    /// argument count. Nothing is dropped silently and nothing is invented.
    pub fn push_call(&mut self, verb: &str, args: Option<&[f64]>) -> R<Accepted> {
        self.push_verb(verb, args.unwrap_or(&[]))
    }

    /// Append what one call does, or refuse the verb **by name**.
    ///
    /// `verb` is the registered name without the `Camera:` receiver - exactly
    /// `sf_script::camera_program::CameraCall::verb` - and `args` its numbers. A verb not in
    /// the grammar, a refused verb, a wrong argument count, a non-finite number, a window that
    /// ends before it starts, a negative speed, a non-integral figure id, or a 4097th cue is an
    /// error whose message names the verb and the reason.
    ///
    /// `ScriptAddSpline` lands in the refusals: its path is a **file**, and this call carries
    /// only the name. Use [`CameraProgram::push_spline`] for it.
    pub fn push_verb(&mut self, verb: &str, args: &[f64]) -> R<Accepted> {
        if let Some((_, reason)) = REFUSED_VERBS.iter().find(|(name, _)| *name == verb) {
            return Err(err(
                ErrorKind::Unsupported,
                format!("camera verb `{verb}` is refused: {reason}"),
            ));
        }
        if let Some(bad) = args.iter().find(|value| !value.is_finite()) {
            return Err(err(
                ErrorKind::Schema,
                format!("camera verb `{verb}` has a non-finite argument ({bad})"),
            ));
        }
        match verb {
            "ScriptReset" => {
                expect_arity(verb, args, 0)?;
                self.cues.clear();
                self.started = false;
                Ok(Accepted::Reset)
            }
            "ScriptStart" => {
                expect_arity(verb, args, 0)?;
                self.started = true;
                Ok(Accepted::Start)
            }
            VERB_DEACTIVATE => {
                expect_arity(verb, args, 0)?;
                self.started = false;
                Ok(Accepted::Stop)
            }
            VERB_VIEW_ANGLES => {
                expect_arity(verb, args, 2)?;
                let (fx, fy) = match args {
                    [fx, fy] => (*fx, *fy),
                    _ => (0.0, 0.0),
                };
                Ok(Accepted::ViewAngles(fx, fy))
            }
            VERB_RESTORE => {
                expect_arity(verb, args, 0)?;
                Ok(Accepted::NoEffect)
            }
            "ScriptAddDeploy" => {
                expect_arity(verb, args, 8)?;
                let window = window_of(verb, args, 0)?;
                let body = CueBody::Deploy {
                    eye: point_at(verb, args, 2)?,
                    look: point_at(verb, args, 5)?,
                };
                self.push(CameraCue { window, body })
            }
            "ScriptAddLookAt" => {
                expect_arity(verb, args, 6)?;
                let window = window_of(verb, args, 0)?;
                let body = CueBody::LookAt {
                    speed: speed_at(verb, args, 2)?,
                    target: Target::Point(point_at(verb, args, 3)?),
                };
                self.push(CameraCue { window, body })
            }
            "ScriptAddMoveTo" => {
                expect_arity(verb, args, 6)?;
                let window = window_of(verb, args, 0)?;
                let body = CueBody::MoveTo {
                    speed: speed_at(verb, args, 2)?,
                    target: Target::Point(point_at(verb, args, 3)?),
                };
                self.push(CameraCue { window, body })
            }
            "ScriptAddLookAtRelative" => {
                expect_arity(verb, args, 7)?;
                let window = window_of(verb, args, 0)?;
                let body = CueBody::LookAt {
                    speed: speed_at(verb, args, 2)?,
                    target: Target::Figure {
                        npc_id: figure_at(verb, args, 3)?,
                        offset: point_at(verb, args, 4)?,
                    },
                };
                self.push(CameraCue { window, body })
            }
            "ScriptAddMoveToRelative" => {
                expect_arity(verb, args, 7)?;
                let window = window_of(verb, args, 0)?;
                let body = CueBody::MoveTo {
                    speed: speed_at(verb, args, 2)?,
                    target: Target::Figure {
                        npc_id: figure_at(verb, args, 3)?,
                        offset: point_at(verb, args, 4)?,
                    },
                };
                self.push(CameraCue { window, body })
            }
            other => Err(err(
                ErrorKind::Unsupported,
                format!(
                    "camera verb `{other}` is not in the established program grammar: the shipped \
                     helpers emit `ScriptReset`, `ScriptStart`, `ScriptAddDeploy`, \
                     `ScriptAddLookAt`, `ScriptAddLookAtRelative`, `ScriptAddMoveTo`, \
                     `ScriptAddMoveToRelative` and `ScriptAddSpline` \
                     (`script/GdsCameraHelper.lua:40-226`)"
                ),
            )),
        }
    }

    /// Append a spline flight: the window and the path the flight rides.
    ///
    /// `ScriptAddSpline(since, until, speed, path)` names a motion-spline **file**, so the path
    /// cannot travel through [`CameraProgram::push_verb`]: the host reads the file (with
    /// `sf_script::motion_spline::parse`), builds a [`SplinePath`] and hands it over here.
    ///
    /// The window is in seconds, like every other window, and it **is** the flight's duration:
    /// `ScriptAddSpline` overwrites the file's `SetMovementLength` with `until - since`
    /// (`0x7E4083`, `evidence/wave-ah-rea-spline.md`). The `speed` argument is accepted because
    /// the script states it, but it does not enter the path — the engine never stores it
    /// (`0x7E4060` reads only `since` and `until`), and a shipped program states `0` and moves.
    /// A non-finite or negative `speed` is still refused as a schema error rather than carried.
    pub fn push_spline(
        &mut self,
        since: f64,
        until: f64,
        speed: f64,
        path: &SplinePath,
    ) -> R<Accepted> {
        if !since.is_finite() || !until.is_finite() {
            return Err(err(
                ErrorKind::Schema,
                "a spline flight has a non-finite window",
            ));
        }
        if until < since {
            return Err(err(
                ErrorKind::Schema,
                format!("a spline flight ends ({until} s) before it starts ({since} s)"),
            ));
        }
        if until == since {
            // The engine asserts its cursor time is positive (`SetTime`, `0x8B88D0`); a
            // zero-length window would divide the distance by zero.
            return Err(err(
                ErrorKind::Schema,
                format!("a spline flight has a zero-length window at {since} s"),
            ));
        }
        if !speed.is_finite() {
            return Err(err(
                ErrorKind::Schema,
                "a spline flight has a non-finite speed",
            ));
        }
        if speed < 0.0 {
            return Err(err(
                ErrorKind::Schema,
                format!("a spline flight has a negative speed ({speed})"),
            ));
        }
        let window = CameraWindow { since, until };
        let body = CueBody::Spline { path: path.clone() };
        self.push(CameraCue { window, body })
    }

    /// The camera at `seconds` of program time.
    ///
    /// Cues are applied **in program order**; a cue whose window has begun takes the running
    /// state and is sampled at `min(seconds, until)`, so a finished cue leaves the eye where it
    /// ended and a gap holds it there. The last cue to begin wins where two overlap — the
    /// program is a list, and the shipped helpers never overlap a channel (`MoveSince =
    /// MoveUntil`, `:102`).
    pub fn sample<A: FigureAnchors + ?Sized>(&self, seconds: f64, anchors: &A) -> R<FlightSample> {
        if !seconds.is_finite() {
            return Err(err(
                ErrorKind::Schema,
                "camera path sampled at a non-finite time",
            ));
        }
        if !self.started {
            return Err(err(
                ErrorKind::Unsupported,
                "the camera program has no `ScriptStart()`, so it never plays: \
                 `script/GdsCameraHelper.lua:224-228`",
            ));
        }
        let mut eye = self.initial_eye;
        let mut look = self.initial_look;
        for (index, cue) in self.cues.iter().enumerate() {
            if cue.window.since > seconds {
                break;
            }
            let at = seconds.min(cue.window.until);
            match &cue.body {
                CueBody::Deploy {
                    eye: at_eye,
                    look: at_look,
                } => {
                    eye = Some(*at_eye);
                    look = Some(*at_look);
                }
                CueBody::MoveTo { speed, target } => {
                    let from = eye.ok_or_else(|| unknown_start(index))?;
                    let to = resolve(*target, anchors, index)?;
                    eye = Some(ramp(from, to, progress(cue.window, *speed, at)));
                }
                CueBody::LookAt { speed, target } => {
                    let from = look.ok_or_else(|| unknown_start(index))?;
                    let to = resolve(*target, anchors, index)?;
                    look = Some(ramp(from, to, progress(cue.window, *speed, at)));
                }
                CueBody::Spline { path } => {
                    // The flight's clock is its window: `D = until - since` (`0x7E4083`). The
                    // six per-point verbs are evaluated here, at the stated frame rate.
                    let duration = cue.window.until - cue.window.since;
                    let elapsed = (at - cue.window.since).max(0.0);
                    let view = path.sample_flight(elapsed, duration, self.frame_rate(), anchors)?;
                    eye = Some(view.position);
                    if let Some(to) = view.look {
                        look = Some(to);
                    }
                }
            }
        }
        let eye = eye.ok_or_else(|| {
            err(
                ErrorKind::Schema,
                format!("no cue places the camera eye at {seconds} s; the program starts later"),
            )
        })?;
        let look = look.ok_or_else(|| {
            err(
                ErrorKind::Schema,
                format!("no cue states a look point at {seconds} s; the program starts later"),
            )
        })?;
        if !eye.is_finite() || !look.is_finite() {
            return Err(err(
                ErrorKind::Schema,
                format!("the camera at {seconds} s is not finite"),
            ));
        }
        Ok(FlightSample {
            time: seconds,
            eye,
            look,
        })
    }

    fn push(&mut self, cue: CameraCue) -> R<Accepted> {
        if self.cues.len() >= MAX_CUES {
            return Err(err(
                ErrorKind::Limit,
                format!("a camera program holds at most {MAX_CUES} cues"),
            ));
        }
        let index = self.cues.len();
        self.cues.push(cue);
        Ok(Accepted::Cue(index))
    }
}

/// How far along its traverse a cue is at `at`, in `[0, 1]`.
///
/// **The one local law.** The program states the window and the speed; the source states the
/// direction of the speed (`:109`): 1 = arrive exactly at `until`, smaller = faster (arrive
/// early and wait), larger = slower (still short of the target at `until`). `travel = duration ×
/// speed` is the reading that satisfies all three, and it is linear in between — which the
/// program does not state and this module does not claim.
pub fn progress(window: CameraWindow, speed: f64, at: f64) -> f32 {
    let travel = window.duration() * speed;
    if travel > 0.0 {
        (((at - window.since) / travel).clamp(0.0, 1.0)) as f32
    } else {
        // A zero-length window, or speed 0 ("smaller = faster" taken to its limit): the target
        // is reached at once, and the cue waits there for the rest of its window.
        1.0
    }
}

fn ramp(from: Vec3, to: Vec3, t: f32) -> Vec3 {
    from + (to - from).scale(t)
}

fn resolve<A: FigureAnchors + ?Sized>(target: Target, anchors: &A, cue: usize) -> R<Vec3> {
    target.resolve(anchors).ok_or_else(|| {
        err(
            ErrorKind::Unsupported,
            format!(
                "camera cue {cue} targets a figure the caller has no position for; a script id \
                 is not an entity id and this evaluator does not guess one"
            ),
        )
    })
}

fn unknown_start(cue: usize) -> crate::error::Error {
    err(
        ErrorKind::Unsupported,
        format!(
            "camera cue {cue} travels from a position the program does not state: supply it with \
             `CameraProgram::with_initial` (the string carries the destination, not the origin, \
             `script/GdsCameraHelper.lua:106`)"
        ),
    )
}

fn expect_arity(verb: &str, args: &[f64], want: usize) -> R<()> {
    if args.len() == want {
        Ok(())
    } else {
        Err(err(
            ErrorKind::Schema,
            format!(
                "camera verb `{verb}` takes {want} numbers, the call states {}",
                args.len()
            ),
        ))
    }
}

fn number_at(verb: &str, args: &[f64], index: usize) -> R<f64> {
    args.get(index).copied().ok_or_else(|| {
        err(
            ErrorKind::Schema,
            format!("camera verb `{verb}` is missing argument {index}"),
        )
    })
}

fn window_of(verb: &str, args: &[f64], index: usize) -> R<CameraWindow> {
    let since = number_at(verb, args, index)?;
    let until = number_at(verb, args, index.saturating_add(1))?;
    if until < since {
        return Err(err(
            ErrorKind::Schema,
            format!("camera verb `{verb}` ends ({until} s) before it starts ({since} s)"),
        ));
    }
    Ok(CameraWindow { since, until })
}

fn speed_at(verb: &str, args: &[f64], index: usize) -> R<f64> {
    let speed = number_at(verb, args, index)?;
    if speed < 0.0 {
        return Err(err(
            ErrorKind::Schema,
            format!("camera verb `{verb}` has a negative speed ({speed})"),
        ));
    }
    Ok(speed)
}

fn point_at(verb: &str, args: &[f64], index: usize) -> R<Vec3> {
    let x = number_at(verb, args, index)?;
    let y = number_at(verb, args, index.saturating_add(1))?;
    let z = number_at(verb, args, index.saturating_add(2))?;
    Ok(Vec3::new(x as f32, y as f32, z as f32))
}

fn figure_at(verb: &str, args: &[f64], index: usize) -> R<i32> {
    let value = number_at(verb, args, index)?;
    if value.fract() != 0.0 || value < i32::MIN as f64 || value > i32::MAX as f64 {
        return Err(err(
            ErrorKind::Schema,
            format!("camera verb `{verb}` has a figure id that is not an integer ({value})"),
        ));
    }
    Ok(value as i32)
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The spline path: the waypoints a camera flight rides, the clock they ride on, and the six
//! per-point verbs that steer the look.
//!
//! # What the engine does
//!
//! `Camera:ScriptAddSpline(since, until, speed, path)` names a **file** — a motion-spline program
//! (`sf_script::motion_spline` reads it) — and the flight flies the camera along it during its
//! window. The file states the **waypoints**, a `SetMovementLength`, and the **per-point
//! scripts**.
//!
//! The path and clock rules are read out of the golden binary, not out of the file's prose
//! (`evidence/wave-ah-rea-spline.md`, ledger `WAH-11-R1`):
//!
//! * the **point's fourth number** (`MotionSpline_AddSplinePoint(x, y, z, t, …)`,
//!   `CDrwSplinePoint +0x24`) is **dead data**. It is written by the point constructor, by
//!   `SetTime` (`0x8B8F40`) and by the point copy, and it is read by exactly one function,
//!   `GetTime` (`0x8B8ED0`), whose only caller is `CDrwSpline::Save` (`0x8B9620`) — the file
//!   writer. **No evaluator reads it.**
//! * the flight's duration `D` is the **script's window**, `until - since`: `ScriptAddSpline`
//!   overwrites whatever `SetMovementLength` stored (`0x7E4083`), and its `speed` argument is
//!   never stored (`0x7E4060` reads `since` and `until` only).
//! * the camera walks the curve at **constant speed**: `elapsed += dt`, the distance is
//!   `s = (totalLen / D) * elapsed`, and the position is the point at arc length `s`
//!   (`CDrwSplineCursorIntegrated::Advance`, `0x8B8090`). At `elapsed = D` it is at the last
//!   point. The equal-step `D/n` cursor (`0x8B7FF0`) is **dead code**.
//! * the curve between two waypoints is the **Catmull-Rom cubic with tension 1/2**
//!   (`CDrwSpline::Evaluate`, `0x8B9380`), and its arc length is integrated once with
//!   **20,000 chords per segment** (`0x8B8610`; the ctor pushes `0x4E20` at `0x8BAF7A`).
//!
//! # The three residuals the verb wave left, now settled
//!
//! `evidence/wave-am-11-camera.md` (ledger `WAM-11-c1`) reads the three out of the same binary:
//!
//! * **the end-of-flight ease.** The flight's clock advances by `factor * envelope * dt`
//!   (`0x8BC52F`), where `envelope = ((D - elapsed) / slowdown)³` over the last `slowdown`
//!   seconds and `1.0` everywhere else (`0x8BC4E6`..`0x8BC513`). The slowdown is `cursor+0x44`,
//!   written by `MotionSpline_SetSlowDown` (`0x8BBBB0` -> `0x8B8870`) — and **zeroed by the
//!   flight's reset** (`0x8B87CC`), which runs *after* the file has been read
//!   (`0x7E6DAB` loads, `0x7E6DB3` resets). So **every retail flight flies with the ease off**,
//!   and a faithful flight must not carry the file's slowdown.
//! * **the mode-3 double `Advance`.** `LookAtSpline` samples the camera's own path 0.1 s ahead
//!   by running the cursor's `Advance` a **second** time in the same frame (`0x8BC15D`), and
//!   `Advance` opens with the speed ramp (`0x8B80F8`), which *writes* the factor. In mode 3 the
//!   ramp therefore runs **twice per frame**.
//! * **the per-point firing instant.** A point's script runs when the camera's walk **passes**
//!   it — the cursor's segment index advances past it (`CDrwSplineCursor::Advance`,
//!   `0x8B8219`) and the camera's point-reached handler (`0x7E9D70`) runs the point's script. The
//!   comparison is strict (`comiss`/`jbe`, `0x8B81C5`), so the script runs in the first frame whose
//!   arc length is *past* the point; only the **last** point passed in a frame runs; and the last
//!   point of the curve has no segment behind it, so its script never runs at all.
//!
//! # The six per-point verbs, and the rules they carry
//!
//! `evidence/wave-ak-11-rea-verbs.md` (ledger `WAK-11-r1`) establishes all six from the
//! instructions that write and consume them:
//!
//! * **`ScriptSplineLookAtSpline()`** sets the look-at descriptor to **mode 3**, with the camera's
//!   **own** motion spline, and `CDrwLookAt::Update` (`0x8BBF50`, mode-3 branch `0x8BC134`) samples
//!   that spline at **`elapsed + 0.1 s`** (`0xBBAB80`). The target is therefore a point 0.1 s
//!   *ahead along the camera's own path* — continuous, never a per-point step.
//! * **`ScriptSplineLookAtApproachingModifier(v)`** writes the blend factor (`D+0x58`, default
//!   1.0) and `CDrwLookAt::Update` applies `new = old + (target - old) * v` **per frame**, to both
//!   the normalised direction and the target position. The first frame after a reset does not
//!   blend. `v` is a dimensionless **per-frame** factor in `[0, 1]`, so the result depends on the
//!   frame rate — [`DEFAULT_FRAME_RATE`] is **OURS** and stated, because the engine's fps is not
//!   established.
//! * **`ScriptSplineModifyCursorSpeed(v)`** sets the target speed multiplier `A`
//!   (`cursor+0x18`, default 1.0) and **`ScriptSplineModifyCursorSpeedModifier(v)`** the ramp rate
//!   `B` (`cursor+0x14`, default 0.5, **not** reset between flights, in **1/second**).
//!   `CDrwSplineCursor::Advance` (`0x8B80F8`) ramps `f` toward `A` at `B` per second, and the
//!   flight clock advances by `f * dt`.
//! * **`ScriptSplineCreateCutScene(x, y, z, lx, ly, lz, d)`** appends a `0x24`-byte record
//!   (position, look-at point, npc id `-1`, duration in **seconds**) and
//!   `CDrwCutScene::Update` (`0x8BBC70`) runs the records **back-to-back** against a seconds
//!   clock, overriding the flight camera.
//! * **`ScriptSplineCutSceneApproachingModifier(v)`** writes `CS+0x30`, the same per-frame blend,
//!   applied to the cut-scene camera's position and forward vector.
//!
//! **When a per-point script takes effect is the engine's, and it is established**
//! (`evidence/wave-am-11-camera.md`): see the three residuals above. The crossing is made by the
//! **look-ahead** walk while the look in force is the camera's own path, so in a mode-3 flight
//! the point's scripts run 0.1 s of flight time early.
//!
//! # What is ours, and says so
//!
//! * the **frame rate** the per-frame blend (and the cut scene's blend) runs at:
//!   [`DEFAULT_FRAME_RATE`] is a stated 30 Hz assumption, and [`crate::CameraProgram`] lets a
//!   caller state another.
//! * the **the stateful replay is quantised to frames**: a flight that carries a blend, a cursor
//!   speed, a cut scene or an end-of-flight slowdown is evaluated by stepping from the flight's
//!   start at the stated rate, so `sample(t)` is the last frame at or before `t`. A flight without
//!   those verbs keeps the exact continuous clock.
//! * the **within-frame order of a mode-3 crossing**: the engine re-reads the look mode after
//!   the look update (`0x8BC598`), so a waypoint the look-ahead walk crossed changes the *aim*
//!   of that same frame — the target itself rather than the camera's own direction. The replay
//!   path reproduces that; the continuous path (no per-frame state) applies the new state to the
//!   aim of the same instant.
//! * the **file's `SetCorrection`** — the engine adds it to the curve's total length before the
//!   walk (`0x8B8185`), and 743 of the 791 shipped files state a non-zero one. That is the path
//!   lane's rule, not this wave's; it is reported, not modelled (`evidence/wave-am-11-camera.md`
//!   §5).
//!
//! # What is refused, and why
//!
//! [`REFUSED_SPLINE_VERBS`] names each per-point verb this module will not interpret, with the
//! reason. A refusal names the verb, so a caller can say "this cutscene's spline uses
//! `ScriptSplineCreateNpcCutScene` and the npc's live position is not modelled" instead of
//! playing a guessed flight.

use crate::camera_path::FigureAnchors;
use crate::error::{err, ErrorKind, R};
use crate::math::Vec3;

/// The number of chords each segment's arc length is integrated with.
///
/// The engine builds the table once in `CDrwSplineCursorIntegrated`'s constructor
/// (`0x8BAF7A`: `push 0x4e20` = 20,000 sub-samples per segment, `0x8B8610` walks them).
pub const ARC_CHORDS: usize = 20_000;

/// The fewest points a spline may have and still be valid.
///
/// `CDrwSpline::IsValid` (`0x8B98C0`) tests `(end - begin) >= 0xA0`, and a point is `0x28` bytes,
/// so the engine's spline needs at least four points.
pub const MIN_POINTS: usize = 4;

/// The look-ahead `ScriptSplineLookAtSpline` samples the camera's own path at.
///
/// `0x008BC14E  addss xmm0, dword ptr [0xbbab80]`, and `0xBBAB80` holds `0.1f`
/// (`evidence/wave-ak-11-rea-verbs.md` §2).
pub const LOOK_AHEAD_SECONDS: f64 = 0.1;

/// The most frames one stateful replay may step through.
///
/// A stated bound, not a measurement: it keeps an untrusted window (`until - since`) from making
/// the evaluator allocate or loop without limit (`AGENTS.md`, rule "No panics on input").
pub const MAX_REPLAY_FRAMES: u64 = 2_000_000;

/// Why `ScriptSplineCreateNpcCutScene` is refused.
const CUT_NPC: &str = "the npc cut scene resolves the npc's live world position, which is a game \
value and not one of the script's numbers; only `ScriptSplineCreateCutScene`'s stated look-at \
point is modelled";

/// Why the pause and skip verbs are refused.
const PAUSE: &str = "the argument's unit, and its effect on the movement's clock, are not \
established";

/// The per-point verbs this module will not interpret, with the reason it gives.
///
/// The six verbs of `evidence/wave-ak-11-rea-verbs.md` are **not** here: their rules are
/// established and implemented below. What remains is `CreateNpcCutScene` (a live npc position)
/// and the three clock verbs whose units are not established.
pub const REFUSED_SPLINE_VERBS: &[(&str, &str)] = &[
    ("ScriptSplineCreateNpcCutScene", CUT_NPC),
    ("ScriptSplinePause", PAUSE),
    ("ScriptSplineSkipTime", PAUSE),
    ("ScriptSplineCursorGoto", PAUSE),
];

/// The cursor's speed state: the target multiplier and the ramp rate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplineSpeed {
    /// `cursor + 0x18` — the target speed multiplier (default 1.0).
    pub target: f64,
    /// `cursor + 0x14` — the ramp rate, in units of 1/second (default 0.5, not reset).
    pub ramp: f64,
}

impl Default for SplineSpeed {
    fn default() -> Self {
        // The cursor's constructor (`0x008B7EF4`/`0x008B7EFB`/`0x008B7F02`).
        Self {
            target: 1.0,
            ramp: 0.5,
        }
    }
}

/// One cut-scene record (`ScriptSplineCreateCutScene`), exactly the `0x24` bytes the engine
/// appends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CutRecord {
    /// The cut-away camera's position (record `+0x00..+0x08`).
    pub position: Vec3,
    /// The point it looks at (record `+0x0C..+0x14`).
    pub look_at: Vec3,
    /// The npc id at `+0x18`; `-1` for a stated look-at point.
    pub npc_id: i32,
    /// The duration at `+0x1C`, in **seconds**.
    pub seconds: f64,
}

/// What a spline point makes the camera look at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SplineLook {
    /// A fixed point in the world (`ScriptSplineLookAtPosition(x, y, z)`).
    Point(Vec3),
    /// A figure's position plus an offset (`ScriptSplineLookAtNpc(id)` and the
    /// `ScriptSplineAddTargetLookAtOffset` that follows it).
    Figure {
        /// The script's npc id, exactly the number the file carries.
        npc_id: i32,
        /// The offset the file carries, added to the figure's position.
        offset: Vec3,
    },
    /// The camera's **own path**, sampled [`LOOK_AHEAD_SECONDS`] ahead
    /// (`ScriptSplineLookAtSpline`).
    OwnPath,
}

impl SplineLook {
    /// Resolve the target, given something that knows where figures are.
    ///
    /// [`SplineLook::OwnPath`] is `None`: it is not a world point and is resolved by
    /// [`SplinePath::sample_flight`], which has the path.
    pub fn resolve<A: FigureAnchors + ?Sized>(self, anchors: &A) -> Option<Vec3> {
        match self {
            SplineLook::Point(point) => Some(point),
            SplineLook::Figure { npc_id, offset } => {
                anchors.position(npc_id).map(|base| base + offset)
            }
            SplineLook::OwnPath => None,
        }
    }

    /// The same target, moved by an offset (`ScriptSplineAddTargetLookAtOffset`).
    fn offset_by(self, offset: Vec3) -> SplineLook {
        match self {
            SplineLook::Point(point) => SplineLook::Point(point + offset),
            SplineLook::Figure {
                npc_id,
                offset: own,
            } => SplineLook::Figure {
                npc_id,
                offset: own + offset,
            },
            SplineLook::OwnPath => SplineLook::OwnPath,
        }
    }
}

/// One waypoint of a spline: where the camera is, and the state its script leaves in force.
#[derive(Clone, Debug, PartialEq)]
pub struct SplineWaypoint {
    /// The position in the map's world frame.
    pub position: Vec3,
    /// The waypoint's share of the curve's total arc length, in `0.0..=1.0`.
    ///
    /// The engine reaches a waypoint when the distance walked reaches its segment's end, so
    /// this is derived from the geometry alone — no point time enters it.
    pub fraction: f64,
    /// The look target in force from this point on; `None` while the file states none.
    pub look: Option<SplineLook>,
    /// The look-at blend factor in force from this point on (`D+0x58`, default 1.0).
    pub blend: f64,
    /// The cursor speed state in force from this point on.
    pub speed: SplineSpeed,
    /// The cut-scene blend factor in force from this point on (`CS+0x30`, default 1.0).
    pub cut_blend: f64,
    cut: Vec<CutRecord>,
}

impl SplineWaypoint {
    /// The cut-scene records this point appends, in order.
    pub fn cut_scenes(&self) -> &[CutRecord] {
        &self.cut
    }
}

/// The camera at one instant of a spline flight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplineView {
    /// The eye: the flown position, or the cut-scene camera's position.
    pub position: Vec3,
    /// The point the eye looks at; `None` while no look target is in force.
    ///
    /// For a mode-3 look (`ScriptSplineLookAtSpline`) this is `position + the smoothed
    /// direction` — the engine's own output (`0x8BC5C6`), a unit offset, not the path point.
    pub look: Option<Vec3>,
}

/// A spline path: the waypoints, the curve's arc-length table, and the file's own length.
#[derive(Clone, Debug, PartialEq)]
pub struct SplinePath {
    movement_length: Option<f64>,
    waypoints: Vec<SplineWaypoint>,
    /// The waypoints' positions, in order — the control points the curve is sampled from.
    positions: Vec<Vec3>,
    /// The Catmull-Rom chord length of each segment, in order.
    segments: Vec<f64>,
    /// The sum of [`SplinePath::segments`] — the length of the whole curve.
    total: f64,
    /// The end-of-flight ease: the seconds before the flight's end over which the clock slows
    /// down (`cursor+0x44`, `0x8B8870`). Zero — the engine's value in every retail flight — means
    /// the ease is off.
    slowdown: f64,
    /// Does any point carry a verb whose evaluation needs frame-by-frame state?
    stateful: bool,
}

impl SplinePath {
    /// The waypoints, in the order the file writes them.
    pub fn waypoints(&self) -> &[SplineWaypoint] {
        &self.waypoints
    }

    /// The movement length the file states, if it states one.
    pub fn movement_length(&self) -> Option<f64> {
        self.movement_length
    }

    /// The length of the whole curve, in world units.
    pub fn arc_length(&self) -> f64 {
        self.total
    }

    /// The end-of-flight ease: the seconds over which the clock slows down before the flight's
    /// end.
    ///
    /// The engine's `MotionSpline_SetSlowDown(v)` writes `cursor+0x44` (`0x8BBBB0` ->
    /// `0x8B8870`), and the flight's reset zeroes it again before the first frame
    /// (`0x8B87CC`), so **every retail flight flies with the ease off** — the clock advances by
    /// `factor * dt`. A caller that sets the slowdown gets the engine's rule:
    /// `envelope = ((D - elapsed) / slowdown)³` over the last `slowdown` seconds
    /// (`0x8BC4E6`).
    pub fn slowdown(&self) -> f64 {
        self.slowdown
    }

    /// Does the path carry a blend, a cursor speed, a cut scene or an end-of-flight slowdown?
    ///
    /// Such a flight is evaluated frame by frame (the engine's per-frame rules); the rest keeps
    /// the exact continuous clock.
    pub fn is_stateful(&self) -> bool {
        self.stateful
    }

    /// The camera's position `elapsed` seconds into a movement of `duration` seconds.
    ///
    /// The engine's rule: the distance walked is `arc_length * elapsed / duration`
    /// (`0x8B8090`). Before the start the camera is at the first point; at
    /// `elapsed = duration` it is at the last point exactly; past the end it stays there.
    pub fn position_at(&self, elapsed: f64, duration: f64) -> Vec3 {
        let fraction = fraction_of(elapsed, duration);
        let Some(first) = self.waypoints.first() else {
            return Vec3::ZERO;
        };
        if self.total <= 0.0 || fraction <= 0.0 {
            return first.position;
        }
        if fraction >= 1.0 {
            return self
                .waypoints
                .last()
                .map_or(first.position, |waypoint| waypoint.position);
        }
        let target = fraction * self.total;
        let mut before = 0.0f64;
        for (segment, length) in self.segments.iter().enumerate() {
            if *length > 0.0 && target < before + *length {
                if let Some(point) = sample_segment(&self.positions, segment, target - before) {
                    return point;
                }
                break;
            }
            before += *length;
        }
        self.waypoints
            .last()
            .map_or(first.position, |waypoint| waypoint.position)
    }

    /// The look target in force `elapsed` seconds into a movement of `duration` seconds.
    ///
    /// The target of the waypoint the camera has passed; `None` while the file states none yet. A
    /// waypoint is passed at its arc-length fraction, so the switch is a property of the geometry,
    /// not of the dead per-point times.
    pub fn look_at(&self, elapsed: f64, duration: f64) -> Option<SplineLook> {
        self.waypoint_at(elapsed, duration)
            .and_then(|waypoint| waypoint.look)
    }

    /// The waypoint in force `elapsed` seconds into a movement of `duration` seconds.
    ///
    /// The waypoint the camera has **passed** — see [`SplinePath::crossed`].
    pub fn waypoint_at(&self, elapsed: f64, duration: f64) -> Option<&SplineWaypoint> {
        let fraction = fraction_of(elapsed, duration);
        self.waypoints.get(self.crossed(fraction))
    }

    /// The waypoint the camera has **passed** at `fraction` of the curve.
    ///
    /// The engine's rule (`CDrwSplineCursor::Advance`, `0x8B8219`): the cursor walks the curve and
    /// keeps the index of the segment it is in; when that index advances, the point's script runs
    /// (`0x8B822B` -> the camera's point-reached handler, `0x7E9D70`, which runs the script of
    /// the point it is given). The camera is in segment `k` while the walk is between point `k`
    /// and point `k+1`, so **point `k`'s script runs when the camera leaves point `k`**, and the
    /// comparison is strict (`comiss`/`jbe`, `0x8B81C5`): a point is passed once the walk is
    /// *past* it.
    ///
    /// The last waypoint has no segment behind it, so its script never runs: the engine's walk
    /// fails at the end of the curve (`0x8B81EF`), and the state in force stays with the point
    /// before it.
    pub fn crossed(&self, fraction: f64) -> usize {
        let last = self.waypoints.len().saturating_sub(2);
        let mut crossed = 0;
        for (index, waypoint) in self.waypoints.iter().enumerate().skip(1) {
            if waypoint.fraction >= fraction {
                break;
            }
            crossed = index;
        }
        crossed.min(last)
    }

    /// The camera `elapsed` seconds into a flight of `duration` seconds, with the six per-point
    /// verbs applied.
    ///
    /// A path without a blend, a cursor speed or a cut scene is a pure function of `elapsed`; the
    /// others are replayed from the flight's start at `frame_rate` frames per second, because the
    /// engine applies their effects **per frame** (`evidence/wave-ak-11-rea-verbs.md` §3, §5).
    /// The replay is deterministic: the same path, duration, time and frame rate always give the
    /// same sample.
    pub fn sample_flight<A: FigureAnchors + ?Sized>(
        &self,
        elapsed: f64,
        duration: f64,
        frame_rate: f64,
        anchors: &A,
    ) -> R<SplineView> {
        if !self.stateful {
            return self.continuous(elapsed, duration, anchors);
        }
        if !frame_rate.is_finite() || frame_rate <= 0.0 {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "a per-frame spline evaluation needs a positive frame rate, got {frame_rate}"
                ),
            ));
        }
        let elapsed = if elapsed.is_finite() {
            elapsed.max(0.0)
        } else {
            0.0
        };
        let frames = (elapsed * frame_rate).floor();
        if !frames.is_finite() || frames < 0.0 || frames > MAX_REPLAY_FRAMES as f64 {
            return Err(err(
                ErrorKind::Limit,
                format!(
                    "a spline replay at {} s and {frame_rate} fps would step more than \
                     {MAX_REPLAY_FRAMES} frames",
                    elapsed
                ),
            ));
        }
        let mut replay = Replay::new(self, duration, anchors);
        // The engine's first advance runs the first point's script (`0x8B822B`).
        replay.fire(self.crossed(0.0));
        if frames <= 0.0 {
            replay.initial_view()?;
            return replay.view();
        }
        let dt = 1.0 / frame_rate;
        for _ in 0..frames as u64 {
            replay.step(dt)?;
        }
        replay.view()
    }

    /// The continuous reading: no per-frame state is in force.
    fn continuous<A: FigureAnchors + ?Sized>(
        &self,
        elapsed: f64,
        duration: f64,
        anchors: &A,
    ) -> R<SplineView> {
        let eye = self.position_at(elapsed, duration);
        let fraction = fraction_of(elapsed, duration);
        let crossed = self.crossed(fraction);
        let Some(waypoint) = self.waypoints.get(crossed) else {
            return Ok(SplineView {
                position: eye,
                look: None,
            });
        };
        // The raw target of this frame: the mode in force when the look update starts.
        let raw = match waypoint.look {
            None => None,
            Some(SplineLook::OwnPath) => self.path_ahead(elapsed, duration),
            Some(other) => Some(other.resolve(anchors).ok_or_else(|| {
                err(
                    ErrorKind::Unsupported,
                    "a spline looks at a figure the caller has no position for; a script id is \
                     not an entity id and this evaluator does not guess one",
                )
            })?),
        };
        // The engine's look-at update runs the cursor's `Advance` a second time, 0.1 s ahead, and
        // that walk crosses the waypoints it passes: their scripts run that much early. The engine
        // re-reads the look mode after the update, so a waypoint the look-ahead walk crossed
        // changes this frame's aim from "the camera's own direction" to the target itself.
        let after = if matches!(waypoint.look, Some(SplineLook::OwnPath)) {
            self.crossed(fraction_of(elapsed + LOOK_AHEAD_SECONDS, duration))
        } else {
            crossed
        };
        let look = match self.waypoints.get(after).and_then(|waypoint| waypoint.look) {
            // Mode 3: the camera's position plus the smoothed direction.
            Some(SplineLook::OwnPath) => Some(self.along_path(eye, elapsed, duration)),
            // Modes 1 and 2: the target itself.
            Some(_) => raw,
            None => None,
        };
        Ok(SplineView {
            position: eye,
            look,
        })
    }

    /// The mode-3 raw target: the camera's own path, [`LOOK_AHEAD_SECONDS`] ahead.
    ///
    /// `None` past the end of the flight: the engine's `Advance` fails there and the frame has no
    /// look target at all.
    fn path_ahead(&self, elapsed: f64, duration: f64) -> Option<Vec3> {
        let ahead = elapsed + LOOK_AHEAD_SECONDS;
        if ahead <= duration {
            Some(self.position_at(ahead, duration))
        } else {
            None
        }
    }

    /// The mode-3 look point: the camera's own path, [`LOOK_AHEAD_SECONDS`] ahead.
    ///
    /// Past the end of the curve the engine's `Advance` fails and it keeps the previous
    /// orientation, so the direction is frozen at the last 0.1 s of the path.
    fn along_path(&self, eye: Vec3, elapsed: f64, duration: f64) -> Vec3 {
        match self.path_ahead(elapsed, duration) {
            Some(target) => eye + (target - eye).normalize_or(Vec3::Y),
            None => {
                let end = self.position_at(duration, duration);
                let from = self.position_at((duration - LOOK_AHEAD_SECONDS).max(0.0), duration);
                eye + (end - from).normalize_or(Vec3::Y)
            }
        }
    }
}

/// The fraction of the movement `elapsed` seconds into a movement of `duration` seconds.
fn fraction_of(elapsed: f64, duration: f64) -> f64 {
    if !duration.is_finite() || duration <= 0.0 {
        return if elapsed > 0.0 { 1.0 } else { 0.0 };
    }
    if !elapsed.is_finite() {
        return 0.0;
    }
    (elapsed / duration).clamp(0.0, 1.0)
}

/// The four control points of segment `segment`: `(previous, current, next, following)`.
///
/// `Evaluate` (`0x8B9380`) fetches indices `seg-1, seg, seg+1, seg+2` clamped to `[0, n-1]`.
fn control_points(positions: &[Vec3], segment: usize) -> Option<(Vec3, Vec3, Vec3, Vec3)> {
    let last = positions.len().checked_sub(1)?;
    let current = *positions.get(segment)?;
    let next = *positions.get(segment.checked_add(1)?)?;
    let previous = *positions.get(segment.saturating_sub(1))?;
    let following = *positions.get(segment.saturating_add(2).min(last))?;
    Some((previous, current, next, following))
}

/// The uniform cubic of `Evaluate` (`0x8B9380`), tension 1/2:
///
/// `p(t) = 0.5 * (2*p1 + (-p0+p2)t + (2p0-5p1+4p2-p3)t² + (-p0+3p1-3p2+p3)t³)`.
fn catmull_rom(previous: Vec3, current: Vec3, next: Vec3, following: Vec3, amount: f32) -> Vec3 {
    let squared = amount * amount;
    let cubed = squared * amount;
    let base = current.scale(2.0);
    let linear = (next - previous).scale(amount);
    let quadratic =
        (previous.scale(2.0) - current.scale(5.0) + next.scale(4.0) - following).scale(squared);
    let cubic = (current.scale(3.0) - next.scale(3.0) + following - previous).scale(cubed);
    (base + linear + quadratic + cubic).scale(0.5)
}

/// The chord length of one segment, integrated at [`ARC_CHORDS`].
fn segment_length(positions: &[Vec3], segment: usize) -> f64 {
    let Some((previous, current, next, following)) = control_points(positions, segment) else {
        return 0.0;
    };
    let mut walked = 0.0f64;
    let mut at = current;
    for chord in 1..=ARC_CHORDS {
        let amount = chord as f32 / ARC_CHORDS as f32;
        let point = catmull_rom(previous, current, next, following, amount);
        walked += f64::from((point - at).length());
        at = point;
    }
    walked
}

/// The position `distance` along segment `segment`, by walking the same chords the table was
/// built from (`Advance` re-evaluates per sample, `0x8B8270..0x8B835D`).
fn sample_segment(positions: &[Vec3], segment: usize, distance: f64) -> Option<Vec3> {
    let (previous, current, next, following) = control_points(positions, segment)?;
    if distance <= 0.0 {
        return Some(current);
    }
    let mut walked = 0.0f64;
    let mut at = current;
    for chord in 1..=ARC_CHORDS {
        let amount = chord as f32 / ARC_CHORDS as f32;
        let point = catmull_rom(previous, current, next, following, amount);
        if walked + f64::from((point - at).length()) >= distance {
            return Some(point);
        }
        walked += f64::from((point - at).length());
        at = point;
    }
    Some(next)
}

/// A point as it is read, before the curve is laid through it.
#[derive(Clone, Debug, PartialEq)]
struct PendingPoint {
    position: Vec3,
    look: Option<SplineLook>,
    blend: f64,
    speed: SplineSpeed,
    cut_blend: f64,
    cut: Vec<CutRecord>,
}

/// Builds a [`SplinePath`] from a motion-spline file's contents.
///
/// The seam is the file's own vocabulary: the engine's registered verb names and their numbers,
/// exactly as the camera program's seam is (`sf_script::camera_program`). A host reads the file
/// with `sf_script::motion_spline::parse` and hands the points over here. The point's time is
/// **not** part of the seam: the engine never reads it (`WAH-11-R1`).
#[derive(Clone, Debug)]
pub struct SplineBuilder {
    movement_length: Option<f64>,
    points: Vec<PendingPoint>,
    look: Option<SplineLook>,
    blend: f64,
    speed: SplineSpeed,
    cut_blend: f64,
    slowdown: f64,
    stateful: bool,
}

impl Default for SplineBuilder {
    fn default() -> Self {
        Self {
            movement_length: None,
            points: Vec::new(),
            look: None,
            blend: 1.0,
            speed: SplineSpeed::default(),
            cut_blend: 1.0,
            slowdown: 0.0,
            stateful: false,
        }
    }
}

impl SplineBuilder {
    /// An empty builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// The movement's length in seconds (`MotionSpline_SetMovementLength`).
    ///
    /// Carried, not used for timing: a `ScriptAddSpline` flight's duration is its window.
    pub fn movement_length(&mut self, seconds: f64) -> R<()> {
        if !seconds.is_finite() {
            return Err(err(
                ErrorKind::Schema,
                "the spline's movement length is not finite",
            ));
        }
        if seconds <= 0.0 {
            return Err(err(
                ErrorKind::Schema,
                format!("the spline's movement length is not positive ({seconds})"),
            ));
        }
        self.movement_length = Some(seconds);
        Ok(())
    }

    /// The end-of-flight ease: the seconds over which the clock slows down before the flight's
    /// end (`MotionSpline_SetSlowDown`, `cursor+0x44`).
    ///
    /// The engine's rule (`0x8BC4E6`): over the last `seconds` of the flight the clock advances
    /// by `factor * envelope * dt` with `envelope = ((D - elapsed) / seconds)³`. Zero — the value
    /// every retail flight flies with, because the flight's reset zeroes the cursor's field
    /// (`0x8B87CC`) after the file has been read — means the ease is off and the clock advances by
    /// `factor * dt`.
    ///
    /// A slowdown makes the flight **stateful**: the clock is then integrated frame by frame, like
    /// a flight with a blend or a cursor speed.
    pub fn slowdown(&mut self, seconds: f64) -> R<()> {
        if !seconds.is_finite() {
            return Err(err(
                ErrorKind::Schema,
                "the spline's end-of-flight slowdown is not finite",
            ));
        }
        if seconds < 0.0 {
            return Err(err(
                ErrorKind::Schema,
                format!("the spline's end-of-flight slowdown is negative ({seconds})"),
            ));
        }
        self.slowdown = seconds;
        if seconds > 0.0 {
            self.stateful = true;
        }
        Ok(())
    }

    /// One point of the spline.
    ///
    /// `script` is the point's per-point program: the engine's verb names and their numbers.
    /// The point's time is deliberately absent — the engine writes it and never reads it.
    pub fn point(&mut self, position: [f64; 3], script: &[(&str, &[f64])]) -> R<()> {
        let mut look = self.look;
        let mut blend = self.blend;
        let mut speed = self.speed;
        let mut cut_blend = self.cut_blend;
        let mut cut: Vec<CutRecord> = Vec::new();
        for (verb, args) in script {
            apply_spline_verb(
                verb,
                args,
                &mut look,
                &mut blend,
                &mut speed,
                &mut cut_blend,
                &mut cut,
                &mut self.stateful,
            )?;
        }
        if !position.iter().all(|value| value.is_finite()) {
            return Err(err(
                ErrorKind::Schema,
                "a spline point has a non-finite position",
            ));
        }
        self.look = look;
        self.blend = blend;
        self.speed = speed;
        self.cut_blend = cut_blend;
        self.points.push(PendingPoint {
            position: Vec3::new(position[0] as f32, position[1] as f32, position[2] as f32),
            look,
            blend,
            speed,
            cut_blend,
            cut,
        });
        Ok(())
    }

    /// Lay the curve through the points and produce the path.
    ///
    /// Refuses only what the path cannot be built from: fewer than four points (the engine's own
    /// `IsValid` bound), or a per-point verb whose meaning is not established. The per-point
    /// times are never consulted.
    pub fn build(self) -> R<SplinePath> {
        if self.points.is_empty() {
            return Err(err(ErrorKind::Schema, "the spline states no points"));
        }
        if self.points.len() < MIN_POINTS {
            return Err(err(
                ErrorKind::Unsupported,
                format!(
                    "the spline states {} points, and the engine's `CDrwSpline::IsValid` \
                     (`0x8B98C0`) requires at least {MIN_POINTS}",
                    self.points.len()
                ),
            ));
        }
        let positions: Vec<Vec3> = self.points.iter().map(|point| point.position).collect();
        let segments: Vec<f64> = (0..positions.len().saturating_sub(1))
            .map(|segment| segment_length(&positions, segment))
            .collect();
        let total: f64 = segments.iter().sum();
        let mut cumulative = 0.0f64;
        let mut fractions: Vec<f64> = Vec::with_capacity(positions.len());
        fractions.push(0.0);
        for length in &segments {
            cumulative += *length;
            fractions.push(if total > 0.0 { cumulative / total } else { 0.0 });
        }
        let waypoints = self
            .points
            .iter()
            .zip(fractions.iter())
            .map(|(point, fraction)| SplineWaypoint {
                position: point.position,
                fraction: *fraction,
                look: point.look,
                blend: point.blend,
                speed: point.speed,
                cut_blend: point.cut_blend,
                cut: point.cut.clone(),
            })
            .collect();
        Ok(SplinePath {
            movement_length: self.movement_length,
            waypoints,
            positions,
            segments,
            total,
            slowdown: self.slowdown,
            stateful: self.stateful,
        })
    }
}

/// Apply one per-point verb to the state in force.
#[allow(clippy::too_many_arguments)]
fn apply_spline_verb(
    verb: &str,
    args: &[f64],
    look: &mut Option<SplineLook>,
    blend: &mut f64,
    speed: &mut SplineSpeed,
    cut_blend: &mut f64,
    cut: &mut Vec<CutRecord>,
    stateful: &mut bool,
) -> R<()> {
    if let Some((_, reason)) = REFUSED_SPLINE_VERBS.iter().find(|(name, _)| *name == verb) {
        return Err(err(
            ErrorKind::Unsupported,
            format!("spline verb `{verb}` is refused: {reason}"),
        ));
    }
    match verb {
        "ScriptSplineLookAtPosition" => {
            *look = Some(SplineLook::Point(point_of(verb, args)?));
        }
        "ScriptSplineLookAtNpc" => {
            *look = Some(SplineLook::Figure {
                npc_id: figure_of(verb, args)?,
                offset: Vec3::ZERO,
            });
        }
        "ScriptSplineAddTargetLookAtOffset" => {
            let offset = point_of(verb, args)?;
            let current = look.ok_or_else(|| {
                err(
                    ErrorKind::Schema,
                    format!("spline verb `{verb}` adds an offset to a target that is not set"),
                )
            })?;
            *look = Some(current.offset_by(offset));
        }
        "ScriptSplineLookAtSpline" => {
            expect_numbers(verb, args, 0)?;
            *look = Some(SplineLook::OwnPath);
        }
        "ScriptSplineLookAtApproachingModifier" => {
            *blend = blend_of(verb, args)?;
            *stateful = true;
        }
        "ScriptSplineModifyCursorSpeed" => {
            speed.target = speed_of(verb, args)?;
            *stateful = true;
        }
        "ScriptSplineModifyCursorSpeedModifier" => {
            speed.ramp = rate_of(verb, args)?;
            *stateful = true;
        }
        "ScriptSplineCreateCutScene" => {
            expect_numbers(verb, args, 7)?;
            let position = point_of(verb, args)?;
            let look_at = point_from(verb, args, 3)?;
            let seconds = args.get(6).copied().unwrap_or(f64::NAN);
            if !seconds.is_finite() || seconds <= 0.0 {
                return Err(err(
                    ErrorKind::Schema,
                    format!(
                        "spline verb `{verb}` has a duration that is not positive seconds \
                         ({seconds})"
                    ),
                ));
            }
            cut.push(CutRecord {
                position,
                look_at,
                npc_id: -1,
                seconds,
            });
            *stateful = true;
        }
        "ScriptSplineCutSceneApproachingModifier" => {
            *cut_blend = blend_of(verb, args)?;
            *stateful = true;
        }
        other => {
            return Err(err(
                ErrorKind::Unsupported,
                format!(
                    "spline verb `{other}` is not in the established per-point grammar: the \
                     shipped per-point verbs are `ScriptSplineLookAtPosition`, \
                     `ScriptSplineLookAtNpc`, `ScriptSplineAddTargetLookAtOffset`, \
                     `ScriptSplineLookAtSpline`, `ScriptSplineLookAtApproachingModifier`, \
                     `ScriptSplineModifyCursorSpeed`, `ScriptSplineModifyCursorSpeedModifier`, \
                     `ScriptSplineCreateCutScene` and `ScriptSplineCutSceneApproachingModifier`"
                ),
            ))
        }
    }
    Ok(())
}

fn expect_numbers(verb: &str, args: &[f64], want: usize) -> R<()> {
    if args.len() != want {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "spline verb `{verb}` takes {want} number(s), the call states {}",
                args.len()
            ),
        ));
    }
    if args.iter().any(|value| !value.is_finite()) {
        return Err(err(
            ErrorKind::Schema,
            format!("spline verb `{verb}` has a non-finite number"),
        ));
    }
    Ok(())
}

fn point_of(verb: &str, args: &[f64]) -> R<Vec3> {
    point_from(verb, args, 0)
}

fn point_from(verb: &str, args: &[f64], index: usize) -> R<Vec3> {
    let x = args.get(index).copied();
    let y = args.get(index.saturating_add(1)).copied();
    let z = args.get(index.saturating_add(2)).copied();
    let (Some(x), Some(y), Some(z)) = (x, y, z) else {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "spline verb `{verb}` takes a point at argument {index}, the call states {} \
                 number(s)",
                args.len()
            ),
        ));
    };
    if !x.is_finite() || !y.is_finite() || !z.is_finite() {
        return Err(err(
            ErrorKind::Schema,
            format!("spline verb `{verb}` has a non-finite point"),
        ));
    }
    Ok(Vec3::new(x as f32, y as f32, z as f32))
}

fn figure_of(verb: &str, args: &[f64]) -> R<i32> {
    expect_numbers(verb, args, 1)?;
    let value = args.first().copied().unwrap_or(f64::NAN);
    if value.fract() != 0.0 || value < i32::MIN as f64 || value > i32::MAX as f64 {
        return Err(err(
            ErrorKind::Schema,
            format!("spline verb `{verb}` has a figure id that is not an integer ({value})"),
        ));
    }
    Ok(value as i32)
}

/// A blend factor: one finite number (`D+0x58` or `CS+0x30`).
fn blend_of(verb: &str, args: &[f64]) -> R<f64> {
    expect_numbers(verb, args, 1)?;
    Ok(args.first().copied().unwrap_or(1.0))
}

/// A speed multiplier: finite and not negative (`cursor+0x18`).
fn speed_of(verb: &str, args: &[f64]) -> R<f64> {
    expect_numbers(verb, args, 1)?;
    let value = args.first().copied().unwrap_or(f64::NAN);
    if value < 0.0 {
        return Err(err(
            ErrorKind::Schema,
            format!("spline verb `{verb}` has a negative speed multiplier ({value})"),
        ));
    }
    Ok(value)
}

/// A ramp rate in 1/second: finite and not negative (`cursor+0x14`).
fn rate_of(verb: &str, args: &[f64]) -> R<f64> {
    expect_numbers(verb, args, 1)?;
    let value = args.first().copied().unwrap_or(f64::NAN);
    if value < 0.0 {
        return Err(err(
            ErrorKind::Schema,
            format!("spline verb `{verb}` has a negative ramp rate ({value})"),
        ));
    }
    Ok(value)
}

/// The cut-scene controller's state (`CS` after `ms+0x7C`).
#[derive(Clone, Debug, PartialEq)]
struct CutState {
    clock: f64,
    records: Vec<CutRecord>,
    captured: bool,
    position: Vec3,
    forward: Vec3,
}

impl Default for CutState {
    fn default() -> Self {
        Self {
            clock: 0.0,
            records: Vec::new(),
            captured: false,
            position: Vec3::ZERO,
            forward: Vec3::Y,
        }
    }
}

/// A frame-by-frame replay of a stateful flight.
///
/// The engine updates these states **per frame** (`evidence/wave-ak-11-rea-verbs.md` §3, §4, §5),
/// so the replay starts at the flight's reset and steps at the stated rate. It holds no clock of
/// its own: the frame rate is an argument, so the same call always gives the same sample.
struct Replay<'a, A: FigureAnchors + ?Sized> {
    path: &'a SplinePath,
    duration: f64,
    anchors: &'a A,
    tau: f64,
    factor: f64,
    /// The last waypoint whose script has run — the engine's `cursor+0x30`.
    fired: Option<usize>,
    look: Option<SplineLook>,
    blend: f64,
    speed: SplineSpeed,
    cut_blend: f64,
    smoothed_dir: Option<Vec3>,
    smoothed_target: Option<Vec3>,
    initialised: bool,
    cut: CutState,
    cut_active: bool,
    eye: Vec3,
    look_dir: Option<Vec3>,
    view_look: Option<Vec3>,
}

impl<'a, A: FigureAnchors + ?Sized> Replay<'a, A> {
    fn new(path: &'a SplinePath, duration: f64, anchors: &'a A) -> Self {
        Replay {
            path,
            duration,
            anchors,
            tau: 0.0,
            factor: 1.0,
            fired: None,
            look: None,
            blend: 1.0,
            speed: SplineSpeed::default(),
            cut_blend: 1.0,
            smoothed_dir: None,
            smoothed_target: None,
            initialised: false,
            cut: CutState::default(),
            cut_active: false,
            eye: path.position_at(0.0, duration),
            look_dir: None,
            view_look: None,
        }
    }

    /// Run the script of the waypoint the camera has passed.
    ///
    /// The engine's rule (`0x8B8219`): the cursor's segment index advances past the point, and
    /// the camera's point-reached handler runs **that** point's script — once per advance, so
    /// only the last point passed in a frame runs.
    fn fire(&mut self, crossed: usize) {
        if self.fired.is_some_and(|last| crossed <= last) {
            return;
        }
        self.fired = Some(crossed);
        let Some(waypoint) = self.path.waypoints().get(crossed) else {
            return;
        };
        self.look = waypoint.look;
        self.blend = waypoint.blend;
        self.speed = waypoint.speed;
        self.cut_blend = waypoint.cut_blend;
        for record in waypoint.cut_scenes() {
            self.cut.records.push(*record);
        }
    }

    /// One frame, in the engine's order: advance the clock with the factor in force, ramp the
    /// factor (the factor flies one frame behind the ramp), walk the curve — crossing the
    /// waypoints it passes — then update the look and the cut scene.
    fn step(&mut self, dt: f64) -> R<()> {
        // The engine's clock (`0x8BC52F`): `elapsed += factor * envelope * dt`.
        self.tau += self.factor * self.envelope() * dt;
        self.ramp(dt);
        self.fire(self.path.crossed(fraction_of(self.tau, self.duration)));
        self.eye = self.path.position_at(self.tau, self.duration);
        self.update_look(dt)?;
        self.update_cut(dt)?;
        Ok(())
    }

    /// The end-of-flight ease (`0x8BC4E6`).
    ///
    /// `((D - elapsed) / slowdown)³` over the last `slowdown` seconds of the flight, and `1.0`
    /// everywhere else — which is every retail flight, because the flight's reset zeroes the
    /// cursor's slowdown (`0x8B87CC`) after the file has been read.
    fn envelope(&self) -> f64 {
        let slowdown = self.path.slowdown();
        if slowdown <= 0.0 {
            return 1.0;
        }
        let remaining = self.duration - self.tau;
        if remaining <= 0.0 || remaining >= slowdown {
            return 1.0;
        }
        let ratio = remaining / slowdown;
        ratio * ratio * ratio
    }

    /// The cursor's speed ramp (`0x8B80F8`): the factor travels toward the target at the ramp
    /// rate per second and is clamped at the target.
    fn ramp(&mut self, dt: f64) {
        if self.speed.target > self.factor {
            self.factor = (self.factor + self.speed.ramp * dt).min(self.speed.target);
        } else if self.speed.target < self.factor {
            self.factor = (self.factor - self.speed.ramp * dt).max(self.speed.target);
        }
    }

    /// The state before the first frame: the look is initialised without blending.
    fn initial_view(&mut self) -> R<()> {
        self.eye = self.path.position_at(self.tau, self.duration);
        self.update_look(0.0)
    }

    /// `CDrwLookAt::Update` (`0x8BBF50`): the raw target, then the per-frame blend.
    fn update_look(&mut self, dt: f64) -> R<()> {
        let Some(look) = self.look else {
            self.view_look = None;
            self.look_dir = None;
            return Ok(());
        };
        let camera = self.eye;
        let target = match look {
            SplineLook::OwnPath => {
                // The look-ahead advance (`0x8BC15D`): the cursor's `Advance` runs a **second**
                // time in the same frame, so the speed ramp runs a second time, and the walk it
                // makes crosses the waypoints 0.1 s ahead — their scripts run that much early.
                self.ramp(dt);
                let ahead = self.tau + LOOK_AHEAD_SECONDS;
                if ahead <= self.duration {
                    let target = self.path.position_at(ahead, self.duration);
                    self.fire(self.path.crossed(fraction_of(ahead, self.duration)));
                    target
                } else if let Some(dir) = self.look_dir {
                    // `Advance` failed past the end: the engine keeps the previous orientation.
                    camera + dir
                } else {
                    let end = self.path.position_at(self.duration, self.duration);
                    let from = self
                        .path
                        .position_at((self.duration - LOOK_AHEAD_SECONDS).max(0.0), self.duration);
                    camera + (end - from).normalize_or(Vec3::Y)
                }
            }
            SplineLook::Point(point) => point,
            SplineLook::Figure { npc_id, offset } => self
                .anchors
                .position(npc_id)
                .map(|base| base + offset)
                .ok_or_else(|| {
                    err(
                        ErrorKind::Unsupported,
                        "a spline looks at a figure the caller has no position for; a script id \
                         is not an entity id and this evaluator does not guess one",
                    )
                })?,
        };
        let direction = (target - camera).normalize_or(
            self.smoothed_dir
                .unwrap_or_else(|| Vec3::new(0.0, 0.0, 1.0)),
        );
        let factor = self.blend as f32;
        if !self.initialised {
            // The first frame after the reset does not blend (`0x8BBFD7`).
            self.smoothed_dir = Some(direction);
            self.smoothed_target = Some(target);
            self.initialised = true;
        } else {
            let old_dir = self.smoothed_dir.unwrap_or(direction);
            self.smoothed_dir =
                Some((old_dir + (direction - old_dir).scale(factor)).normalize_or(old_dir));
            let old_target = self.smoothed_target.unwrap_or(target);
            self.smoothed_target = Some(old_target + (target - old_target).scale(factor));
        }
        // The engine re-reads the look mode after the update (`0x8BC598`), so a waypoint the
        // look-ahead walk crossed changes this frame's aim.
        if matches!(self.look, Some(SplineLook::OwnPath)) {
            // Mode 3 aims at `cameraPosition + smoothedDir` (`0x8BC5C6`).
            let direction = self.smoothed_dir.unwrap_or(Vec3::Y);
            self.look_dir = Some(direction);
            self.view_look = Some(camera + direction);
        } else {
            self.view_look = self.smoothed_target;
        }
        Ok(())
    }

    /// `CDrwCutScene::Update` (`0x8BBC70`): records run back-to-back against a seconds clock.
    fn update_cut(&mut self, dt: f64) -> R<()> {
        if self.cut.records.is_empty() {
            self.cut_active = false;
            return Ok(());
        }
        if !self.cut.captured {
            self.cut.position = self.eye;
            self.cut.forward = self
                .look_dir
                .or_else(|| self.view_look.map(|look| look - self.eye))
                .map(|dir| dir.normalize_or(Vec3::Y))
                .ok_or_else(|| {
                    err(
                        ErrorKind::Unsupported,
                        "a cut scene begins before the flight states an orientation, so the \
                         pose it blends from is not established",
                    )
                })?;
            self.cut.captured = true;
        }
        self.cut.clock += dt;
        let mut accumulated = 0.0f64;
        let mut live = None;
        for record in &self.cut.records {
            accumulated += record.seconds;
            if accumulated > self.cut.clock {
                live = Some(*record);
                break;
            }
        }
        let Some(record) = live else {
            // The list is exhausted: reset, and the flight camera resumes.
            self.cut.clock = 0.0;
            self.cut.records.clear();
            self.cut.captured = false;
            self.cut_blend = 1.0;
            self.cut_active = false;
            return Ok(());
        };
        let target = if record.npc_id == -1 {
            record.look_at
        } else {
            self.anchors
                .position(record.npc_id)
                .map(|base| base + record.look_at)
                .ok_or_else(|| {
                    err(
                        ErrorKind::Unsupported,
                        "a cut scene looks at a figure the caller has no position for; a script \
                         id is not an entity id and this evaluator does not guess one",
                    )
                })?
        };
        let factor = self.cut_blend as f32;
        self.cut.position = self.cut.position + (record.position - self.cut.position).scale(factor);
        let direction = (target - record.position).normalize_or(self.cut.forward);
        self.cut.forward = self.cut.forward + (direction - self.cut.forward).scale(factor);
        self.cut_active = true;
        Ok(())
    }

    fn view(&self) -> R<SplineView> {
        let view = if self.cut_active && self.cut.captured {
            SplineView {
                position: self.cut.position,
                look: Some(self.cut.position + self.cut.forward),
            }
        } else {
            SplineView {
                position: self.eye,
                look: self.view_look,
            }
        };
        if !view.position.is_finite() || view.look.is_some_and(|look| !look.is_finite()) {
            return Err(err(ErrorKind::Schema, "a spline sample is not finite"));
        }
        Ok(view)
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

    /// Five collinear waypoints, x = 0 .. 40: the curve is 40 world units long.
    const STRAIGHT: &str = "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(0,100,0);]] )\n\
        Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
        Camera:MotionSpline_AddSplinePoint( 20.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
        Camera:MotionSpline_AddSplinePoint( 30.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
        Camera:MotionSpline_AddSplinePoint( 40.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
        Camera:MotionSpline_SetMovementLength( 10.000000 )\n";

    /// The path a file reader builds: the file's points, nothing else. It never passes the file's
    /// `SetSlowDown` (the flight's reset has zeroed the cursor's field by then).
    fn path_from(text: &str) -> SplinePath {
        let spline = sf_script::motion_spline::parse(text).expect("the spline file parses");
        let mut builder = SplineBuilder::new();
        for point in spline.points() {
            let position = point.position().expect("the point has a position");
            let script = point
                .established_calls()
                .expect("the point's script is in the established grammar");
            builder
                .point(position, &script)
                .expect("the point is accepted");
        }
        builder.build().expect("the path is built")
    }

    /// CUTSCENE-01-27: `MotionSpline_SetSlowDown` writes the cursor's field, and the flight's reset
    /// zeroes it **after** the file has been read (`0x008BBA80` runs after `0x7E6DAB`'s load), so a
    /// file's slow-down never reaches a flight: every shipped flight flies with the ease off.
    #[test]
    fn a_files_set_slow_down_is_zeroed_by_the_flights_reset() {
        let verb = "   Camera:MotionSpline_SetSlowDown( 2.000000 )\n";
        let with = format!("{STRAIGHT}{verb}");
        // The parser keeps the file's statement as data - it is the file's own line.
        let parsed = sf_script::motion_spline::parse(&with).expect("the spline file parses");
        assert_eq!(parsed.slowdown(), Some(2.0));
        // The path a file reader builds carries no ease, and the clock stays continuous.
        let read = path_from(&with);
        assert_eq!(
            read.slowdown(),
            0.0,
            "the reset zeroed the cursor's slow-down"
        );
        assert!(!read.is_stateful(), "no ease, no frame-by-frame clock");
        // It flies exactly like the same file without the verb.
        let plain = path_from(STRAIGHT);
        for at in [0.0, 2.5, 5.0, 7.5, 9.0, 10.0] {
            let a = plain.position_at(at, 10.0).to_array();
            let b = read.position_at(at, 10.0).to_array();
            assert_eq!(a, b, "the file's ease changed the flight at {at} s");
        }
        // The control: an explicit value on the builder (the engine's field, set by a caller that
        // is not reading a file) does make the flight stateful, so the check above is not vacuous.
        let mut builder = SplineBuilder::new();
        builder.slowdown(2.0).expect("the slowdown is usable");
        for point in sf_script::motion_spline::parse(&with)
            .expect("the spline file parses")
            .points()
        {
            let position = point.position().expect("the point has a position");
            let script = point
                .established_calls()
                .expect("the point's script is in the established grammar");
            builder
                .point(position, &script)
                .expect("the point is accepted");
        }
        let eased = builder.build().expect("the path is built");
        assert_eq!(eased.slowdown(), 2.0);
        assert!(eased.is_stateful());
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The scripted cutscene camera (`CDrwCameraModeScripted`, CAM-01 mode 3), played from the
//! camera programs a cutscene sends (`docs/spec/CUTSCENE-01.md`).
//!
//! The sim publishes each program's text and the tick it reached the client
//! (`sf_scriptapi::cutscene::CameraCue`); this module runs it. It is presentation: it reads figure
//! positions and never writes the world. Its clock is the sim's (tick + interpolation), so a
//! flight lines up with the cutscene's lines and is the same on every run.
//!
//! What a program does (CUTSCENE-01-06):
//! * `ScriptReset()` drops the flights; `ScriptAddSpline(since, until, speed, file)` adds one
//!   flight over the motion-spline `file` from `since` to `until` seconds (the `speed` argument
//!   is not stored); `ScriptStart()` switches to the scripted mode and starts the clock
//!   (0x007E9190); `ScriptDeactivateControllers()` ends it, `SetViewAngles(fx, fy)` sets the
//!   field of view.
//! * A flight walks the Catmull-Rom curve through the file's points at constant arc-length
//!   speed: distance = (curve length + the file's `SetCorrection`) * elapsed / duration, held at
//!   the last point. [trace T-001] eye error <= 0.07 world units over the 8 flights of the
//!   Greyfell opening.
//! * A point's script runs when the walk passes the point; it sets what the camera looks at (a
//!   position, a figure plus an offset), the look's per-frame blend and the cursor speed.

use sf_script::camera_program::{self, CameraArg};
use sf_script::motion_spline;

use crate::math::Vec3;

/// Sub-samples per curve segment of the arc-length table (the engine integrates with 20,000,
/// 0x008BAF7A).
const CHORDS: usize = 20_000;

/// The camera's frame rate for the per-frame rules (the look blend, the speed ramp), in frames
/// per second. The engine runs them once per rendered frame; this player runs them on a fixed
/// sub-step of the sim clock so a replay is exact (fitted on T-001, CUTSCENE-01-07).
pub const CAMERA_STEPS_PER_SECOND: f64 = 60.0;

/// The look-ahead of a camera that looks along its own path (0xBBAB80 = 0.1 s).
const LOOK_AHEAD: f64 = 0.1;

/// The cursor speed ramp, in speed units per second (the cursor's default, 0x008B7EF4).
const SPEED_RAMP: f64 = 0.5;

/// What a camera looks at.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Look {
    Point([f64; 3]),
    /// A figure by script id (0 = the avatar), plus an offset.
    Figure(i32, [f64; 3]),
    /// Its own path, 0.1 s ahead.
    Path,
}

/// One point of a flight: where, and the calls its script makes.
#[derive(Clone, Debug)]
struct Point {
    calls: Vec<(String, Vec<f64>)>,
}

/// One flight: the curve, its window and its running state.
#[derive(Clone, Debug)]
struct Flight {
    since: f64,
    duration: f64,
    points: Vec<Point>,
    /// Per segment: the sampled positions and their cumulative arc length.
    samples: Vec<Vec<[f64; 3]>>,
    lengths: Vec<Vec<f64>>,
    walk: f64,
    // The running state.
    tau: f64,
    factor: f64,
    target_speed: f64,
    fired: Option<usize>,
    look: Option<Look>,
    blend: f64,
    dir: Option<[f64; 3]>,
    target: Option<[f64; 3]>,
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn mul(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn len(a: [f64; 3]) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn norm(a: [f64; 3]) -> Option<[f64; 3]> {
    let l = len(a);
    (l > 1e-9 && l.is_finite()).then(|| mul(a, 1.0 / l))
}

/// The uniform Catmull-Rom cubic (tension 1/2) through `p1..p2`.
fn catmull_rom(p0: [f64; 3], p1: [f64; 3], p2: [f64; 3], p3: [f64; 3], t: f64) -> [f64; 3] {
    let (t2, t3) = (t * t, t * t * t);
    let axis = |a: f64, b: f64, c: f64, d: f64| {
        0.5 * (2.0 * b
            + (c - a) * t
            + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2
            + (3.0 * b - 3.0 * c + d - a) * t3)
    };
    let ([ax, ay, az], [bx, by, bz], [cx, cy, cz], [dx, dy, dz]) = (p0, p1, p2, p3);
    [
        axis(ax, bx, cx, dx),
        axis(ay, by, cy, dy),
        axis(az, bz, cz, dz),
    ]
}

impl Flight {
    fn new(since: f64, until: f64, spline: &motion_spline::MotionSpline) -> Result<Flight, String> {
        let mut positions = Vec::new();
        let mut points = Vec::new();
        for p in spline.points() {
            let Some(pos) = p.position() else {
                return Err("a spline point has no position".into());
            };
            positions.push(pos);
            let calls = p
                .runnable_calls()
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|(v, a)| (v.to_string(), a.to_vec()))
                .collect();
            points.push(Point { calls });
        }
        if positions.len() < 2 {
            return Err(format!("a spline needs points, it has {}", positions.len()));
        }
        let n = positions.len();
        let at = |i: usize| positions.get(i.min(n - 1)).copied().unwrap_or([0.0; 3]);
        let mut samples = Vec::new();
        let mut lengths = Vec::new();
        let mut total = 0.0;
        for s in 0..n - 1 {
            let (p0, p1, p2, p3) = (at(s.saturating_sub(1)), at(s), at(s + 1), at(s + 2));
            let mut seg = Vec::with_capacity(CHORDS + 1);
            let mut cum = Vec::with_capacity(CHORDS + 1);
            let mut walked = 0.0;
            let mut prev = p1;
            for c in 0..=CHORDS {
                let p = catmull_rom(p0, p1, p2, p3, c as f64 / CHORDS as f64);
                walked += len(sub(p, prev));
                prev = p;
                seg.push(p);
                cum.push(walked);
            }
            total += walked;
            samples.push(seg);
            lengths.push(cum);
        }
        // The engine adds the file's correction to the length it walks (0x008B8185).
        let walk = total + spline.correction().unwrap_or(0.0).max(0.0);
        Ok(Flight {
            since,
            duration: (until - since).max(1e-3),
            points,
            samples,
            lengths,
            walk,
            tau: 0.0,
            factor: 1.0,
            target_speed: 1.0,
            fired: None,
            look: None,
            blend: 1.0,
            dir: None,
            target: None,
        })
    }

    /// The position `distance` along the curve and the segment it is in.
    fn at_distance(&self, distance: f64) -> ([f64; 3], usize) {
        let mut d = distance.max(0.0);
        let last = self.samples.len().saturating_sub(1);
        for (i, (seg, cum)) in self.samples.iter().zip(&self.lengths).enumerate() {
            let seg_len = cum.last().copied().unwrap_or(0.0);
            if d <= seg_len || i == last {
                let j = cum
                    .partition_point(|&c| c < d)
                    .min(seg.len().saturating_sub(1));
                return (seg.get(j).copied().unwrap_or([0.0; 3]), i);
            }
            d -= seg_len;
        }
        ([0.0; 3], 0)
    }

    fn distance_at(&self, tau: f64) -> f64 {
        self.walk * (tau / self.duration).clamp(0.0, 1.0)
    }

    /// Run the script of point `i` (once; only the last point passed in a step runs).
    fn fire(&mut self, i: usize) {
        if self.fired.is_some_and(|f| i <= f) {
            return;
        }
        self.fired = Some(i);
        let Some(point) = self.points.get(i) else {
            return;
        };
        for (verb, a) in point.calls.clone() {
            let arg = |k: usize| a.get(k).copied().unwrap_or(0.0);
            match verb.as_str() {
                "ScriptSplineLookAtPosition" => {
                    self.look = Some(Look::Point([arg(0), arg(1), arg(2)]))
                }
                "ScriptSplineLookAtNpc" => self.look = Some(Look::Figure(arg(0) as i32, [0.0; 3])),
                "ScriptSplineAddTargetLookAtOffset" => {
                    self.look = match self.look {
                        Some(Look::Figure(id, _)) => {
                            Some(Look::Figure(id, [arg(0), arg(1), arg(2)]))
                        }
                        Some(Look::Point(p)) => Some(Look::Point(add(p, [arg(0), arg(1), arg(2)]))),
                        other => other,
                    }
                }
                "ScriptSplineLookAtSpline" => self.look = Some(Look::Path),
                "ScriptSplineLookAtApproachingModifier" => self.blend = arg(0).clamp(0.0, 1.0),
                "ScriptSplineModifyCursorSpeed" => self.target_speed = arg(0).max(0.0),
                _ => {}
            }
        }
    }

    /// One camera step of `dt` seconds of flight time.
    fn step(&mut self, dt: f64, anchors: &dyn Fn(i32) -> Option<[f64; 3]>) {
        self.tau += self.factor * dt;
        if self.target_speed > self.factor {
            self.factor = (self.factor + SPEED_RAMP * dt).min(self.target_speed);
        } else if self.target_speed < self.factor {
            self.factor = (self.factor - SPEED_RAMP * dt).max(self.target_speed);
        }
        let (eye, seg) = self.at_distance(self.distance_at(self.tau));
        self.fire(seg);
        let target = match self.look {
            None => return,
            Some(Look::Point(p)) => p,
            Some(Look::Figure(id, offset)) => match anchors(id) {
                Some(p) => add(p, offset),
                None => return,
            },
            Some(Look::Path) => self.at_distance(self.distance_at(self.tau + LOOK_AHEAD)).0,
        };
        let Some(d) = norm(sub(target, eye)) else {
            return;
        };
        match (self.dir, self.target) {
            (Some(old), Some(old_t)) => {
                let b = self.blend;
                self.dir = norm(add(old, mul(sub(d, old), b))).or(Some(old));
                self.target = Some(add(old_t, mul(sub(target, old_t), b)));
            }
            // The first look after a reset does not blend.
            _ => {
                self.dir = Some(d);
                self.target = Some(target);
            }
        }
    }

    fn view(&self) -> Option<(Vec3, Vec3)> {
        let (eye, _) = self.at_distance(self.distance_at(self.tau));
        let forward = match self.look {
            Some(Look::Path) => self.dir?,
            _ => norm(sub(self.target?, eye))?,
        };
        let v = |a: [f64; 3]| Vec3::new(a[0] as f32, a[1] as f32, a[2] as f32);
        Some((v(eye), v(forward)))
    }
}

/// The scripted camera: the flights of the latest program and the clock they run on.
#[derive(Clone, Debug, Default)]
pub struct CutsceneCamera {
    flights: Vec<Flight>,
    /// Scripted mode on (`ScriptStart` .. `ScriptDeactivateControllers`).
    active: bool,
    /// Seconds since `ScriptStart`, in camera steps.
    clock: f64,
    /// `SetViewAngles(fx, fy)`, radians, when a program set them.
    view_angles: Option<(f32, f32)>,
    /// Problems with programs or files, for the log.
    pub notes: Vec<String>,
}

/// Turn a path as a program spells it (`script\\p63\\x.lua`) into a VFS path.
pub fn program_path(spelled: &str) -> String {
    let mut p = spelled.replace("\\\\", "/").replace('\\', "/");
    while p.contains("//") {
        p = p.replace("//", "/");
    }
    p
}

impl CutsceneCamera {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the scripted camera owns the view.
    pub fn active(&self) -> bool {
        self.active
    }

    pub fn view_angles(&self) -> Option<(f32, f32)> {
        self.view_angles
    }

    /// Seconds since `ScriptStart`, in the fixed camera steps (CUTSCENE-01-07).
    pub fn clock(&self) -> f64 {
        self.clock
    }

    /// Run one camera program; `read` returns a script file's text by VFS path.
    pub fn run_program(&mut self, program: &str, read: &dyn Fn(&str) -> Option<String>) {
        let script = match camera_program::parse(program) {
            Ok(s) => s,
            Err(e) => {
                self.notes.push(format!("camera program refused: {e}"));
                return;
            }
        };
        for call in script.calls() {
            let numbers: Vec<f64> = call
                .args
                .iter()
                .filter_map(|a| match a {
                    CameraArg::Number(n) => Some(*n),
                    _ => None,
                })
                .collect();
            let num = |k: usize| numbers.get(k).copied().unwrap_or(0.0);
            match call.verb.as_str() {
                "ScriptReset" => self.flights.clear(),
                "ScriptAddSpline" => {
                    let Some(path) = call.text_arg().map(program_path) else {
                        self.notes.push("ScriptAddSpline without a file".into());
                        continue;
                    };
                    let Some(text) = read(&path) else {
                        self.notes.push(format!("camera spline {path} not found"));
                        continue;
                    };
                    let spline = match motion_spline::parse(&text) {
                        Ok(s) => s,
                        Err(e) => {
                            self.notes.push(format!("camera spline {path}: {e}"));
                            continue;
                        }
                    };
                    // (since, until, speed, file), or (since, file) with the file's own length
                    // (0x007E8D00).
                    let (since, until) = if numbers.len() >= 2 {
                        (num(0), num(1))
                    } else {
                        let length = spline.movement_length().unwrap_or(0.0);
                        (num(0), num(0) + length)
                    };
                    match Flight::new(since, until, &spline) {
                        Ok(f) => self.flights.push(f),
                        Err(e) => self.notes.push(format!("camera spline {path}: {e}")),
                    }
                }
                "ScriptStart" => {
                    self.active = true;
                    self.clock = 0.0;
                }
                "ScriptDeactivateControllers" => {
                    self.active = false;
                    self.flights.clear();
                }
                "SetViewAngles" => self.view_angles = Some((num(0) as f32, num(1) as f32)),
                // `Restore` is an empty function in the engine (0x007E8600, SCRIPT-02-32).
                crate::camera_path::VERB_RESTORE => {}
                other => self.notes.push(format!("camera verb {other} not played")),
            }
        }
    }

    /// End the scripted mode (the cutscene ended).
    pub fn stop(&mut self) {
        self.active = false;
        self.flights.clear();
    }

    /// Advance the camera clock to `seconds` after the program started, in fixed steps.
    /// `anchors` gives a figure's world position by script id (0 = the avatar).
    pub fn advance_to(&mut self, seconds: f64, anchors: &dyn Fn(i32) -> Option<[f64; 3]>) {
        if !self.active {
            return;
        }
        // The program's first shot applies **before the first frame**: at clock 0 a flight that
        // starts at 0 fires its first point and takes its look, so `view` is the shot the
        // cutscene opens on, not the game camera. Without this the first frame (and any frame
        // until the first step) shows the standard view, far from the scene.
        if self.clock == 0.0 {
            for f in &mut self.flights {
                if f.since <= 0.0 && f.fired.is_none() {
                    f.step(0.0, anchors);
                }
            }
        }
        let dt = 1.0 / CAMERA_STEPS_PER_SECOND;
        // A bound on the work one call may do (a long stall resumes at the right place anyway).
        let mut budget = 100_000u32;
        while self.clock + dt <= seconds + 1e-9 && budget > 0 {
            self.clock += dt;
            budget -= 1;
            let clock = self.clock;
            for f in &mut self.flights {
                if clock >= f.since {
                    if f.fired.is_none() {
                        f.fire(0);
                    }
                    f.step(dt, anchors);
                }
            }
        }
    }

    /// The camera's eye and forward direction, when a flight is flying and has a look.
    pub fn view(&self) -> Option<(Vec3, Vec3)> {
        if !self.active {
            return None;
        }
        self.flights
            .iter()
            .rev()
            .filter(|f| self.clock >= f.since)
            .find_map(Flight::view)
    }
}

/// The dialog camera's shot (`CDrwCameraModeDialog`, CAM-01 mode 5; DIALOG-01-09): over the
/// listener's shoulder at the talker. [trace T-001] One dialog (ticks 3572..3844, the hero at
/// (66,154), the Captain at (68,151)) holds one still shot; these numbers reproduce it.
pub mod dialog_shot {
    /// How far behind the listener the eye sits, along listener -> talker.
    pub const BACK: f64 = 1.917;
    /// How far to the side (to the right of listener -> talker, seen from above).
    pub const SIDE: f64 = 0.864;
    /// The eye's height above the listener's ground for the reference figure of the trace.
    pub const EYE_HEIGHT: f64 = 2.096;
    /// The aim's height above the talker's ground for the reference figure of the trace.
    pub const AIM_HEIGHT: f64 = 1.726;
    /// The reference figures' **head-bone heights**. The shot builder (0x007E9BA0) lifts the eye
    /// to the listener's Head bone (node 3, 0x0086E120) and aims at the talker's ground lifted to
    /// its own Head (the mode's vtable getter 0x007E6630: ground + head), so each end of the shot
    /// follows its figure's head. `HERO_HEAD` is the hero male's `Head` bone (measured with
    /// `FigureModel::bone_points`), the body the trace's listener wears; `NPC_HEAD` is the traced
    /// aim height itself, the talker's head. [decomp; trace T-001]
    pub const HERO_HEAD: f64 = 1.685;
    pub const NPC_HEAD: f64 = 1.726;
}

/// The dialog camera's eye and forward direction for a listener and a talker (their ground
/// positions in world units), at the traced shot's reference figures. `None` when they stand on
/// the same spot.
pub fn dialog_view(listener: [f64; 3], talker: [f64; 3]) -> Option<(Vec3, Vec3)> {
    dialog_view_sized(
        listener,
        talker,
        dialog_shot::HERO_HEAD,
        dialog_shot::NPC_HEAD,
    )
}

/// [`dialog_view`] with each figure's own head-bone height above its ground (round 25, UIG-19;
/// `FigureModel::bone_points` of the `Head` bone). The builder reads the figures' heads
/// (0x007E9BA0 -> 0x0086E120 node 3 for the listener, the mode getter 0x007E6630 = ground + head
/// for the talker), so a taller or smaller speaker moves its end of the shot by the difference to
/// the reference head: the eye sits `EYE_HEIGHT - HERO_HEAD` above the listener's head and the aim
/// `AIM_HEIGHT - NPC_HEAD` above the talker's. [decomp; trace T-001]
pub fn dialog_view_sized(
    listener: [f64; 3],
    talker: [f64; 3],
    listener_head: f64,
    talker_head: f64,
) -> Option<(Vec3, Vec3)> {
    let flat = norm([talker[0] - listener[0], talker[1] - listener[1], 0.0])?;
    // The right-hand side of the line of sight, seen from above (+z up).
    let right = [flat[1], -flat[0], 0.0];
    let eye_height = dialog_shot::EYE_HEIGHT + (listener_head - dialog_shot::HERO_HEAD);
    let aim_height = dialog_shot::AIM_HEIGHT + (talker_head - dialog_shot::NPC_HEAD);
    let eye = add(
        add(listener, mul(flat, -dialog_shot::BACK)),
        add(mul(right, dialog_shot::SIDE), [0.0, 0.0, eye_height]),
    );
    let aim = add(talker, [0.0, 0.0, aim_height]);
    let forward = norm(sub(aim, eye))?;
    let v = |a: [f64; 3]| Vec3::new(a[0] as f32, a[1] as f32, a[2] as f32);
    Some((v(eye), v(forward)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const SPLINE: &str = "Camera:MotionSpline_Reset()\n\
        Camera:MotionSpline_AddSplinePoint( 0 , 0 , 10 , 1 , [[Camera:ScriptSplineLookAtPosition(0,100,0);]] )\n\
        Camera:MotionSpline_AddSplinePoint( 10 , 0 , 10 , 1 , [[]] )\n\
        Camera:MotionSpline_AddSplinePoint( 20 , 0 , 10 , 1 , [[]] )\n\
        Camera:MotionSpline_AddSplinePoint( 30 , 0 , 10 , 0 , [[]] )\n\
        Camera:MotionSpline_SetMovementLength( 10.000000 )\n\
        Camera:MotionSpline_SetCorrection( 0.000000 )\n";

    fn camera() -> CutsceneCamera {
        let mut c = CutsceneCamera::new();
        let program = "Camera:ScriptReset()\nCamera:ScriptAddSpline(0,10,1,\"script\\\\x.lua\")\nCamera:ScriptStart()";
        c.run_program(program, &|p| {
            (p == "script/x.lua").then(|| SPLINE.to_string())
        });
        c
    }

    /// Round 25 (UIG-19): the shot builder lifts the eye to the listener's Head bone and aims at
    /// the talker's ground + its Head (0x007E9BA0 -> 0x0086E120 node 3; the mode getter
    /// 0x007E6630). A figure whose head stands at another height moves its own end of the shot;
    /// at the reference heights the traced shot is reproduced exactly.
    #[test]
    fn the_dialog_shot_puts_each_end_at_its_figures_head_height() {
        let listener = [0.0, 0.0, 10.0];
        let talker = [6.0, 0.0, 10.0];
        let (eye, forward) = dialog_view(listener, talker).unwrap();
        let (sized, sized_forward) = dialog_view_sized(
            listener,
            talker,
            dialog_shot::HERO_HEAD,
            dialog_shot::NPC_HEAD,
        )
        .unwrap();
        assert_eq!(eye, sized, "the reference heights are the traced shot");
        assert_eq!(forward, sized_forward);
        assert!((f64::from(eye.z) - 10.0 - dialog_shot::EYE_HEIGHT).abs() < 1e-4);

        // A troll's head (4.5) as the talker and a dwarf's (1.18) as the listener: the eye sits
        // at the listener's head (plus the trace's own lift over it) and the aim at the talker's.
        let troll = 4.5;
        let dwarf = 1.18;
        let (eye2, fwd2) = dialog_view_sized(listener, talker, dwarf, troll).unwrap();
        let want_eye = dialog_shot::EYE_HEIGHT + (dwarf - dialog_shot::HERO_HEAD);
        assert!(
            (f64::from(eye2.z) - 10.0 - want_eye).abs() < 1e-4,
            "the eye follows the listener's head: {eye2:?}"
        );
        // Reading the aim off the drawn shot: forward to the talker's column lands at its head.
        let reach = (talker[0] - f64::from(eye2.x)) / f64::from(fwd2.x);
        let aim_z = f64::from(eye2.z) + f64::from(fwd2.z) * reach;
        assert!(
            (aim_z - (10.0 + troll)).abs() < 1e-3,
            "the aim stands at the talker's head {troll}: {aim_z}"
        );
        // The reference heights reproduce the traced shot exactly and aim at the traced talker.
        assert!(
            (aim_z_of(eye, forward, talker) - (10.0 + dialog_shot::NPC_HEAD)).abs() < 1e-3,
            "the traced shot aims at the reference head"
        );
        // A taller talker makes the look rise over the reference's downward angle.
        let (_, up) = dialog_view_sized(listener, talker, dialog_shot::HERO_HEAD, troll).unwrap();
        assert!(
            up.z > forward.z,
            "the aim at a troll's head looks up: {} vs {}",
            up.z,
            forward.z
        );
    }

    /// The z where a shot's forward crosses the talker's column (`x`), for a check that reads the
    /// aim off an eye and direction like a player's picture does.
    fn aim_z_of(eye: Vec3, forward: Vec3, talker: [f64; 3]) -> f64 {
        let reach = (talker[0] - f64::from(eye.x)) / f64::from(forward.x);
        f64::from(eye.z) + f64::from(forward.z) * reach
    }

    #[test]
    fn a_straight_flight_walks_at_constant_speed() {
        let mut c = camera();
        assert!(c.notes.is_empty(), "{:?}", c.notes);
        c.advance_to(5.0, &|_| None);
        let (eye, fwd) = c.view().unwrap();
        assert!((eye.x - 15.0).abs() < 0.05, "{eye:?}");
        assert!(fwd.y > 0.9);
        c.advance_to(20.0, &|_| None);
        assert!((c.view().unwrap().0.x - 30.0).abs() < 1e-3);
    }

    #[test]
    fn deactivating_hands_the_view_back() {
        let mut c = camera();
        c.advance_to(1.0, &|_| None);
        c.run_program(
            "Camera:ScriptDeactivateControllers(); Camera:SetViewAngles(0.8, 0.8)",
            &|_| None,
        );
        assert!(!c.active() && c.view().is_none());
        assert_eq!(c.view_angles(), Some((0.8, 0.8)));
    }

    #[test]
    fn the_first_shot_is_the_flight_start_before_the_first_frame() {
        let mut c = camera();
        c.advance_to(0.0, &|_| None);
        let (eye, fwd) = c.view().unwrap();
        assert!((eye.x).abs() < 1e-3 && (eye.y).abs() < 1e-3 && (eye.z - 10.0).abs() < 1e-3);
        assert!(fwd.y > 0.9, "{fwd:?}");
    }

    #[test]
    fn program_paths_lose_their_escapes() {
        assert_eq!(program_path(r"script\\p63\\n0.lua"), "script/p63/n0.lua");
    }

    /// CUTSCENE-01-27: the spline's reset zeroes the cursor's slow-down **after** the flight's
    /// file has been read (`0x008BBA80` runs after `0x7E6DAB` loads), so a file's
    /// `SetSlowDown` never reaches a flight and every retail flight flies with the end-of-flight
    /// ease off. The same file with and without the verb must fly the same clock.
    #[test]
    fn a_files_set_slow_down_never_reaches_a_flight() {
        let with = format!("{SPLINE}Camera:MotionSpline_SetSlowDown( 3.000000 )\n");
        let run = |text: String| {
            let mut c = CutsceneCamera::new();
            let program = "Camera:ScriptReset()\nCamera:ScriptAddSpline(0,10,1,\"script\\\\x.lua\")\nCamera:ScriptStart()";
            c.run_program(program, &|p| (p == "script/x.lua").then(|| text.clone()));
            c
        };
        // The parser does keep the file's value as data (it is the file's own statement) ...
        let parsed = motion_spline::parse(&with).unwrap();
        assert_eq!(parsed.slowdown(), Some(3.0));
        // ... and the flight is identical to one built from the same file without the verb.
        let mut eased = run(with);
        let mut plain = run(SPLINE.to_string());
        for t in [0.0, 1.0, 2.5, 5.0, 7.5, 9.0, 10.0, 12.0] {
            eased.advance_to(t, &|_| None);
            plain.advance_to(t, &|_| None);
            let (a, b) = (eased.view().unwrap(), plain.view().unwrap());
            assert!(
                (a.0.x - b.0.x).abs() < 1e-6 && (a.0.y - b.0.y).abs() < 1e-6,
                "the ease moved the eye at {t}: {a:?} vs {b:?}"
            );
        }
        // A third of a second before the end (inside the file's 3 s slow-down window) the clock is
        // still linear: a third of 30 units left, not the cubed envelope's crawl.
        let mut late = run(format!(
            "{SPLINE}Camera:MotionSpline_SetSlowDown( 3.000000 )\n"
        ));
        late.advance_to(9.7, &|_| None);
        let eye = late.view().unwrap().0;
        assert!((eye.x - 29.1).abs() < 0.1, "{eye:?}");
    }
}

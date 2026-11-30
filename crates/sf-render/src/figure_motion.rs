// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a figure is drawn and which way it faces (FIG-JOB-T7, the drawing side).
//!
//! The sim moves a figure from cell to cell in one of eight directions and keeps no position finer
//! than the cell (the record holds `u16` cells and a direction 0..7; FIG-JOB-07/-12). The engine's
//! drawing object (`CDrwGdFigure`, `DrwGdFigure.cpp`) is what makes walking look free:
//!
//! - **The path is a curve.** At each new step (`0x007DD1A0`) the object keeps four points: the
//!   cell before last `P0`, the last cell `P1`, the cell the figure now steps into `C`, and the
//!   cell after it `N`, guessed from the sim (`0x006FE262`: the stored plan's next step, else the
//!   greedy probe; the guessed direction's unit offset is added to `C`). The drawn point
//!   (`0x007DD770`) is the blend `P0 (1 - s) + P1 (1 + c) + C (1 + s) + N (1 - c)` over 4, with
//!   `a = (sin(2 pi t) * 0.02 + t) * pi / 2`, `c = cos a`, `s = sin a` (0.02 is the Lua variable
//!   `g_fWalkTweak`; `bWalkLinear`, 0 by default, would draw a straight line instead). It starts
//!   at `(P0 + 2 P1 + C) / 4` and ends at `(P1 + 2 C + N) / 4`, where the next step starts, so a
//!   zig-zag of straight and diagonal steps is drawn as a smooth line at any angle.
//! - **The progress** `t` is `((length - countdown) + (time - tick)) / length` of the step the sim
//!   armed (`0x007DD2E0`), `time` being the clock in ticks.
//! - **A wrong guess** is bent out: when the step taken is not the guessed one, `C` is drawn from
//!   the guessed point toward the real cell over the step (`C t + N_old (1 - t)`).
//! - **A walk that starts** (`0x007DBD20`) begins at the drawn point: `P1` is where the figure is
//!   drawn, `P0 = 2 P1 - C`.
//! - **Two figures swapping** cells (sim flag `IS_SWAPPING`) step past each other: each is pushed
//!   sideways, to the left of its step, by `sin(pi t) / 3` of a cell.
//! - **Facing** follows the drawn motion: the heading of this frame's movement (`0x007DD2E0`);
//!   standing, the sim's direction. It turns at most `2 pi` per second toward that heading, faster
//!   by `|turn| * 4 / pi` when the turn is more than 45 degrees (`0x007DA8A0`).
//! - **Standing** (`0x007D8B00`): an idle figure, a walker that waits and a caster keep the point
//!   they are drawn at when it is within a cell of their cell; a fighter drifts to its cell at 0.2
//!   cells per second, a dying or working figure at 1.5; anything else stands on its cell.
//! - **The walk cycle** (`0x007D9BD0`): the drawn distance is added up frame by frame and is the
//!   clip's clock (FIG-JOB-T8), so the clip's rate is the cadence the figure walks at and a
//!   waiting walker holds its pose instead of stepping in place.
//!
//! Positions here are in cells (the world position is `cell * CELL_SIZE`).

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

use crate::figure_model::RestPose;
use crate::std_camera::CELL_SIZE;
use sf_game::corpse::{CorpsePose, CELL_UNITS, TURN_UNITS};
use sf_game::figure::{figure_flags, Figure};
use sf_game::{Direction, JobId};

/// `g_fWalkTweak` (data at 0x00CFC188): the easing of the curve's parameter.
pub const WALK_TWEAK: f32 = 0.02;

/// The sideways push of two swapping figures at mid-step, in cells (`0x007DD2E0`: `/ 3.0`).
pub const SWAP_SWAY: f32 = 1.0 / 3.0;

/// A figure that jumps farther than this (cells) in one step was moved, not walked: the curve
/// starts over at the new cell (draft: the engine starts over when the object was not drawn in
/// the previous frame).
pub const TELEPORT: f32 = 2.5;

/// The pace (cells per second) at which a standing figure whose cell ran ahead of its drawn point
/// by a cell or more catches up (ours: the engine's standing rule would place it on its cell).
const CATCH_UP: f32 = 4.0;

/// The walk-step jobs the drawing object walks (0x006E3DE0; 143..=146 are animation ids).
const WALK_JOBS: [u16; 50] = [
    2, 6, 8, 9, 13, 15, 16, 17, 22, 24, 27, 29, 33, 36, 38, 39, 45, 49, 53, 55, 58, 61, 66, 72, 73,
    77, 79, 80, 84, 86, 88, 89, 91, 93, 96, 99, 100, 102, 107, 110, 125, 127, 129, 132, 133, 139,
    141, 144, 145, 146,
];

/// The idle and searching jobs drawn with the "nothing" animation (0x006E3940).
const IDLE_JOBS: [u16; 20] = [
    1, 19, 23, 28, 32, 42, 44, 47, 51, 52, 76, 82, 95, 104, 106, 112, 119, 126, 134, 140,
];

/// How a standing figure is placed relative to its cell (the switch in 0x007D8B00).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stance {
    /// On the curve (a walk job that steps).
    Walk,
    /// A walk job that halts (a wait, frozen or rooted): drawn where it stands, and its walk
    /// cycle pauses instead of ending (0x007D9BD0 zeroes the cycle's distance only while the
    /// figure is not drawn walking; FIG-JOB-T8).
    Wait,
    /// Where it is drawn, if within a cell of its cell.
    Keep,
    /// Toward its cell at this many cells per second.
    Drift(f32),
    /// On its cell.
    Snap,
}

impl Stance {
    /// The stance of a figure in `job` with figure flags `flags` (0x007DAB80: a walker that
    /// waits, is frozen or is rooted is drawn as idle; the death jobs as dying).
    pub fn of(job: u16, flags: u32, rooted: bool) -> Stance {
        let halted = flags & (figure_flags::WALK_JOB_WAIT | figure_flags::FREEZED) != 0;
        if WALK_JOBS.contains(&job) || matches!(job, 68 | 69) {
            return if halted || rooted {
                Stance::Wait
            } else {
                Stance::Walk
            };
        }
        match job {
            // The death family (41, and 115, 124, 137 drawn as 41).
            41 | 115 | 124 | 137 => Stance::Drift(1.5),
            // Work at an object: 0x007D9930 offsets toward it (not modelled), then 1.5.
            26 | 54 | 60 | 78 | 87 | 122 => Stance::Drift(1.5),
            // Fighting: 0x007D9930 keeps the fighters apart (not modelled), then 0.2.
            40 | 111 => Stance::Drift(0.2),
            // Casting and shooting (7 is drawn as 138).
            7 | 43 | 71 | 74 | 138 => Stance::Keep,
            j if IDLE_JOBS.contains(&j) => Stance::Keep,
            _ => Stance::Snap,
        }
    }
}

/// What the drawing side reads from the sim for one figure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionInput {
    pub cell: (u16, u16),
    pub direction: Direction,
    pub countdown: u16,
    pub anim_length: u16,
    pub stance: Stance,
    pub swapping: bool,
    /// The sim's guess of the step after this one ([`sf_game::World::peek_next_direction`]).
    pub next: Direction,
    /// The walk-group cycle of the clip the figure draws now, in cells (`walk_cycle` of the
    /// library's variant, [`crate::figure_anim::ClipKind`]): 0 when the caller does not know it
    /// (tests, sim-only readers), which leaves the walk accumulator in cells. The cycle is the
    /// *period* the clip's phase is measured in; when it changes mid-walk (Run/War -> Retreat)
    /// the accumulator is rescaled so the phase (the stride) continues — the engine's
    /// animation-time base (0x007DC050 `+0x1C`, FIG-JOB-T8).
    pub walk_cycle: f32,
}

impl MotionInput {
    pub fn of(figure: &Figure, next: Direction, rooted: bool) -> MotionInput {
        MotionInput {
            cell: (figure.cell.x, figure.cell.y),
            direction: figure.direction,
            countdown: figure.countdown,
            anim_length: figure.anim_length,
            stance: Stance::of(figure.job.id.0, figure.flags, rooted),
            swapping: figure.has_flag(figure_flags::IS_SWAPPING),
            next,
            walk_cycle: 0.0,
        }
    }
}

/// The game heading (radians, `atan2(dy, dx)`) of a sim direction.
pub fn heading_of(direction: Direction) -> f32 {
    let (dx, dy) = direction.delta();
    (dy as f32).atan2(dx as f32)
}

/// How a corpse is drawn (FIG-JOB-14, ours): the drawn yaw turns from `heading` to the seeded
/// fall bearing, and the roll and slide ease in over the settle. The engine holds the die clip's
/// last frame (0x007DAB80); these values are laid on top of it and then kept.
pub fn corpse_rest(corpse: &CorpsePose, heading: f32, tick: u64) -> (f32, RestPose) {
    let progress = f32::from(corpse.settle(tick)) / TURN_UNITS as f32;
    let rest_yaw =
        heading_of(corpse.fall_direction()) + f32::from(corpse.yaw) * TAU / TURN_UNITS as f32;
    let yaw = heading + wrap(rest_yaw - heading) * progress;
    let roll = f32::from(corpse.roll) * TAU / TURN_UNITS as f32 * progress;
    let slide = [
        f32::from(corpse.slide.0) / CELL_UNITS as f32 * CELL_SIZE * progress,
        f32::from(corpse.slide.1) / CELL_UNITS as f32 * CELL_SIZE * progress,
    ];
    (
        wrap(yaw),
        RestPose {
            roll,
            slide,
            ground: true,
            lift: 0.0,
        },
    )
}

/// Seconds a tick lasts (the 10 Hz sim).
pub const TICK_SECONDS: f32 = 0.1;
/// The joint limits of a thrown body (H9, ours): the roll never goes past this, overshoot
/// included (about 52 degrees onto the side), and the turn toward the fall bearing is at most
/// 0.5 rad, so a body is never wrung into a shape it cannot take.
pub const RAGDOLL_ROLL_LIMIT: f32 = 0.9;
const RAGDOLL_TURN_LIMIT: f32 = 0.5;
/// The throw slides like a body on rough ground: speed decays as `exp(-t * SLIDE_DECAY)`.
const SLIDE_DECAY: f32 = 9.0;
/// The roll is a spring, a little under critical damping: one soft rebound, no jitter.
const ROLL_OMEGA: f32 = 11.0;
const ROLL_ZETA: f32 = 0.65;
/// After this long the motion is exactly at rest (the remaining difference is below 0.1 %).
pub const RAGDOLL_REST_SECONDS: f32 = 1.5;
/// The hop the blow gives the body, in seconds, and its height for a full-length throw (metres).
const HOP_SECONDS: f32 = 0.35;
const HOP_HEIGHT: f32 = 0.16;
/// A figure walking over a corpse moves it away by at most this much (metres), and no more.
pub const NUDGE_LIMIT: f32 = 0.18;

/// How a thrown corpse is drawn when ragdolls are on (H9, ours; the sim's [`CorpsePose`] is the
/// only input, so it reads and never writes the game). `seconds` is the time since the death
/// tick (sim ticks plus the frame's fraction), `nudge` the offset (metres, renderer x and z)
/// figures walking over the body have given it.
///
/// The killing blow's throw (`push`, already cut short by the terrain in the sim) is a
/// friction slide with a small hop; the roll is a damped spring clamped to
/// [`RAGDOLL_ROLL_LIMIT`]; after [`RAGDOLL_REST_SECONDS`] the pose is exactly the rest pose, so
/// nothing keeps moving and nothing jitters.
pub fn ragdoll_rest(
    corpse: &CorpsePose,
    heading: f32,
    seconds: f32,
    nudge: [f32; 2],
) -> (f32, RestPose) {
    let t = seconds.max(0.0);
    let done = t >= RAGDOLL_REST_SECONDS;
    let slide_p = if done {
        1.0
    } else {
        (1.0 - (-t * SLIDE_DECAY).exp()).clamp(0.0, 1.0)
    };
    // The under-damped spring step response: 1 - e^(-zeta w t) (cos wd t + zeta/sqrt(1-z^2) sin wd t).
    let roll_p = if done {
        1.0
    } else {
        let wd = ROLL_OMEGA * (1.0 - ROLL_ZETA * ROLL_ZETA).sqrt();
        let decay = (-ROLL_ZETA * ROLL_OMEGA * t).exp();
        1.0 - decay
            * ((wd * t).cos() + ROLL_ZETA / (1.0 - ROLL_ZETA * ROLL_ZETA).sqrt() * (wd * t).sin())
    };
    let rest_yaw =
        heading_of(corpse.fall_direction()) + f32::from(corpse.yaw) * TAU / TURN_UNITS as f32;
    let turn = wrap(rest_yaw - heading).clamp(-RAGDOLL_TURN_LIMIT, RAGDOLL_TURN_LIMIT);
    let yaw = heading + turn * slide_p;
    let roll = (f32::from(corpse.roll) * TAU / TURN_UNITS as f32 * roll_p)
        .clamp(-RAGDOLL_ROLL_LIMIT, RAGDOLL_ROLL_LIMIT);
    let to_metres = CELL_SIZE / CELL_UNITS as f32;
    let push = [
        f32::from(corpse.push.0) * to_metres,
        f32::from(corpse.push.1) * to_metres,
    ];
    let length = push[0].hypot(push[1]);
    let u = (t / HOP_SECONDS).clamp(0.0, 1.0);
    let lift = if done || u >= 1.0 {
        0.0
    } else {
        HOP_HEIGHT * (length / CELL_SIZE).min(1.0) * 4.0 * u * (1.0 - u)
    };
    (
        wrap(yaw),
        RestPose {
            roll,
            slide: [push[0] * slide_p + nudge[0], push[1] * slide_p + nudge[1]],
            ground: true,
            lift,
        },
    )
}

/// The seconds since a corpse's death tick at `tick` plus the frame's `alpha`.
pub fn seconds_since_death(corpse: &CorpsePose, tick: u64, alpha: f32) -> f32 {
    (tick.saturating_sub(corpse.settle_from) as f32 + alpha.clamp(0.0, 1.0)) * TICK_SECONDS
}

/// Where a figure at `walker` (renderer x, z, metres) moves a corpse lying at `body`: away from
/// the walker, only within a body's reach, scaled by how close; `current` is what the corpse has
/// been given so far, and the result never exceeds [`NUDGE_LIMIT`] from the rest position.
pub fn nudge_from(current: [f32; 2], body: [f32; 2], walker: [f32; 2]) -> [f32; 2] {
    let (dx, dz) = (body[0] - walker[0], body[1] - walker[1]);
    let d = dx.hypot(dz);
    let reach = CELL_SIZE * 0.6;
    if d >= reach {
        return current;
    }
    let (ux, uz) = if d < 1e-4 {
        (1.0, 0.0)
    } else {
        (dx / d, dz / d)
    };
    // Each pass gives a small shove, stronger the closer the foot, until the limit.
    let shove = 0.008 * (1.0 - d / reach);
    let next = [current[0] + ux * shove, current[1] + uz * shove];
    let len = next[0].hypot(next[1]);
    if len > NUDGE_LIMIT {
        [next[0] * NUDGE_LIMIT / len, next[1] * NUDGE_LIMIT / len]
    } else {
        next
    }
}

type P = [f32; 2];

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1]]
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn scale(a: P, k: f32) -> P {
    [a[0] * k, a[1] * k]
}

fn offset(d: Direction) -> P {
    let (dx, dy) = d.delta();
    [dx as f32, dy as f32]
}

/// The drawing object's four-point curve (0x007DD770) at `t`.
pub fn curve(p0: P, p1: P, c: P, n: P, t: f32) -> P {
    let a = ((TAU * t).sin() * WALK_TWEAK + t) * FRAC_PI_2;
    let (s, co) = a.sin_cos();
    let mut out = scale(p0, (1.0 - s) * 0.25);
    out = add(out, scale(p1, (1.0 + co) * 0.25));
    out = add(out, scale(c, (1.0 + s) * 0.25));
    add(out, scale(n, (1.0 - co) * 0.25))
}

/// The heading of a frame's movement as the engine takes it (0x007DD2E0): with no movement along
/// x, `+y` (or `-y` when moving that way); so a figure that does not move at all reads `+y`.
fn heading_of_motion(d: P) -> f32 {
    if d[0] == 0.0 {
        if d[1] < 0.0 {
            -FRAC_PI_2
        } else {
            FRAC_PI_2
        }
    } else {
        d[1].atan2(d[0])
    }
}

/// Turn `from` toward `to` by at most `2 pi * dt` (faster by `|turn| * 4 / pi` beyond 45 degrees),
/// the shorter way round (0x007DA8A0). Angles in `(-pi, pi]`.
pub fn turn_toward(from: f32, to: f32, dt: f32) -> f32 {
    let mut diff = to - from;
    while diff > PI {
        diff -= TAU;
    }
    while diff < -PI {
        diff += TAU;
    }
    let mut step = TAU * dt.max(1e-5);
    if diff.abs() <= step {
        return wrap(to);
    }
    if diff.abs() > FRAC_PI_4 {
        step *= diff.abs() * 4.0 / PI;
    }
    wrap(from + step.min(diff.abs()) * diff.signum())
}

fn wrap(a: f32) -> f32 {
    let mut a = a;
    while a > PI {
        a -= TAU;
    }
    while a <= -PI {
        a += TAU;
    }
    a
}

/// One figure's drawing state.
#[derive(Clone, Debug, PartialEq)]
pub struct FigureMotion {
    p0: P,
    p1: P,
    cur: P,
    next: P,
    guessed: P,
    /// The step taken was not the guessed one: `cur` is bent in from `guessed`.
    bend: bool,
    next_dir: Direction,
    /// The tick the step in progress started on (`tick + countdown - length`).
    step_start: Option<i64>,
    walking: bool,
    pos: P,
    heading: f32,
    travelled: f32,
    /// Cells the drawn path has covered since the walk job began: the engine's walk-cycle
    /// accumulator (0x007D9BD0). The walk clip's phase is this over the walk cycle's length, so
    /// the clip's rate is the cadence the figure is actually walking at and a halt freezes it.
    /// The accumulator is kept in the *current* clip's cells: when the walk clip changes its
    /// cycle ([`MotionInput::walk_cycle`]) it is rescaled so the phase continues (see
    /// [`FigureMotion::rebase_walk_cycle`]).
    walked_cells: f32,
    /// The walk-group cycle the accumulator is expressed in, in cells; 0 until a caller supplies
    /// one (`MotionInput::walk_cycle`).
    walk_cycle: f32,
    /// Where the figure works now, when its job places it off its cell (RTS-01-97,
    /// [`crate::work_pose`]): set by the caller before [`FigureMotion::update`].
    work: Option<crate::work_pose::WorkPlace>,
    /// The drawn height a building's work bone asks for (metres), for the caller's transform.
    work_height: Option<f32>,
}

impl FigureMotion {
    /// A figure standing on `cell` facing `direction`.
    pub fn at(cell: (u16, u16), direction: Direction) -> FigureMotion {
        let p = [f32::from(cell.0), f32::from(cell.1)];
        FigureMotion {
            p0: p,
            p1: p,
            cur: p,
            next: p,
            guessed: p,
            bend: false,
            next_dir: direction,
            step_start: None,
            walking: false,
            pos: p,
            heading: heading_of(direction),
            travelled: 0.0,
            walked_cells: 0.0,
            walk_cycle: 0.0,
            work: None,
            work_height: None,
        }
    }

    /// Where the figure works (RTS-01-97): a place off its cell while its job is one the
    /// drawing offsets ([`crate::work_pose::OBJECT_WORK_JOBS`],
    /// [`crate::work_pose::BUILDING_WORK_JOBS`], the door dwell), `None` otherwise. Read by the
    /// next [`FigureMotion::update`] only while the figure stands.
    pub fn set_work_place(&mut self, place: Option<crate::work_pose::WorkPlace>) {
        self.work = place;
    }

    /// The height (metres) a building's work bone draws the figure at this frame, when the
    /// ground's is not it (0x007DCC30 keeps the bone's own height).
    pub fn work_height(&self) -> Option<f32> {
        self.work_height
    }

    /// Where the figure is drawn, in cells.
    pub fn position(&self) -> [f32; 2] {
        self.pos
    }

    /// Which way it faces (game heading, radians).
    pub fn heading(&self) -> f32 {
        self.heading
    }

    /// Cells walked along the drawn path since it appeared (the drawing's own measure).
    pub fn travelled(&self) -> f32 {
        self.travelled
    }

    /// Cells the drawn path has covered since the walk job began: the walk cycle's phase origin
    /// (`FigureMotion`, 0x007D9BD0). It grows with the ground the drawing covers, so the clip's
    /// rate is the step cadence and a halt holds the pose.
    pub fn walked_cells(&self) -> f32 {
        self.walked_cells
    }

    /// Whether the next [`FigureMotion::update`] starts a new step (and so reads `next`, the sim's
    /// guess of the step after it; callers may skip asking the sim otherwise).
    pub fn wants_next(&self, tick: u64, countdown: u16, anim_length: u16) -> bool {
        let start =
            i64::try_from(tick).unwrap_or(i64::MAX) + i64::from(countdown) - i64::from(anim_length);
        self.step_start != Some(start)
    }

    /// The position this frame would give, without moving (for readers between frames).
    pub fn peek(&self, input: &MotionInput, tick: u64, alpha: f32) -> [f32; 2] {
        let mut copy = self.clone();
        copy.update(input, tick, alpha, 0.0);
        copy.pos
    }

    /// A new step began (0x007DD1A0): `cur` is the sim cell, the guess of the step after it
    /// gives `next`; whether the step taken is the one guessed last time.
    fn begin_step(&mut self, input: &MotionInput) -> bool {
        let guessed_right = self.next_dir == input.direction;
        self.bend = false;
        self.cur = [f32::from(input.cell.0), f32::from(input.cell.1)];
        self.guessed = self.next;
        self.next_dir = input.next;
        self.next = add(self.cur, offset(input.next));
        guessed_right
    }

    /// Keep the walk clip's phase across a change of the clip's cycle (the engine's
    /// animation-time base, 0x007DC050 `+0x1C`, FIG-JOB-T8): the accumulator names ground in the
    /// old clip's cells, so it is rescaled by `new / old` when the cycle changes; the clip time
    /// (the phase the stride is at) is thereby kept instead of restarting or jumping when a Run
    /// or War walk turns into the low-life Retreat. A cycle of 0 (a caller that does not know the
    /// clip) leaves the accumulator untouched.
    fn rebase_walk_cycle(&mut self, cycle: f32) {
        if !(cycle.is_finite() && cycle > 1e-6) {
            return;
        }
        if self.walk_cycle > 1e-6 && (cycle / self.walk_cycle - 1.0).abs() > 1e-6 {
            self.walked_cells *= cycle / self.walk_cycle;
        }
        self.walk_cycle = cycle;
    }

    /// Advance to the frame at `tick + alpha` (alpha in `[0, 1)`), `dt` seconds after the last.
    pub fn update(&mut self, input: &MotionInput, tick: u64, alpha: f32, dt: f32) {
        let before = self.pos;
        let cell = [f32::from(input.cell.0), f32::from(input.cell.1)];
        // A new walk clip may have a different cycle: keep the phase (the base rule) before any
        // ground of this frame is counted.
        if input.stance == Stance::Walk {
            self.rebase_walk_cycle(input.walk_cycle);
        }
        let length = f32::from(input.anim_length.max(1));
        let start = i64::try_from(tick).unwrap_or(i64::MAX) + i64::from(input.countdown)
            - i64::from(input.anim_length);
        self.work_height = None;
        // The door dwell's own place (0x007DC850: the building's work bones walked over the job's
        // time). Its points are copied out, so the frame can write the motion below.
        let door = match &self.work {
            Some(crate::work_pose::WorkPlace::Path { points }) => {
                // The door dwell (0x007DC850): the bones walked over the job's time.
                let done = f32::from(input.anim_length.saturating_sub(input.countdown));
                let t = ((done + alpha.clamp(0.0, 1.0)) / length).clamp(0.0, 1.0);
                crate::work_pose::along(points, t)
            }
            _ => None,
        };
        let target_heading = if let Some((p, heading)) = door {
            // The door is a **walk** (0x007DAB80 draws jobs 0x44 / 0x45 with draw job 2): the body
            // walks the whole path with the walk clip, its cycle advancing by the ground it covers
            // (0x007D9BD0), and reaches the path's end with the job's end (0x0089C930 is walked by
            // `elapsed / length` of the job, 0x007D9100). There is no push: the owner's 2026-11-25
            // "only push when they are < 1 walk step away" is met with a push of nothing, where
            // econ12's snap onto the end for the last cell jumped the body and froze its stride
            // (artisan21).
            let goal = [p[0], p[1]];
            self.walked_cells += (goal[0] - before[0]).hypot(goal[1] - before[1]);
            self.walking = true;
            self.step_start = Some(start);
            self.pos = goal;
            self.work_height = Some(p[2]);
            self.cur = cell;
            self.next = cell;
            self.next_dir = input.direction;
            heading
        } else if input.stance == Stance::Walk {
            let jumped = {
                let d = sub(cell, self.pos);
                d[0].hypot(d[1]) > TELEPORT
            };
            if self.step_start != Some(start) || jumped {
                if self.walking && !jumped {
                    // The walk goes on (0x007D9190): the points move up by one. The ground the
                    // step covered was already counted frame by frame in `walked_cells`.
                    self.p0 = self.p1;
                    self.p1 = self.cur;
                    if !self.begin_step(input) {
                        self.bend = true;
                    }
                } else {
                    // A walk starts (0x007DBD20) where the figure is drawn, its cycle at 0.
                    self.walked_cells = 0.0;
                    self.begin_step(input);
                    self.p1 = if jumped {
                        sub(cell, offset(input.direction))
                    } else {
                        self.pos
                    };
                    self.p0 = sub(scale(self.p1, 2.0), self.cur);
                }
                self.step_start = Some(start);
            }
            self.walking = true;
            let done = f32::from(input.anim_length.saturating_sub(input.countdown));
            let t = ((done + alpha.clamp(0.0, 1.0)) / length).clamp(0.0, 1.0);
            let c = if self.bend {
                add(scale(self.cur, t), scale(self.guessed, 1.0 - t))
            } else {
                self.cur
            };
            let mut pos = curve(self.p0, self.p1, c, self.next, t);
            if input.swapping {
                let d = sub(c, self.p1);
                let len = d[0].hypot(d[1]);
                if len > 0.0 {
                    let k = (PI * t).sin() * SWAP_SWAY / len;
                    pos = add(pos, [-d[1] * k, d[0] * k]);
                }
            }
            self.pos = pos;
            let moved = sub(self.pos, before);
            // The walk cycle counts the ground the drawing covered (0x007D9BD0), so whatever
            // makes the step time longer or shorter sets the clip's rate that same way.
            self.walked_cells += moved[0].hypot(moved[1]);
            heading_of_motion(moved)
        } else {
            // Standing. A halted walk job (a wait, frozen, rooted) pauses the walk: the cycle
            // keeps the ground it has covered and goes on from there, instead of restarting at
            // the beginning of the clip. Any other job is not a walk any more.
            if input.stance != Stance::Wait {
                self.walking = false;
            }
            self.step_start = Some(start);
            // A working figure's place off its cell (RTS-01-97): an object's worker slides to
            // it (0x007D9930 then 1.5 cells/s), a building's worker stands on its bone
            // (0x007DCFB0). Only a standing job that would drift or snap takes it.
            let placed = match (&self.work, input.stance) {
                (
                    Some(crate::work_pose::WorkPlace::Slide {
                        point,
                        heading,
                        speed,
                    }),
                    Stance::Drift(_) | Stance::Snap,
                ) => Some((*point, *heading, Some(*speed), None)),
                (
                    Some(crate::work_pose::WorkPlace::Stand {
                        point,
                        heading,
                        height,
                    }),
                    Stance::Drift(_) | Stance::Snap | Stance::Keep,
                ) => Some((*point, *heading, None, *height)),
                _ => None,
            };
            if let Some((goal, heading, slide, height)) = placed {
                let d = sub(goal, self.pos);
                let len = d[0].hypot(d[1]);
                self.pos = match slide {
                    // Within reach of the place it slides; farther (a cell or more off, a
                    // teleport) it catches up as any standing figure does.
                    Some(speed) => {
                        let pace = if len < 1.0 + 1e-3 { speed } else { CATCH_UP };
                        let reach = pace * dt.max(0.0);
                        if len <= reach || len == 0.0 || len > TELEPORT {
                            goal
                        } else {
                            add(self.pos, scale(d, reach / len))
                        }
                    }
                    None => goal,
                };
                self.work_height = height;
                self.cur = cell;
                self.next = cell;
                self.next_dir = input.direction;
                let moved = sub(self.pos, before);
                self.travelled += moved[0].hypot(moved[1]);
                self.heading = if dt > 0.0 {
                    turn_toward(self.heading, heading, dt)
                } else {
                    self.heading
                };
                return;
            }
            let d = sub(cell, self.pos);
            let near = d[0] * d[0] + d[1] * d[1] < 1.0;
            self.pos = match input.stance {
                Stance::Keep | Stance::Wait if near => self.pos,
                Stance::Drift(speed) if near => {
                    let len = d[0].hypot(d[1]);
                    let reach = speed * dt.max(0.0);
                    if len <= reach || len == 0.0 {
                        cell
                    } else {
                        add(self.pos, scale(d, reach / len))
                    }
                }
                // A guard, not a rule of the engine (FIG-JOB-T11): a standing figure whose cell
                // ran ahead of the drawn point by a cell or more catches up at a walking pace
                // instead of snapping; a displacement beyond [TELEPORT] was a move, not a walk, and
                // snaps. The sim no longer produces such a lag on its own walks (FIG-JOB-T12: the
                // retreat's deciding pass took a second step); the all-unit app test passes with
                // this arm off.
                Stance::Keep | Stance::Wait | Stance::Drift(_) if d[0].hypot(d[1]) <= TELEPORT => {
                    let len = d[0].hypot(d[1]);
                    let reach = CATCH_UP * dt.max(0.0);
                    if len <= reach || len == 0.0 {
                        cell
                    } else {
                        add(self.pos, scale(d, reach / len))
                    }
                }
                _ => cell,
            };
            // The curve starts over from here when walking resumes.
            self.cur = cell;
            self.next = cell;
            self.next_dir = input.direction;
            heading_of(input.direction)
        };
        let moved = sub(self.pos, before);
        self.travelled += moved[0].hypot(moved[1]);
        self.heading = if dt > 0.0 {
            turn_toward(self.heading, target_heading, dt)
        } else {
            self.heading
        };
    }
}

/// Whether a figure in job `job` walks with the walk-step handler (for callers that ask the sim
/// for its next step only while it walks).
pub fn is_walk_job(job: JobId) -> bool {
    WALK_JOBS.contains(&job.0)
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

    fn walker(cell: (u16, u16), dir: u8, countdown: u16, length: u16, next: u8) -> MotionInput {
        MotionInput {
            cell,
            direction: Direction::new(dir),
            countdown,
            anim_length: length,
            stance: Stance::Walk,
            swapping: false,
            next: Direction::new(next),
            walk_cycle: 0.0,
        }
    }

    /// O2-1 round 3: a standing figure (job 42, Keep) whose sim cell moves two cells at once - a swap
    /// with a walker, a placement - is not snapped onto the new cell: it catches up at the catch-up
    /// pace, every frame within that pace.
    #[test]
    fn a_standing_figure_catches_up_with_its_cell_instead_of_snapping() {
        let mut m = FigureMotion::at((10, 10), Direction::new(0));
        let stand = |cell: (u16, u16)| MotionInput {
            cell,
            direction: Direction::new(0),
            countdown: 3,
            anim_length: 5,
            stance: Stance::Keep,
            swapping: false,
            next: Direction::new(0),
            walk_cycle: 0.0,
        };
        // Standing at (10,10); the sim moves it to (12,10) in one tick.
        let dt = 0.02;
        let mut worst: f32 = 0.0;
        let mut last = m.position();
        for frame in 0..60u32 {
            m.update(
                &stand((12, 10)),
                1 + u64::from(frame / 5),
                (frame % 5) as f32 / 5.0,
                dt,
            );
            let p = m.position();
            worst = worst.max((p[0] - last[0]).hypot(p[1] - last[1]));
            last = p;
        }
        assert!(worst <= CATCH_UP * dt + 1e-4, "a frame moved {worst} cells");
        // It stops once within a cell of its cell (the standing rule keeps a point that near).
        assert!(12.0 - last[0] < 1.0 + 1e-3 && last[0] > 10.0, "{last:?}");
        // A displacement beyond the teleport bound is a move: it snaps.
        let mut far = FigureMotion::at((10, 10), Direction::new(0));
        far.update(&stand((20, 10)), 1, 0.0, dt);
        assert!(close(far.position(), [20.0, 10.0]));
    }

    fn close(a: P, b: P) -> bool {
        (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4
    }

    #[test]
    fn the_curve_starts_and_ends_at_the_corner_averages() {
        let (p0, p1, c, n) = ([0.0, 0.0], [1.0, 0.0], [2.0, 1.0], [3.0, 1.0]);
        let start = curve(p0, p1, c, n, 0.0);
        let end = curve(p0, p1, c, n, 1.0);
        assert!(close(
            start,
            [(0.0 + 2.0 + 2.0) / 4.0, (0.0 + 0.0 + 1.0) / 4.0]
        ));
        assert!(close(
            end,
            [(1.0 + 4.0 + 3.0) / 4.0, (0.0 + 2.0 + 1.0) / 4.0]
        ));
        // A straight line is drawn straight.
        let mid = curve([0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [3.0, 0.0], 0.5);
        assert!(close(mid, [1.5, 0.0]), "{mid:?}");
    }

    /// A walk of alternating straight and diagonal steps (east, north-east, ...) is drawn as a
    /// line at about 22.5 degrees: the drawn point never strays far from the straight line and
    /// the facing settles between the two directions, not on either.
    #[test]
    fn a_zig_zag_is_drawn_as_a_slanted_line() {
        let mut m = FigureMotion::at((10, 10), Direction::new(0));
        let mut cell = (10u16, 10u16);
        let mut tick = 0u64;
        let mut worst: f32 = 0.0;
        let mut headings = Vec::new();
        for step in 0..12u32 {
            let dir = if step % 2 == 0 { 0 } else { 1 };
            let next = if step % 2 == 0 { 1 } else { 0 };
            let (dx, dy) = Direction::new(dir).delta();
            cell = (
                (i32::from(cell.0) + dx) as u16,
                (i32::from(cell.1) + dy) as u16,
            );
            let length = 6u16;
            for k in 0..length {
                for f in 0..4 {
                    let input = walker(cell, dir, length - k, length, next);
                    m.update(&input, tick, f as f32 / 4.0, 0.025);
                    if step >= 2 {
                        // Distance to the line through the start with slope -1/2.
                        let p = m.position();
                        let (x, y) = (p[0] - 10.0, p[1] - 10.0);
                        let d = (x * 0.5 + y).abs() / (1.25f32).sqrt();
                        worst = worst.max(d);
                        headings.push(m.heading());
                    }
                }
                tick += 1;
            }
        }
        assert!(worst < 0.35, "the path strays {worst} cells from the line");
        let settled = headings[headings.len() - 1];
        let slant = (-0.5f32).atan2(1.0);
        assert!(
            (settled - slant).abs() < 0.2,
            "faces {settled}, the line is {slant}"
        );
    }

    /// The owner's round-47 finding: a unit "glitches/teleports" when it switches from an attack
    /// walk to the injured walk. The sim cell may move one cell per step (the step's destination)
    /// and the drawing must interpolate it: this drops the walker's life from full to 1 mid-walk
    /// (the clip switches Run -> Retreat) and checks that no drawn frame skips ahead more than a
    /// step's ground. The clip variant's own pose is the renderer's; the point must not jump.
    #[test]
    fn an_injured_attack_walk_does_not_jump() {
        use sf_game::job::JobTable;
        use sf_game::stats::AttributeId;
        use sf_game::{Cell, GridPlanner, MapGrid, World};
        let jobs = JobTable::from_millis(&[
            (JobId::WARRIOR_NOTHING, 500),
            (JobId::GOTO, 790),
            (JobId::MANUAL_WALK_TO_TARGET, 790),
            (JobId::HIT_TARGET, 1300),
            (JobId::HUNT_TARGET, 790),
        ]);
        let mut w = World::new(MapGrid::flat(64), jobs);
        let mut walker = Figure {
            owner: 1,
            cell: Cell::new(10, 20),
            ..Figure::default()
        };
        walker.stats.get_mut(AttributeId::WalkSpeed).base = 100;
        walker.stats.get_mut(AttributeId::Life).base = 15;
        walker.stats.get_mut(AttributeId::Stamina).base = 25;
        // The attack validator's weapon band (0x006B3050, SCRIPT-02-37): without it the order
        // below is refused and this fixture would draw a standing figure instead of a walk.
        walker.melee = sf_game::figure::Weapon {
            min_damage: 1,
            max_damage: 2,
            min_range: 1,
            max_range: 1,
            speed: 100,
            ..sf_game::figure::Weapon::default()
        };
        walker.job.id = JobId::WARRIOR_NOTHING;
        w.insert(1, walker);
        let mut prey = Figure {
            owner: 0,
            cell: Cell::new(10, 10),
            ..Figure::default()
        };
        prey.stats.get_mut(AttributeId::Life).base = 100;
        w.insert(2, prey);
        w.order_attack(1, 2);
        let mut m = FigureMotion::at((10, 20), Direction::new(0));
        let mut last = m.position();
        let mut worst: f32 = 0.0;
        for tick in 0..120u64 {
            if tick == 12 {
                // Injured mid-walk: 1 life of 15, below the 26 % retreat threshold.
                if let Some(f) = w.figure_mut(1) {
                    let max = f.stats.life.max();
                    f.stats.life.used = max.saturating_sub(1);
                }
            }
            w.step(&mut GridPlanner);
            let figure = w.figure(1).unwrap().clone();
            for frame in 0..6 {
                let alpha = frame as f32 / 6.0;
                let next = if m.wants_next(w.tick, figure.countdown, figure.anim_length) {
                    w.peek_next_direction(1)
                } else {
                    figure.direction
                };
                let input = MotionInput::of(&figure, next, false);
                m.update(&input, w.tick, alpha, 1.0 / 60.0);
                let p = m.position();
                worst = worst.max((p[0] - last[0]).hypot(p[1] - last[1]));
                last = p;
            }
        }
        assert!(
            worst < 0.6,
            "the drawn point jumped {worst} cells in one frame"
        );
        assert!(w.figure(1).unwrap().stats.life.percent_left() < 26);
    }

    /// The sim's own walk on open ground toward a target at about 30 degrees, drawn at 60 frames
    /// a second. The engine's search gives eight-direction runs (here 15 east, then 15 south-east,
    /// as its plans in T-001 do); the drawing follows them closely, rounds the corner instead of
    /// turning on the spot, and turns the facing through the angles in between.
    #[test]
    fn the_sims_walk_is_drawn_round_its_corners() {
        use sf_game::job::JobTable;
        use sf_game::stats::AttributeId;
        use sf_game::{Cell, GridPlanner, MapGrid, World};
        let jobs = JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::GOTO, 790)]);
        let mut w = World::new(MapGrid::flat(64), jobs);
        let mut hero = Figure {
            owner: 1,
            cell: Cell::new(10, 20),
            ..Figure::default()
        };
        hero.stats.get_mut(AttributeId::WalkSpeed).base = 100;
        hero.stats.get_mut(AttributeId::Life).base = 50;
        hero.stats.get_mut(AttributeId::Stamina).base = 50;
        hero.job.id = JobId::WARRIOR_NOTHING;
        w.insert(1, hero);
        let goal = Cell::new(40, 35);
        w.order_walk(1, goal, true);
        let mut m = FigureMotion::at((10, 20), Direction::new(0));
        let mut cells: Vec<P> = vec![[10.0, 20.0]];
        let mut drawn: Vec<(P, f32)> = Vec::new();
        for _ in 0..200 {
            w.step(&mut GridPlanner);
            let c = w.figure(1).unwrap().cell;
            let here = [f32::from(c.x), f32::from(c.y)];
            if cells.last() != Some(&here) {
                cells.push(here);
            }
            for f in 0..6 {
                let figure = w.figure(1).unwrap().clone();
                let next = if m.wants_next(w.tick, figure.countdown, figure.anim_length) {
                    w.peek_next_direction(1)
                } else {
                    figure.direction
                };
                let input = MotionInput::of(&figure, next, false);
                m.update(&input, w.tick, f as f32 / 6.0, 1.0 / 60.0);
                drawn.push((m.position(), m.heading()));
            }
        }
        assert_eq!(w.figure(1).unwrap().cell, goal, "arrived");
        // Distance from a point to the polyline through the cells walked.
        let to_path = |p: P| {
            cells
                .windows(2)
                .map(|s| {
                    let (a, b) = (s[0], s[1]);
                    let ab = sub(b, a);
                    let t = ((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1])
                        / (ab[0] * ab[0] + ab[1] * ab[1]).max(1e-6);
                    let q = add(a, scale(ab, t.clamp(0.0, 1.0)));
                    (p[0] - q[0]).hypot(p[1] - q[1])
                })
                .fold(f32::MAX, f32::min)
        };
        let worst = drawn.iter().map(|(p, _)| to_path(*p)).fold(0.0, f32::max);
        assert!(
            worst < 0.4,
            "the drawing strays {worst} cells from the walk"
        );
        // The corner at (25, 20) is cut: the drawing passes inside it.
        let corner = drawn
            .iter()
            .map(|(p, _)| (p[0] - 25.0).hypot(p[1] - 20.0))
            .fold(f32::MAX, f32::min);
        assert!(
            corner > 0.05,
            "the drawing turns on the corner cell ({corner})"
        );
        // The facing turns through the angles between east and south-east, frame by frame.
        let between = drawn
            .iter()
            .filter(|(_, h)| *h > 0.05 && *h < FRAC_PI_4 - 0.05)
            .count();
        assert!(between >= 3, "{between} frames between the two directions");
        let worst_turn = drawn
            .windows(2)
            .map(|w| wrap(w[1].1 - w[0].1).abs())
            .fold(0.0, f32::max);
        assert!(worst_turn < 0.2, "a frame turned {worst_turn} rad");
    }

    /// The engine's animation-time base (0x007DC050 `+0x1C`, FIG-JOB-T8): a walk whose clip
    /// changes its cycle mid-walk (the run's 3.0-cell loop -> the low-life Retreat's 1.0) keeps
    /// the clip's *phase*, so the stride (the pose the new clip starts at) does not jump. The
    /// accumulator is rescaled to the new clip's cells; the ground the figure then covers is
    /// counted in the new cycle.
    #[test]
    fn a_walk_clip_change_keeps_the_phase() {
        let mut m = FigureMotion::at((10, 20), Direction::new(0));
        let mut tick = 0u64;
        let mut cell = (10u16, 20u16);
        // One six-tick step north with the run's 3.0-cell cycle.
        for step in 0..1u16 {
            cell = (10, 20 - (step + 1));
            for k in 0..6u16 {
                let mut input = walker(cell, 4, 6 - k, 6, 4);
                input.walk_cycle = 3.0;
                m.update(&input, tick, 0.0, 0.1);
                tick += 1;
            }
        }
        let walked_before = m.walked_cells();
        let phase_before = walked_before / 3.0;
        // The clip changes to the limp's 1.0-cell cycle in the middle of the walk.
        let mut input = walker(cell, 4, 1, 6, 4);
        input.walk_cycle = 1.0;
        m.update(&input, tick, 0.0, 0.1);
        let phase_after = m.walked_cells(); // cells of the 1.0-cell cycle = cycles
                                            // The phase goes on with this frame's ground (at most ~0.45 of the short cycle); it is
                                            // not restarted at 0 nor rescaled to the new cycle.
        assert!(
            (phase_after - phase_before) > -0.01 && (phase_after - phase_before) < 0.45,
            "the phase jumped from {phase_before} to {phase_after}"
        );
        // The old rule (divide the same ground by the new cycle) would have jumped:
        let old_phase = (walked_before / 1.0).fract();
        assert!(
            (phase_before - old_phase).abs() > 0.3,
            "the fixture does not exercise the jump ({phase_before} vs {old_phase})"
        );
    }

    #[test]
    fn a_figure_turns_at_a_limited_rate() {
        let a = turn_toward(0.0, FRAC_PI_4 * 0.5, 0.01);
        assert!((a - TAU * 0.01).abs() < 1e-5);
        // A turn of more than 45 degrees goes faster.
        let b = turn_toward(0.0, PI * 0.9, 0.01);
        assert!((b - TAU * 0.01 * (PI * 0.9) * 4.0 / PI).abs() < 1e-4);
        assert_eq!(turn_toward(0.0, 0.01, 1.0), 0.01, "close enough: there");
        // The shorter way round.
        assert!(turn_toward(3.0, -3.0, 0.01) > 3.0);
    }

    #[test]
    fn an_idle_figure_keeps_its_drawn_point_and_a_far_one_snaps() {
        let mut m = FigureMotion::at((5, 5), Direction::new(2));
        m.pos = [5.3, 5.2];
        let idle = MotionInput {
            stance: Stance::Keep,
            ..walker((5, 5), 2, 3, 5, 2)
        };
        m.update(&idle, 1, 0.5, 0.02);
        assert_eq!(m.position(), [5.3, 5.2]);
        let moved = MotionInput {
            cell: (9, 5),
            ..idle
        };
        m.update(&moved, 2, 0.5, 0.02);
        assert_eq!(m.position(), [9.0, 5.0]);
    }

    /// A walker the step check holds up (WALK_JOB_WAIT) stands still: the walk cycle counts the
    /// ground the drawing covers (0x007D9BD0), so the clip holds its pose through the wait and
    /// goes on from there instead of stepping in place or restarting.
    #[test]
    fn a_waiting_walker_holds_its_walk_cycle() {
        use crate::figure_anim::{clip_time, ClipClock, ClipKind};
        let phase_time = |m: &FigureMotion| {
            let clock = ClipClock {
                countdown: 0,
                anim_length: 1,
                alpha: 0.0,
                travelled: m.travelled(),
                walked_cells: m.walked_cells(),
                walk_cycle: 0.0,
                walk_scale: 1.0,
                seconds: 0.0,
                offset: 0.0,
                resolve_seconds: None,
                work_looped: false,
            };
            clip_time(ClipKind::Walk, 1.0, &clock)
        };
        let mut m = FigureMotion::at((10, 20), Direction::new(0));
        let mut walked = Vec::new();
        for tick in 0..24u64 {
            let t = tick as u16;
            let input = if t < 10 {
                // The step into (11, 20): 10 ticks, drawn frame by frame.
                walker((11, 20), 0, 10 - t, 10, 0)
            } else if t < 14 {
                // Held for four ticks on the cell it reached (WAIT_TICKS).
                MotionInput {
                    stance: Stance::Wait,
                    ..walker((11, 20), 0, 4 - (t - 10), 4, 0)
                }
            } else {
                // The walk goes on into (12, 20).
                walker((12, 20), 0, 10 - (t - 14), 10, 0)
            };
            for frame in 0..4 {
                m.update(&input, tick, frame as f32 / 4.0, 0.025);
                walked.push((tick, m.walked_cells(), phase_time(&m)));
            }
        }
        // The clip's phase never goes back.
        let mut last = 0.0;
        for (tick, cells, _) in &walked {
            assert!(*cells >= last - 1e-6, "the walk cycle fell back at {tick}");
            last = *cells;
        }
        // The wait adds no ground: neither the cycle nor the clip's time moves through it.
        let held: Vec<(f32, f32)> = walked
            .iter()
            .filter(|(tick, _, _)| (10..14).contains(tick))
            .map(|(_, cells, phase)| (*cells, *phase))
            .collect();
        assert_eq!(held.len(), 16);
        let (cells0, phase0) = held[0];
        for (cells, phase) in &held {
            assert!(
                (*cells - cells0).abs() < 1e-6,
                "the clip's ground moved during the wait: {held:?}"
            );
            let turn = (phase - phase0).abs();
            assert!(
                turn.min(1.0 - turn) < 1e-4,
                "the clip's time moved during the wait: {held:?}"
            );
        }
        // The walk goes on from where it stopped: no restart at the beginning of the clip.
        let after = *walked.last().map(|(_, cells, _)| cells).unwrap_or(&0.0);
        assert!(after > cells0 + 0.5, "the walk resumed from 0 ({after})");
        // Two full cells were drawn over the two steps, whatever the wall time.
        assert!(
            (after - 2.0).abs() < 0.05,
            "the cycle covered {after} cells"
        );
    }

    #[test]
    fn swapping_figures_pass_each_other_side_by_side() {
        let mut a = FigureMotion::at((10, 10), Direction::new(0));
        let mut b = FigureMotion::at((11, 10), Direction::new(4));
        let mut gap: f32 = 10.0;
        for k in 0..8u16 {
            let ia = MotionInput {
                swapping: true,
                ..walker((11, 10), 0, 8 - k, 8, 0)
            };
            let ib = MotionInput {
                swapping: true,
                ..walker((10, 10), 4, 8 - k, 8, 4)
            };
            a.update(&ia, u64::from(k), 0.0, 0.1);
            b.update(&ib, u64::from(k), 0.0, 0.1);
            let d = sub(a.position(), b.position());
            gap = gap.min(d[0].hypot(d[1]));
        }
        assert!(gap > 0.5, "they come within {gap} cells of each other");
    }

    fn standing(cell: (u16, u16), job: u16) -> MotionInput {
        MotionInput {
            cell,
            direction: Direction::new(0),
            countdown: 5,
            anim_length: 10,
            stance: Stance::of(job, 0, false),
            swapping: false,
            next: Direction::new(0),
            walk_cycle: 0.0,
        }
    }

    /// RTS-01-97: a woodcutter (job 26) slides from its cell to its work place at the engine's
    /// 1.5 cells/s and turns to the place's heading; the sim's cell is not its drawn point.
    #[test]
    fn a_working_figure_slides_to_its_work_place_and_faces_it() {
        let mut m = FigureMotion::at((10, 10), Direction::new(0));
        m.set_work_place(Some(crate::work_pose::WorkPlace::Slide {
            point: [10.4, 10.0],
            heading: PI,
            speed: crate::work_pose::WORK_SLIDE,
        }));
        let dt = 0.02;
        let mut last = m.position();
        for frame in 0..100u32 {
            m.update(&standing((10, 10), 26), u64::from(frame / 5), 0.0, dt);
            let p = m.position();
            let step = (p[0] - last[0]).hypot(p[1] - last[1]);
            assert!(step <= 1.5 * dt + 1e-4, "frame {frame} moved {step}");
            last = p;
        }
        assert!(close(m.position(), [10.4, 10.0]), "{:?}", m.position());
        assert!((m.heading().abs() - PI).abs() < 1e-3, "{}", m.heading());
        // Off the job the place is gone: back to its cell.
        m.set_work_place(None);
        for frame in 0..100u32 {
            m.update(&standing((10, 10), 26), u64::from(frame / 5), 0.0, dt);
        }
        assert!(close(m.position(), [10.0, 10.0]));
    }

    /// RTS-01-97: a building's worker (job 57) stands on its bone at once (0x007DCFB0 places it
    /// every frame), at the bone's height; the door dwell (68) walks the bones over its time.
    #[test]
    fn a_building_worker_stands_on_its_bone_and_walks_in_along_them() {
        let mut m = FigureMotion::at((10, 10), Direction::new(0));
        m.set_work_place(Some(crate::work_pose::WorkPlace::Stand {
            point: [11.3, 9.2],
            heading: 1.0,
            height: Some(3.5),
        }));
        m.update(&standing((10, 10), 57), 1, 0.0, 0.02);
        assert!(close(m.position(), [11.3, 9.2]));
        assert_eq!(m.work_height(), Some(3.5));
        let mut d = FigureMotion::at((10, 10), Direction::new(0));
        d.set_work_place(Some(crate::work_pose::WorkPlace::Path {
            points: vec![[10.0, 10.0, 1.0], [12.0, 10.0, 2.0]],
        }));
        let half = MotionInput {
            stance: Stance::Walk,
            countdown: 15,
            anim_length: 30,
            ..standing((10, 10), 68)
        };
        d.update(&half, 1, 0.0, 0.02);
        assert!(close(d.position(), [11.0, 10.0]), "{:?}", d.position());
        assert_eq!(d.work_height(), Some(1.5));
    }

    /// The owner's 2026-11-25 row: the door is walked with the walk animation and the last step
    /// onto the working bone is a push. The drawn body covers the ground (its walk cycle's phase,
    /// 0x007D9BD0) while it is more than one walk step from the bone, and it sits on the bone once
    /// less than that is left.
    #[test]
    fn the_door_is_walked_and_the_last_step_is_pushed() {
        let mut m = FigureMotion::at((10, 10), Direction::new(0));
        let points = vec![[10.0, 10.0, 1.0], [13.0, 10.0, 1.0], [13.0, 13.0, 2.0]];
        m.set_work_place(Some(crate::work_pose::WorkPlace::Path {
            points: points.clone(),
        }));
        // Half way: on the corner of the bones' path, still three cells short of the bone.
        let input = |countdown: u16, anim_length: u16| MotionInput {
            stance: Stance::Walk,
            countdown,
            anim_length,
            ..standing((10, 10), 68)
        };
        m.update(&input(20, 40), 1, 0.0, 0.02);
        let walked = m.walked_cells();
        assert!(walked > 1.0, "the body covered the ground: {walked}");
        assert!(
            close(m.position(), [13.0, 10.0]),
            "on the bones' line: {:?}",
            m.position()
        );
        assert_eq!(m.work_height(), Some(1.0));
        // The job's end: the body has walked onto the bone.
        m.update(&input(0, 40), 2, 0.0, 0.02);
        assert!(close(m.position(), [13.0, 13.0]), "{:?}", m.position());
        assert_eq!(m.work_height(), Some(2.0), "the bone's own height");
    }

    /// artisan21: the door path is walked without a jump to its end - every tick moves the body by
    /// the same ground (the path's length over the job's time) and the walk cycle keeps turning
    /// to the last tick. econ12's snap for the last cell jumped 1.1 cells and froze the stride
    /// for seven ticks (the owner's "transitions are glitchy").
    #[test]
    fn the_door_path_is_walked_evenly_to_its_end() {
        let mut m = FigureMotion::at((10, 10), Direction::new(0));
        m.set_work_place(Some(crate::work_pose::WorkPlace::Path {
            points: vec![[10.0, 10.0, 0.0], [13.0, 10.0, 0.0], [13.0, 13.0, 0.0]],
        }));
        let mut last = m.position();
        let mut walked = m.walked_cells();
        for done in 1..=30u16 {
            let input = MotionInput {
                stance: Stance::Walk,
                countdown: 30 - done,
                anim_length: 30,
                ..standing((10, 10), 68)
            };
            m.update(&input, u64::from(done), 0.0, 0.1);
            let p = m.position();
            let step = (p[0] - last[0]).hypot(p[1] - last[1]);
            assert!((step - 0.2).abs() < 1e-3, "tick {done}: moved {step}");
            assert!(m.walked_cells() > walked, "tick {done}: the stride turns");
            walked = m.walked_cells();
            last = p;
        }
        assert!(close(last, [13.0, 13.0]), "{last:?}");
    }
}

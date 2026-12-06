// SPDX-License-Identifier: GPL-3.0-or-later
//! The SF2 scenario driver: wraps [`Sf2Game`] as a [`LiveApp`] and plays a [`Scenario`] into it.
//!
//! Input is **injected**: every step becomes the [`LiveEvent`] the window host would send, handed
//! straight to the game (`docs/TESTING.md`, "How input reaches the game"). The clock is fixed: each
//! presented frame runs the scenario's `speed` in ticks (`sf_render::set_frame_tick_budget`), and
//! every wait counts ticks, frames or seconds of sim time, never wall time.
//!
//! A failed `expect` ends the run with exit 1 and the line it was on; a timeout (the run's
//! `set timeout`, or a `wait_until`'s `within`) ends it with exit 2.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sf_render::std_camera::CELL_SIZE;
use sf_render::{LiveApp, LiveEvent, LiveFrame, Scene};

use crate::app::Sf2Game;
use crate::probe::Probe;

use super::probe as probe_paths;
use super::script::{Btn, Cond, Held, Op, Scenario, Step, Target, Value, Wait, TICKS_PER_SECOND};

/// How long a capture may wait for the window to read the frame back, wall clock.
const CAPTURE_PATIENCE: Duration = Duration::from_secs(120);

/// The moves a drag makes between its press and its release.
const DRAG_MOVES: u8 = 8;

/// What a run ended with.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Every step succeeded.
    Pass,
    /// A step failed (`expect`, a target not on screen): exit 1.
    Fail {
        /// The 1-based line of the step.
        line: usize,
        /// What happened.
        why: String,
    },
    /// The run's time ran out: exit 2.
    Timeout {
        /// The 1-based line of the step it waited on.
        line: usize,
        /// What happened.
        why: String,
    },
}

impl Outcome {
    /// The process exit code: 0 passed (or a known failure), 1 failed, 2 timed out.
    #[must_use]
    pub fn code(&self) -> u8 {
        match self {
            Self::Pass => 0,
            Self::Fail { .. } => 1,
            Self::Timeout { .. } => 2,
        }
    }

    /// The word the runner reads: `PASS`, `FAIL` or `TIMEOUT`.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail { .. } => "FAIL",
            Self::Timeout { .. } => "TIMEOUT",
        }
    }
}

/// One logged step.
#[derive(Clone, Debug)]
struct Entry {
    line: usize,
    text: String,
    tick: u64,
    frame: u64,
    result: String,
    probe: serde_json::Value,
}

/// What the driver is waiting for between steps.
#[derive(Clone, Debug)]
enum Pending {
    /// A tick budget (`wait 5s`, `wait 20t`).
    Ticks { until: u64, what: String },
    /// A count of presented frames (`wait 60f`).
    Frames { until: u64, what: String },
    /// A polled condition (`wait_until`), with the tick its `within` runs out at.
    Poll {
        cond: Cond,
        until: u64,
        line: usize,
        text: String,
    },
}

/// A held key or button, released at a tick.
#[derive(Clone, Copy, Debug)]
struct HoldState {
    held: Held,
    release_at: u64,
}

/// A camera turn in progress.
#[derive(Clone, Copy, Debug)]
struct OrbitState {
    total: f32,
    secs: f32,
    start_tick: u64,
    since: Instant,
    applied: f32,
}

/// A pointer drag in progress: one move per frame between the two pixels.
#[derive(Clone, Copy, Debug)]
struct DragState {
    button: Btn,
    from: (f32, f32),
    to: (f32, f32),
    moved: u8,
}

/// A capture the window has not read back yet.
#[derive(Clone, Debug)]
struct CaptureState {
    path: PathBuf,
    since: Instant,
    /// The path was handed to the window; it is not asked for again until the answer comes.
    requested: bool,
}

/// The scenario driver.
pub struct Driver<'a> {
    game: &'a mut Sf2Game,
    script: Scenario,
    run_dir: PathBuf,
    viewport: (u32, u32),
    frame: u64,
    next: usize,
    ticks_per_frame: u32,
    wait: Option<Pending>,
    hold: Option<HoldState>,
    drag: Option<DragState>,
    orbit: Option<OrbitState>,
    capture: Option<CaptureState>,
    capture_index: u32,
    captures: Vec<String>,
    vars: BTreeMap<String, Value>,
    log: Vec<Entry>,
    notes: Vec<String>,
    printed: Vec<(String, String)>,
    outcome: Option<Outcome>,
    handed_over: bool,
    started: Instant,
    deadline: Duration,
}

impl std::fmt::Debug for Driver<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Driver")
            .field("scenario", &self.script.name)
            .field("frame", &self.frame)
            .field("next", &self.next)
            .field("outcome", &self.outcome)
            .finish_non_exhaustive()
    }
}

impl<'a> Driver<'a> {
    /// Wrap `game` and start playing `script`; `run_dir` receives the captures.
    #[must_use]
    pub fn new(game: &'a mut Sf2Game, script: Scenario, run_dir: PathBuf) -> Self {
        let boot = game.probe();
        let mut notes = Vec::new();
        notes.push(format!(
            "boot: map {} ({}), {} figures, {} drawn, {} boxed, {} water bodies, {} script build \
             failures, {} unknown classes, {} unmodelled",
            boot.map,
            boot.phase,
            boot.world_figures,
            boot.render_figures_drawn,
            boot.render_figures_failed,
            boot.render_water_regions,
            boot.script_build_failures,
            boot.script_unknown_classes,
            boot.script_unmodelled
        ));
        let deadline = Duration::from_secs_f32(script.settings.timeout);
        let ticks_per_frame = script.settings.speed;
        Self {
            game,
            script,
            run_dir,
            viewport: (1280, 720),
            frame: 0,
            next: 0,
            ticks_per_frame,
            wait: None,
            hold: None,
            drag: None,
            orbit: None,
            capture: None,
            capture_index: 0,
            captures: Vec::new(),
            vars: BTreeMap::new(),
            log: Vec::new(),
            notes,
            printed: Vec::new(),
            outcome: None,
            handed_over: false,
            started: Instant::now(),
            deadline,
        }
    }

    /// What the run ended with, once it ended.
    #[must_use]
    pub fn outcome(&self) -> Option<&Outcome> {
        self.outcome.as_ref()
    }

    /// The process exit code: a run still going is a failure.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        let Some(outcome) = &self.outcome else {
            return 1;
        };
        if self.script.settings.known_failure.is_some() {
            // Marked: a failure does not fail the run; passing is `FIXED` and the mark must go.
            return 0;
        }
        outcome.code()
    }

    /// The captures written, in order.
    #[must_use]
    pub fn captures(&self) -> &[String] {
        &self.captures
    }

    /// The scenario's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.script.name
    }

    /// The line the run ended on (`0` when it did not end or ended after the last step).
    #[must_use]
    pub fn failed_line(&self) -> usize {
        match &self.outcome {
            Some(Outcome::Fail { line, .. } | Outcome::Timeout { line, .. }) => *line,
            _ => 0,
        }
    }

    /// The verdict line the runner reads (`docs/TESTING.md`, "The SF2 scenarios"): `PASS`, `FAIL`,
    /// `TIMEOUT`, `KNOWN FAILURE` or `FIXED`, worded as SF1's harness words them.
    #[must_use]
    pub fn verdict_line(&self) -> String {
        let name = &self.script.name;
        let marked = self.script.settings.known_failure.as_deref();
        let tally = format!(
            " ({} frames, {} ticks, {} capture(s))",
            self.frame,
            self.game.probe().tick,
            self.captures.len()
        );
        match (&self.outcome, marked) {
            (None, _) => format!("scenario {name}: RUNNING"),
            (Some(Outcome::Pass), Some(why)) => format!(
                "scenario {name}: FIXED: it passes but is marked known_failure: drop the mark \
                 ({why})"
            ),
            (Some(Outcome::Pass), None) => format!("scenario {name}: PASS{tally}"),
            (
                Some(Outcome::Fail { line, why } | Outcome::Timeout { line, why }),
                Some(why_mark),
            ) => format!("scenario {name}: KNOWN FAILURE ({why_mark}): line {line}: {why}"),
            (Some(Outcome::Fail { line, why }), None) => {
                format!("scenario {name}: FAIL at line {line}: {why}")
            }
            (Some(Outcome::Timeout { line, why }), None) => {
                format!("scenario {name}: TIMEOUT at line {line}: {why}")
            }
        }
    }

    /// The run's log (`log.json`): the settings, every step's tick and probe, the captures and the
    /// failure.
    #[must_use]
    pub fn log_json(&self) -> serde_json::Value {
        let steps: Vec<serde_json::Value> = self
            .log
            .iter()
            .map(|e| {
                serde_json::json!({
                    "line": e.line,
                    "step": e.text,
                    "tick": e.tick,
                    "frame": e.frame,
                    "result": e.result,
                    "probe": e.probe,
                })
            })
            .collect();
        let failure = match &self.outcome {
            Some(Outcome::Fail { line, why }) => serde_json::json!({"line": line, "why": why}),
            Some(Outcome::Timeout { line, why }) => {
                serde_json::json!({"line": line, "why": why, "timeout": true})
            }
            Some(Outcome::Pass) | None => serde_json::Value::Null,
        };
        let printed: serde_json::Map<String, serde_json::Value> = self
            .printed
            .iter()
            .map(|(path, value)| (path.clone(), serde_json::Value::String(value.clone())))
            .collect();
        serde_json::json!({
            "scenario": self.script.name,
            "result": match &self.outcome {
                Some(o) => o.word().to_ascii_lowercase(),
                None => "running".to_string(),
            },
            "exit": self.exit_code(),
            "clock": if self.script.settings.real_clock { "real" } else { "fixed" },
            "ticks_per_frame": self.script.settings.speed,
            "window": [self.script.settings.window.0, self.script.settings.window.1],
            "frames": self.frame,
            "ticks": self.game.probe().tick,
            "handed_over": self.handed_over,
            "known_failure": self.script.settings.known_failure,
            "captures": self.captures,
            "notes": self.notes,
            "printed": printed,
            "steps": steps,
            "failure": failure,
        })
    }

    /// The caption after the loop: the verdict and where the run's files are.
    #[must_use]
    pub fn closing_lines(&self) -> Vec<String> {
        let mut lines = vec![self.verdict_line()];
        if !self.captures.is_empty() {
            lines.push(format!("captures: {}", self.captures.join(", ")));
        }
        if let Some(Outcome::Fail { line, why } | Outcome::Timeout { line, why }) = &self.outcome {
            lines.push(format!("the step at line {line} failed: {why}"));
        }
        lines
    }

    // ---- the step machine ------------------------------------------------------------------

    /// Run the steps that need no waiting, as far as this frame can.
    fn advance(&mut self) {
        if self.outcome.is_some() || self.handed_over {
            return;
        }
        // A capture is in flight: the window answers it before the script moves on.
        if self.capture.is_some() {
            return;
        }
        if let Some(drag) = self.drag {
            self.drag_move(drag);
            return;
        }
        if self.wait.is_some() || self.hold.is_some() || self.orbit.is_some() {
            return;
        }
        while self.next < self.script.steps.len() {
            let Some(step) = self.script.steps.get(self.next).cloned() else {
                break;
            };
            self.next += 1;
            match self.run_step(&step) {
                Flow::Continue => {}
                Flow::Blocked => return,
            }
            if self.outcome.is_some() {
                return;
            }
        }
        if self.outcome.is_none() && !self.handed_over {
            self.log_note("the script ended");
            self.outcome = Some(Outcome::Pass);
        }
    }

    /// One step. `Blocked` means the frame is spent; the driver resumes next frame.
    fn run_step(&mut self, step: &Step) -> Flow {
        match &step.op {
            Op::Wait(wait) => {
                let tick = self.game.probe().tick;
                self.wait = Some(match wait {
                    Wait::Seconds(secs) => Pending::Ticks {
                        until: tick.saturating_add(secs_to_ticks(*secs)),
                        what: step.text.clone(),
                    },
                    Wait::Ticks(n) => Pending::Ticks {
                        until: tick.saturating_add(*n),
                        what: step.text.clone(),
                    },
                    Wait::Frames(n) => Pending::Frames {
                        until: self.frame.saturating_add(*n),
                        what: step.text.clone(),
                    },
                });
                self.log_step(step, "waiting");
                Flow::Blocked
            }
            Op::WaitUntil(cond, within) => {
                let probe = self.game.probe();
                match self.evaluate(&probe, cond) {
                    Ok((true, _)) => {
                        self.log_step(step, "already holds");
                        Flow::Continue
                    }
                    Ok((false, _)) => {
                        self.wait = Some(Pending::Poll {
                            cond: cond.clone(),
                            until: probe.tick.saturating_add(secs_to_ticks(*within)),
                            line: step.line,
                            text: step.text.clone(),
                        });
                        self.log_step(step, "waiting");
                        Flow::Blocked
                    }
                    Err(e) => {
                        self.fail(step.line, e);
                        Flow::Blocked
                    }
                }
            }
            Op::Expect(cond) => {
                let probe = self.game.probe();
                match self.evaluate(&probe, cond) {
                    Ok((true, _)) => {
                        self.log_step(step, "ok");
                        Flow::Continue
                    }
                    Ok((false, left)) => {
                        let right = self.resolve_value(&cond.value);
                        let right = match right {
                            Ok(v) => v.text(),
                            Err(e) => {
                                self.fail(step.line, e);
                                return Flow::Blocked;
                            }
                        };
                        self.fail(
                            step.line,
                            format!(
                                "{} is `{}`, expected {} {}",
                                cond.path,
                                left.text(),
                                cond.cmp.word(),
                                right
                            ),
                        );
                        Flow::Blocked
                    }
                    Err(e) => {
                        self.fail(step.line, e);
                        Flow::Blocked
                    }
                }
            }
            Op::Move(target) => match self.resolve(target) {
                Ok((x, y)) => {
                    self.pointer(x, y);
                    self.log_step(step, &format!("pointer at {x:.1},{y:.1}"));
                    Flow::Continue
                }
                Err(e) => {
                    self.fail(step.line, e);
                    Flow::Blocked
                }
            },
            Op::Click(button, target) => match self.resolve(target) {
                Ok((x, y)) => {
                    self.pointer(x, y);
                    self.button(*button, true);
                    self.button(*button, false);
                    self.log_step(step, &format!("clicked {x:.1},{y:.1}"));
                    Flow::Continue
                }
                Err(e) => {
                    self.fail(step.line, e);
                    Flow::Blocked
                }
            },
            Op::Drag(button, from, to) => {
                let (from, to) = match (self.resolve(from), self.resolve(to)) {
                    (Ok(a), Ok(b)) => (a, b),
                    (Err(e), _) | (_, Err(e)) => {
                        self.fail(step.line, e);
                        return Flow::Blocked;
                    }
                };
                self.pointer(from.0, from.1);
                self.button(*button, true);
                self.drag = Some(DragState {
                    button: *button,
                    from,
                    to,
                    moved: 0,
                });
                self.log_step(
                    step,
                    &format!(
                        "drag {:.1},{:.1} to {:.1},{:.1}",
                        from.0, from.1, to.0, to.1
                    ),
                );
                Flow::Blocked
            }
            Op::Wheel(notches) => {
                self.send(LiveEvent::Wheel(*notches));
                self.log_step(step, "ok");
                Flow::Continue
            }
            Op::Key(key) => {
                self.key(*key, true);
                self.key(*key, false);
                self.log_step(step, "ok");
                Flow::Continue
            }
            Op::Hold(held, secs) => {
                self.press(*held, true);
                let release_at = self.game.probe().tick.saturating_add(secs_to_ticks(*secs));
                self.hold = Some(HoldState {
                    held: *held,
                    release_at,
                });
                self.log_step(step, "holding");
                Flow::Blocked
            }
            Op::Capture(name) => {
                self.capture_index = self.capture_index.saturating_add(1);
                let file = format!("{:02}_{name}.png", self.capture_index);
                let path = self.run_dir.join(file);
                self.capture = Some(CaptureState {
                    path: path.clone(),
                    since: Instant::now(),
                    requested: false,
                });
                self.log_step(step, &format!("capturing {}", path.display()));
                Flow::Blocked
            }
            Op::Keep(name, path) => {
                let probe = self.game.probe();
                match probe_paths::read(&probe, path) {
                    Ok(value) => {
                        let shown = value.text();
                        self.vars.insert(name.clone(), value);
                        self.log_step(step, &format!("{path} = {shown}"));
                        Flow::Continue
                    }
                    Err(e) => {
                        self.fail(step.line, e);
                        Flow::Blocked
                    }
                }
            }
            Op::Print(path) => {
                let probe = self.game.probe();
                match probe_paths::read(&probe, path) {
                    Ok(value) => {
                        let shown = value.text();
                        println!("scenario: {path} = {shown}");
                        self.printed.push((path.clone(), shown.clone()));
                        self.log_step(step, &format!("{path} = {shown}"));
                        Flow::Continue
                    }
                    Err(e) => {
                        self.fail(step.line, e);
                        Flow::Blocked
                    }
                }
            }
            Op::Note(text) => {
                self.notes.push(text.clone());
                self.log_step(step, "note");
                Flow::Continue
            }
            Op::QuickSave => {
                self.game.quicksave();
                self.log_step(step, "saved");
                Flow::Continue
            }
            Op::LoadQuick => {
                self.game.quickload();
                self.log_step(step, "loaded");
                Flow::Continue
            }
            Op::Speed(speed) => {
                self.ticks_per_frame = *speed;
                self.script.settings.speed = *speed;
                self.log_step(step, &format!("{speed} tick(s) a frame"));
                Flow::Continue
            }
            Op::Look(x, z) => {
                self.game.look_at([*x, *z]);
                self.log_step(step, "ok");
                Flow::Continue
            }
            Op::Orbit(degrees, secs) => {
                self.orbit = Some(OrbitState {
                    total: degrees.to_radians(),
                    secs: *secs,
                    start_tick: self.game.probe().tick,
                    since: Instant::now(),
                    applied: 0.0,
                });
                self.log_step(step, "turning");
                Flow::Blocked
            }
            Op::HandOver => {
                self.handed_over = true;
                self.ticks_per_frame = 0;
                self.log_step(step, "the player has the window");
                if handover_ends() {
                    self.log_note("OPENFORCE_HANDOVER=end: the run ends at the hand-over");
                    self.outcome = Some(Outcome::Pass);
                }
                Flow::Blocked
            }
        }
    }

    /// This frame's share of a running turn: by the wall clock on the real clock, else by ticks.
    fn turn(&mut self) {
        let Some(mut orbit) = self.orbit else {
            return;
        };
        let share = if self.script.settings.real_clock {
            orbit.since.elapsed().as_secs_f32() / orbit.secs
        } else {
            let ticks = self.game.probe().tick.saturating_sub(orbit.start_tick);
            ticks as f32 / secs_to_ticks(orbit.secs).max(1) as f32
        }
        .clamp(0.0, 1.0);
        self.game.turn_camera(orbit.total * (share - orbit.applied));
        orbit.applied = share;
        self.orbit = (share < 1.0).then_some(orbit);
    }

    /// One move of a drag, and its release on the last.
    fn drag_move(&mut self, drag: DragState) {
        let moved = drag.moved.saturating_add(1);
        let total = f32::from(DRAG_MOVES);
        let share = f32::from(moved) / total;
        let x = drag.from.0 + (drag.to.0 - drag.from.0) * share;
        let y = drag.from.1 + (drag.to.1 - drag.from.1) * share;
        self.pointer(x, y);
        if moved >= DRAG_MOVES {
            self.button(drag.button, false);
            self.drag = None;
        } else {
            self.drag = Some(DragState { moved, ..drag });
        }
    }

    /// Check a condition against a probe snapshot; on `false` the left value for the message.
    fn evaluate(&self, probe: &Probe, cond: &Cond) -> Result<(bool, Value), String> {
        let right = self.resolve_value(&cond.value)?;
        let left = probe_paths::read(probe, &cond.path)?;
        Ok((probe_paths::compare(&left, cond.cmp, &right), left))
    }

    /// A `%name` as its remembered value; any other value as itself.
    fn resolve_value(&self, value: &Value) -> Result<Value, String> {
        match value {
            Value::Var(name) => self
                .vars
                .get(name)
                .cloned()
                .ok_or_else(|| format!("unknown variable %{name} (no earlier `keep` set it)")),
            other => Ok(other.clone()),
        }
    }

    /// The pixel a target shows at.
    fn resolve(&self, target: &Target) -> Result<(f32, f32), String> {
        let viewport = self.viewport;
        let aim = |found: Option<(f32, f32)>, what: &str| {
            found.ok_or_else(|| format!("{what} is not on screen (pan or zoom first)"))
        };
        match target {
            Target::Px(x, y) => Ok((*x, *y)),
            Target::Frac(x, y) => Ok((x * viewport.0 as f32, y * viewport.1 as f32)),
            Target::Avatar => aim(self.game.aim_avatar(viewport), "the avatar"),
            Target::Cell(x, y) => {
                let (wx, wz) = (
                    (f32::from(*x) + 0.5) * CELL_SIZE,
                    (f32::from(*y) + 0.5) * CELL_SIZE,
                );
                aim(self.game.aim_ground(wx, wz, viewport), "the cell")
            }
            Target::Ground(x, z) => aim(self.game.aim_ground(*x, *z, viewport), "the ground point"),
            Target::GroundNear(dx, dz) => {
                let Some(at) = self.game.avatar_position() else {
                    return Err("the world has no avatar".to_string());
                };
                aim(
                    self.game.aim_ground(at[0] + dx, at[1] + dz, viewport),
                    "the ground near the avatar",
                )
            }
            Target::FigureTag(tag) => aim(self.game.aim_figure(tag, viewport), "the figure"),
        }
    }

    // ---- input helpers ---------------------------------------------------------------------

    fn send(&mut self, event: LiveEvent) {
        self.game.event(event, self.viewport);
    }

    fn pointer(&mut self, x: f32, y: f32) {
        self.send(LiveEvent::Cursor { x, y });
    }

    fn button(&mut self, button: Btn, pressed: bool) {
        self.send(LiveEvent::Button {
            button: button.button(),
            pressed,
        });
    }

    fn key(&mut self, key: sf_render::LiveKey, pressed: bool) {
        self.send(LiveEvent::Key { key, pressed });
    }

    fn press(&mut self, held: Held, pressed: bool) {
        match held {
            Held::Key(key) => self.key(key, pressed),
            Held::Button(button) => self.button(button, pressed),
        }
    }

    // ---- the frame's tail ------------------------------------------------------------------

    /// After the game's own frame: end a wait, release a hold, poll, and watch the clock.
    fn after_frame(&mut self) {
        if self.outcome.is_some() || self.handed_over {
            return;
        }
        let tick = self.game.probe().tick;
        if self.started.elapsed() > self.deadline {
            let line = self.current_line();
            self.timeout(
                line,
                format!(
                    "`set timeout` passed ({:.0} s)",
                    self.script.settings.timeout
                ),
            );
            return;
        }
        if let Some(capture) = self.capture.clone() {
            if capture.since.elapsed() > CAPTURE_PATIENCE {
                self.capture = None;
                self.fail(
                    self.current_line(),
                    format!(
                        "the window did not read {} back within {} s",
                        capture.path.display(),
                        CAPTURE_PATIENCE.as_secs()
                    ),
                );
            }
            return;
        }
        if let Some(hold) = self.hold {
            if tick >= hold.release_at {
                self.press(hold.held, false);
                self.hold = None;
            }
        }
        let Some(pending) = self.wait.clone() else {
            return;
        };
        match pending {
            Pending::Ticks { until, what } => {
                if tick >= until {
                    self.wait = None;
                    self.log_note(&format!("{what}: done at tick {tick}"));
                }
            }
            Pending::Frames { until, what } => {
                if self.frame >= until {
                    self.wait = None;
                    self.log_note(&format!("{what}: done at frame {}", self.frame));
                }
            }
            Pending::Poll {
                cond,
                until,
                line,
                text,
            } => {
                let probe = self.game.probe();
                match self.evaluate(&probe, &cond) {
                    Ok((true, left)) => {
                        self.wait = None;
                        let left = left.text();
                        self.log_note(&format!("{text}: holds ({} is {left})", cond.path));
                    }
                    Ok((false, _)) => {
                        if tick >= until {
                            self.wait = None;
                            self.timeout(
                                line,
                                format!("{text}: still false after the `within` budget"),
                            );
                        }
                    }
                    Err(e) => {
                        self.wait = None;
                        self.fail(line, e);
                    }
                }
            }
        }
    }

    /// The line the driver is at (the step just started, else the last one).
    fn current_line(&self) -> usize {
        self.next
            .checked_sub(1)
            .and_then(|at| self.script.steps.get(at))
            .map_or(0, |step| step.line)
    }

    fn fail(&mut self, line: usize, why: impl Into<String>) {
        if self.outcome.is_none() {
            let why = why.into();
            eprintln!("scenario: FAIL at line {line}: {why}");
            self.outcome = Some(Outcome::Fail { line, why });
        }
    }

    fn timeout(&mut self, line: usize, why: impl Into<String>) {
        if self.outcome.is_none() {
            let why = why.into();
            eprintln!("scenario: TIMEOUT at line {line}: {why}");
            self.outcome = Some(Outcome::Timeout { line, why });
        }
    }

    fn log_step(&mut self, step: &Step, result: &str) {
        let probe = self.game.probe();
        self.log.push(Entry {
            line: step.line,
            text: step.text.clone(),
            tick: probe.tick,
            frame: self.frame,
            result: result.to_string(),
            probe: probe_paths::probe_json(&probe),
        });
    }

    fn log_note(&mut self, note: &str) {
        self.notes.push(note.to_string());
    }

    /// The task's step log, for a runner that wants it in memory.
    #[must_use]
    pub fn logged_steps(&self) -> usize {
        self.log.len()
    }

    /// Whether every step has been started (the run may still be waiting on its last).
    #[must_use]
    pub fn steps_done(&self) -> bool {
        self.next >= self.script.steps.len()
    }
}

/// Whether the loop should keep the frame going (`Continue`) or wait (`Blocked`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    Continue,
    Blocked,
}

/// Whether a hand-over ends the run instead of leaving the window to the player
/// (`OPENFORCE_HANDOVER=end`, as SF1's harness sets it for unattended runs).
fn handover_ends() -> bool {
    handover_ends_for(std::env::var("OPENFORCE_HANDOVER").ok().as_deref())
}

/// [`handover_ends`] on a named setting.
fn handover_ends_for(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.eq_ignore_ascii_case("end"))
}

/// A duration in seconds as sim ticks: the fixed step is 10 Hz, so 1 s is 10 ticks and a positive
/// wait is at least one tick.
#[must_use]
pub fn secs_to_ticks(secs: f32) -> u64 {
    if !secs.is_finite() || secs <= 0.0 {
        return 0;
    }
    (f64::from(secs) * TICKS_PER_SECOND)
        .round()
        .max(1.0)
        .min(u64::MAX as f64) as u64
}

impl sf_render::VeilSource for Driver<'_> {
    fn fog_veil(&mut self) -> sf_render::fogveil::VeilState {
        sf_render::fogveil::VeilState::default()
    }
}

impl LiveApp for Driver<'_> {
    fn event(&mut self, event: LiveEvent, viewport: (u32, u32)) {
        // Injected input is the script's own; after a hand-over the window's real input is the
        // player's and goes to the game.
        if self.handed_over {
            self.game.event(event, viewport);
        }
    }

    fn frame(&mut self, viewport: (u32, u32)) -> LiveFrame {
        // The surface is real from the first presented frame; a zero size is the window still
        // being created and drives no steps.
        if viewport.0 > 0 && viewport.1 > 0 {
            self.viewport = viewport;
        }
        if self.frame == 0 {
            println!(
                "openforce-sf2: playing scenario {} ({} steps, window {}x{}, {} tick(s) a frame)",
                self.script.name,
                self.script.steps.len(),
                self.script.settings.window.0,
                self.script.settings.window.1,
                self.script.settings.speed
            );
        }
        self.frame += 1;
        sf_render::set_frame_tick_budget(if self.script.settings.real_clock {
            0
        } else {
            self.ticks_per_frame
        });
        if self.viewport.0 > 0 && self.viewport.1 > 0 {
            self.advance();
            self.turn();
        }
        let frame = self.game.frame(viewport);
        self.after_frame();
        frame
    }

    fn wants_exit(&self) -> bool {
        self.outcome.is_some()
    }

    fn take_scene(&mut self) -> Option<Scene> {
        self.game.take_scene()
    }

    fn scene_rejected(&mut self) {
        self.game.scene_rejected();
    }

    fn capture_request(&mut self) -> Option<PathBuf> {
        // One request per capture: a second frame must not read the same file back again.
        let capture = self.capture.as_mut()?;
        if capture.requested {
            return None;
        }
        capture.requested = true;
        Some(capture.path.clone())
    }

    fn capture_done(&mut self, path: &Path, result: Result<(u32, u32), String>) {
        let Some(capture) = self.capture.as_ref() else {
            return;
        };
        if capture.path != path {
            return;
        }
        let taken = self.capture.take().map(|c| c.path);
        match result {
            Ok((w, h)) => {
                if let Some(taken) = taken {
                    println!("scenario: captured {} ({w}x{h})", taken.display());
                    self.captures.push(taken.display().to_string());
                    self.log_note(&format!("captured {} ({w}x{h})", taken.display()));
                }
            }
            Err(e) => {
                let line = self.current_line();
                self.fail(line, format!("capture {}: {e}", path.display()));
            }
        }
    }

    fn ignores_close_request(&self) -> bool {
        // An unattended run ends on its own; after a hand-over the player closes the window.
        !self.handed_over
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_second_is_ten_ticks() {
        assert_eq!(secs_to_ticks(1.0), 10);
        assert_eq!(secs_to_ticks(0.5), 5);
        assert_eq!(secs_to_ticks(30.0), 300);
        assert_eq!(secs_to_ticks(1.6), 16);
        assert_eq!(secs_to_ticks(0.0), 0);
        assert_eq!(secs_to_ticks(-1.0), 0);
        assert_eq!(secs_to_ticks(0.01), 1);
        assert_eq!(secs_to_ticks(f32::NAN), 0);
    }

    #[test]
    fn the_outcome_words_and_codes() {
        let pass = Outcome::Pass;
        assert_eq!((pass.word(), pass.code()), ("PASS", 0));
        let fail = Outcome::Fail {
            line: 3,
            why: "x".to_string(),
        };
        assert_eq!((fail.word(), fail.code()), ("FAIL", 1));
        let timeout = Outcome::Timeout {
            line: 4,
            why: "x".to_string(),
        };
        assert_eq!((timeout.word(), timeout.code()), ("TIMEOUT", 2));
    }

    #[test]
    fn a_hand_over_ends_only_when_the_setting_says_so() {
        assert!(handover_ends_for(Some("end")));
        assert!(handover_ends_for(Some("END")));
        assert!(!handover_ends_for(Some("no")));
        assert!(!handover_ends_for(Some("")));
        assert!(!handover_ends_for(None));
    }
}

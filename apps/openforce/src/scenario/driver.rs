// SPDX-License-Identifier: GPL-3.0-or-later
//! The scenario driver: a [`LiveApp`] that wraps the shell and plays a script into it.
//!
//! Each frame, before the shell draws, the driver runs its script as far as the next wait. An
//! input step becomes a queue of small acts (move, press, release, key, wheel, text, a few
//! frames of settling). Two ways to deliver an act:
//!
//! * **inject** hands the same [`LiveEvent`] the window host would hand over, through the same
//!   `LiveApp::event` entry the host calls, so the game's handlers, the HUD hit tests and the
//!   frame loop behave as in a played session. The window and its renderer are real.
//! * **os** sends the act to the operating system (`SendInput`) and lets it come back through
//!   winit, the host's translation and cursor capture, and this driver's `event`, which only
//!   forwards.
//!
//! Every step is logged (`log.json`); a failure writes `failure.png` and ends the run.

use super::osinput::Os;
use super::probe;
use super::remote::{self, Recording, Serve};
use super::script::{parse_session_line, Btn, Cmp, Cond, Op, Scenario, Setup, Step, Target, Wait};

/// Whether the cutscene fast-forward is on (`OPENFORCE_SCENARIO_FFWD=1`). Off by default: the
/// sim ticks are the same, but the renderer builds its picture frame by frame (the weather's
/// followed wind, the fog veil's fade, the held light), so a capture after fewer drawn frames is
/// not the golden. For probes and `expect`s, never for a golden comparison (`docs/TESTING.md`).
fn ffwd_enabled() -> bool {
    std::env::var_os("OPENFORCE_SCENARIO_FFWD").is_some_and(|v| !v.is_empty() && v != "0")
}
use crate::shell::Shell;
use serde_json::{json, Value};
use sf_render::{LiveApp, LiveButton, LiveEvent, LiveFrame, LiveKey};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How an act reaches the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputMode {
    Inject,
    Os,
}

/// The presses the drag steps sent (kb-r63c item 2): every `drag` schedules one press and one
/// release; the count is compared with the character window's own (`input.charwin_presses`).
static DRAG_PRESSES_SENT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many drag presses the steps sent since the scenario started.
pub(super) fn drag_presses_sent() -> u64 {
    DRAG_PRESSES_SENT.load(std::sync::atomic::Ordering::Relaxed)
}

/// Start the count over (a scenario's first frame).
pub(super) fn reset_drag_presses() {
    DRAG_PRESSES_SENT.store(0, std::sync::atomic::Ordering::Relaxed);
}

impl InputMode {
    pub fn name(self) -> &'static str {
        match self {
            InputMode::Inject => "inject",
            InputMode::Os => "os",
        }
    }
}

/// The clock a scenario runs on (`docs/TESTING.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clock {
    /// Real time: the app's fixed-step loop follows the wall clock and a wait counts seconds.
    Real,
    /// The harness clock: every presented frame runs a stated number of sim ticks (`speed`, one
    /// by default), and every wait is counted in ticks. `wait 1s` is 10 ticks (CORE-01, 10 Hz),
    /// `wait Nt` is N ticks, `wait Nf` is N frames (one tick each while a step settles).
    Fixed,
}

impl Clock {
    pub fn name(self) -> &'static str {
        match self {
            Clock::Real => "realtime",
            Clock::Fixed => "fixed",
        }
    }
}

#[derive(Clone, Debug)]
enum Act {
    Move(f32, f32),
    /// Re-aim at a target that may have moved since the step began, then move the cursor there.
    Aim(Target),
    Button(Btn, bool),
    Key(LiveKey, bool),
    Wheel(f32),
    Text(char),
    Frames(u32),
    Seconds(f32),
}

enum Block {
    Frames(u32),
    /// A wall-clock wait (a real-time run only).
    Until(Instant),
    /// A wait counted in sim ticks (`docs/TESTING.md`).
    Ticks(TickWait),
    Cond(Cond, Deadline, Option<Cond>),
    Capture,
    /// Scrolling the view towards a target with the arrow keys.
    Pan(Target, Deadline, Vec<LiveKey>, PanWatch),
    /// A per-tick probe log (`watch`): the ticks still to sample.
    Watch(u64),
    /// Driving the developer menu's selection to a row by its label (`devmenu row TEXT`): the
    /// wanted text and the Down presses spent so far.
    DevRow {
        want: String,
        presses: u32,
    },
}

/// A wait counted in sim ticks: it ends when the sim reaches `until`, or when the run has drawn
/// the frames those ticks would have taken (`by_frame`). A paused game menu, the main menu and a
/// load stop the sim, so a tick-target alone could never be reached there and a scripted wait
/// would hang. For a condition wait (`wait_until ... within S`) the frame bound is the nominal
/// wall time S at 60 fps (so a multiplayer session held for a peer, whose sim time does not pass,
/// waits S in frames); for a counted wait it is the frames S ticks take at the run's speed.
/// Before the game runs (menus and loads, no sim time) the fixed clock counts presented frames at
/// the nominal 60 fps cadence with `until` at `u64::MAX`: a loaded machine runs frames slower in
/// wall time, so its waits are bounded by work done, never by the wall clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TickWait {
    until: u64,
    by_frame: u64,
}

impl TickWait {
    fn new(now_tick: u64, ticks: u64, frame: u64, ticks_per_frame: u32) -> Self {
        let rate = u64::from(ticks_per_frame.max(1));
        Self {
            until: now_tick + ticks,
            by_frame: frame + ticks.div_ceil(rate),
        }
    }

    fn done(self, tick: u64, frame: u64) -> bool {
        tick >= self.until || frame >= self.by_frame
    }
}

/// How many frames a `pan_to` may hold its keys while the view does not move before it fails
/// (pt-lia L1/L9: a pan that can never reach its target, at the map's edge, ran for the whole
/// 60 s deadline on the wall clock - thousands of ticks of game time).
const PAN_STALL_FRAMES: u32 = 90;

/// What a `pan_to` saw of the view's centre: where it was and for how many frames it stood still.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PanWatch {
    at: Option<(i32, i32)>,
    still: u32,
}

impl PanWatch {
    /// Note the view centre of this frame while keys are held; `true` when the view has stood
    /// still for [`PAN_STALL_FRAMES`] frames.
    fn stalled(&mut self, now: (i32, i32)) -> bool {
        if self.at == Some(now) {
            self.still += 1;
        } else {
            self.at = Some(now);
            self.still = 0;
        }
        self.still >= PAN_STALL_FRAMES
    }
}

/// The most Down presses a `devmenu row` step sends: one full turn of the developer menu's
/// selectable rows (43 today, the heads skipped), so a row that does not exist fails the step
/// instead of being hunted for the run's whole time limit.
const DEVROW_TURN: u32 = 64;

/// One evaluation of a `devmenu row` step (round 26).
#[derive(Clone, Debug, PartialEq, Eq)]
enum DevRowStep {
    /// The panel's chosen row carries the wanted text: the step is finished.
    Done,
    /// Another Down may reach it.
    Press,
    /// The turn is spent or the panel cannot be read: the step fails, saying why.
    Failed(String),
}

/// Whether a `devmenu row` step is looking at its row: the substring test the scenarios spell
/// `expect devmenu.row contains ...`, applied case-insensitively so a capital in the label does
/// not matter.
fn devmenu_row_matches(label: &str, want: &str) -> bool {
    label.to_lowercase().contains(&want.to_lowercase())
}

/// [`DevRowStep`] for the row label the panel shows now, the wanted text and the presses spent.
fn devmenu_row_step(label: Option<&str>, want: &str, presses: u32) -> DevRowStep {
    let Some(label) = label else {
        return DevRowStep::Failed(
            "devmenu row: the panel's row is not readable (is the game running?)".into(),
        );
    };
    if devmenu_row_matches(label, want) {
        return DevRowStep::Done;
    }
    if presses >= DEVROW_TURN {
        return DevRowStep::Failed(format!(
            "devmenu row: no row contains {want:?} within {DEVROW_TURN} Down presses (last row {label:?})"
        ));
    }
    DevRowStep::Press
}

/// When a wait gives up: sim ticks (or presented frames before the game runs) on the fixed
/// clock, wall time on the real-time clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Deadline {
    Ticks(TickWait),
    Instant(Instant),
}

impl Deadline {
    fn reached(self, tick: u64, frame: u64) -> bool {
        match self {
            Deadline::Ticks(w) => w.done(tick, frame),
            Deadline::Instant(t) => Instant::now() > t,
        }
    }
}

/// The result of a finished step.
struct Logged {
    n: usize,
    line: usize,
    text: String,
    ok: bool,
    detail: String,
    frame: u64,
    tick: Option<u64>,
    ms: u128,
}

/// The share of the way to the wave the following camera covers in one frame.
const FOLLOW_EASE: f32 = 0.06;

/// The capture camera over a wave standing at `cells`, `ty` the ground height under it: the
/// standard RTS distance (40 units up, 30 cells back), from the middle of the wave's box, backed
/// off when the box is wider than 20 cells each way. `None` without members.
fn wave_view(cells: &[[f32; 2]], ty: f32) -> Option<[f32; 6]> {
    let first = *cells.first()?;
    let (lo, hi) = cells.iter().fold((first, first), |(lo, hi), c| {
        (
            [lo[0].min(c[0]), lo[1].min(c[1])],
            [hi[0].max(c[0]), hi[1].max(c[1])],
        )
    });
    let cell = sf_render::std_camera::CELL_SIZE;
    let (x, z) = ((lo[0] + hi[0]) / 2.0 * cell, (lo[1] + hi[1]) / 2.0 * cell);
    let half = (hi[0] - lo[0]).max(hi[1] - lo[1]) / 2.0;
    let back = (half / 20.0).max(1.0);
    Some([x, ty + 40.0 * back, z - 42.0 * back, x, ty, z])
}

/// Drop the array rows that begin with any of `prefixes` (`keep NAME <path> except PREFIX...`).
/// A non-array value is left as it is; identity rows are `name@cell...` strings.
fn without_prefixes(value: serde_json::Value, prefixes: &[String]) -> serde_json::Value {
    match value {
        serde_json::Value::Array(rows) => serde_json::Value::Array(
            rows.into_iter()
                .filter(|row| {
                    !row.as_str()
                        .is_some_and(|s| prefixes.iter().any(|p| s.starts_with(p)))
                })
                .collect(),
        ),
        other => other,
    }
}

pub struct Driver<'a> {
    shell: &'a mut Shell,
    scenario: Scenario,
    mode: InputMode,
    clock: Clock,
    /// The sim clock's speed: ticks per frame on the fixed clock, a time multiplier otherwise.
    speed: f32,
    out: PathBuf,
    os: Option<Os>,
    next: usize,
    current: Option<(Step, Instant, usize)>,
    acts: VecDeque<Act>,
    block: Option<Block>,
    capture_path: Option<PathBuf>,
    /// When the pending capture was asked for: a capture the window never reads back fails after
    /// [`CAPTURE_PATIENCE`] rather than holding the whole run to its time limit.
    capture_since: Option<Instant>,
    captures: Vec<String>,
    log: Vec<Logged>,
    frame: u64,
    viewport: (u32, u32),
    started: Instant,
    pointer: (f32, f32),
    step_failed: Option<String>,
    expect_failures: usize,
    /// The run is over and `final`/`failure` has been captured (or could not be).
    finished: Option<Result<(), String>>,
    /// A last capture is wanted before the run ends, and since when.
    closing: Option<PathBuf>,
    closing_since: Option<Instant>,
    focus_sent: bool,
    os_checked: bool,
    notes: Vec<String>,
    vars: probe::Vars,
    /// The values `keep` remembered, by name (`%NAME` in an `expect`'s value).
    kept: std::collections::BTreeMap<String, serde_json::Value>,
    /// `setup peace`: keep every figure of the player's side out of fights for the rest of the run.
    peace: bool,
    /// `setup alone`: keep every figure that is not the player's out of the world.
    alone: bool,
    /// `view follow ai_wave`: the target height and the camera pinned for the last frame.
    follow: Option<(f32, Option<[f32; 6]>)>,
    /// The paths a `watch` step samples every tick.
    watch_paths: Vec<String>,
    /// A live session (`openforce run --serve`): the steps come from requests, not from the file.
    remote: Option<Remote>,
    /// `handover` ran: the player drives the window, the script does nothing more.
    handed_over: bool,
    /// The warm runner's batch (`--warm`, `docs/TESTING.md` "Warm runner"): the scenarios this
    /// process plays after the first, one after another, each from the freshly loaded world. The
    /// snapshot is taken once the first scenario's own world has loaded.
    warm: Option<WarmRun>,
    /// The adapter name the run's `log.json` records (a warm batch writes one per scenario and
    /// the report arrives only after the loop).
    adapter: String,
    /// A warm reset began: the next scene the shell hands over is its own and is rebuilt cold
    /// (`Scene::cold_reset`).
    warm_reset_armed: bool,
    /// The step `measure`'s running stretch.
    stretch: super::measure::Stretch,
}

/// A warm process' remaining scenarios, and the state its reset puts back.
struct WarmRun {
    /// The scenarios still to play, in order (the first one is running when this is made).
    queue: std::collections::VecDeque<String>,
    /// The command line's `--input`, and the folders a scenario's run and saves go into.
    mode: InputMode,
    run_root: std::path::PathBuf,
    save_dir: std::path::PathBuf,
    /// What this process's warm scenarios saw, in order.
    reports: Vec<WarmReport>,
    /// The window was asked to close (a warm process' closing event) or the batch ended.
    closing: bool,
}

/// One warm scenario's result, as the run prints and reports.
struct WarmReport {
    name: String,
    /// The verdict: `Ok` is a pass; `Err` is the failure's reason.
    verdict: Result<(), String>,
    /// The scenario's own `known_failure` mark, when its file had one.
    known: Option<String>,
    /// The steps it ran, its notes and captures, and where its own folder was: the warm batch's
    /// first scenario writes its `log.json` from these (the driver's `log` and `out` move on to
    /// the next scenario by then).
    steps: Vec<Value>,
    notes: Vec<String>,
    captures: Vec<String>,
    out: std::path::PathBuf,
    steps_total: usize,
    seconds: f32,
}

/// The live session's state (`scenario/remote.rs`): where requests come from, the request whose
/// steps are running, the replay being recorded.
struct Remote {
    serve: Serve,
    /// The request whose steps are queued or running; nothing else is read until it is answered.
    pending: Option<Pending>,
    rec: Recording,
    /// The line number the next request's steps carry (a session has no file).
    next_line: usize,
    /// `quit` was answered: the window closes.
    quit: bool,
}

struct Pending {
    id: Value,
    /// The index in `scenario.steps` the request's steps end at (exclusive).
    end: usize,
    /// `log.len()` when the request began: its steps' results are the entries after it.
    first_log: usize,
    /// How many captures existed when it began: the new ones are reported.
    first_capture: usize,
    started: Instant,
    /// A `capture` request: the reply names the picture.
    capture: bool,
}

impl<'a> Driver<'a> {
    pub fn new(
        shell: &'a mut Shell,
        scenario: Scenario,
        mode: InputMode,
        clock: Clock,
        out: PathBuf,
    ) -> Self {
        let speed = scenario.settings.speed;
        Self {
            shell,
            scenario,
            mode,
            clock,
            speed,
            out,
            os: None,
            next: 0,
            current: None,
            acts: VecDeque::new(),
            block: None,
            capture_path: None,
            capture_since: None,
            captures: Vec::new(),
            log: Vec::new(),
            frame: 0,
            viewport: (0, 0),
            started: Instant::now(),
            pointer: (0.0, 0.0),
            step_failed: None,
            expect_failures: 0,
            finished: None,
            closing: None,
            closing_since: None,
            focus_sent: false,
            os_checked: false,
            notes: Vec::new(),
            vars: probe::Vars::new(),
            kept: std::collections::BTreeMap::new(),
            peace: false,
            alone: false,
            follow: None,
            watch_paths: Vec::new(),
            remote: None,
            handed_over: false,
            warm: None,
            adapter: String::new(),
            warm_reset_armed: false,
            stretch: Default::default(),
        }
    }

    /// Feed this driver from a live session instead of the scenario's own steps.
    pub fn serve(mut self, serve: Serve, settings: Vec<String>) -> Self {
        self.remote = Some(Remote {
            serve,
            pending: None,
            rec: Recording::new(settings),
            next_line: 1,
            quit: false,
        });
        self
    }

    /// Play the rest of a warm batch in this window after the current scenario: the scenarios
    /// `queue`, in order, each from the game a cold start would have built (`docs/TESTING.md`,
    /// "Warm runner"; `shell::warmreset`).
    pub fn warm_batch(
        mut self,
        queue: Vec<String>,
        mode: InputMode,
        run_root: std::path::PathBuf,
        save_dir: std::path::PathBuf,
    ) -> Self {
        self.warm = Some(WarmRun {
            queue: queue.into(),
            mode,
            run_root,
            save_dir,
            reports: Vec::new(),
            closing: false,
        });
        self
    }

    /// The scenario just ended: if the batch has another, write this one's result and log and
    /// rebuild the game for the next (`warm_advance`); `false` ends the run here.
    fn warm_next(&mut self) -> bool {
        let verdict = self.verdict();
        if self.warm.as_ref().is_none_or(|w| w.closing) {
            return false;
        }
        if self.warm.as_ref().is_some_and(|w| w.queue.is_empty()) {
            // The last scenario: report it; the run's own end captures and logs it.
            if let Some((_, report)) = self.warm_report(verdict) {
                if let Some(warm) = self.warm.as_mut() {
                    warm.reports.push(report);
                }
            }
            return false;
        }
        // A middle scenario takes its closing picture first.
        if self.closing.is_none() {
            self.finished = Some(verdict);
            self.close_with("final.png");
            return true;
        }
        false
    }

    /// Report the scenario that ended and start the batch's next one in a rebuilt game. `false`
    /// when there is nothing more to play (the batch's last one) or the reset failed.
    fn warm_advance(&mut self, verdict: Result<(), String>) -> bool {
        if self.warm.as_ref().is_none_or(|w| w.closing) {
            return false;
        }
        if let Some((_, report)) = self.warm_report(verdict) {
            self.write_log_at_end(&self.adapter.clone(), self.frame);
            if let Some(warm) = self.warm.as_mut() {
                warm.reports.push(report);
            }
        }
        let Some(next) = self.warm.as_mut().and_then(|w| w.queue.pop_front()) else {
            return false;
        };
        let (run_root, save_dir) = match self.warm.as_ref() {
            Some(w) => (w.run_root.clone(), w.save_dir.clone()),
            None => return false,
        };
        let prepared = match crate::scenario::warm_scenario(&next, &run_root, &save_dir) {
            Ok(prepared) => prepared,
            Err(why) => {
                eprintln!("scenario: warm batch: {next}: {why}");
                if let Some(warm) = self.warm.as_mut() {
                    warm.queue.clear();
                }
                return false;
            }
        };
        // The run's own pins (the input mode, the clock, the hour, the weather), then the game the
        // cold path would have built for this scenario (`build_game` + `install_game`).
        crate::scenario::apply_run_pins(
            &prepared.scenario,
            self.clock == Clock::Real,
            self.warm
                .as_ref()
                .is_some_and(|w| w.mode == InputMode::Inject),
        );
        let mut options = self.shell.options_clone_for_warm();
        crate::scenario::apply(&prepared.scenario, &mut options);
        self.shell.set_options_for_warm(options);
        if let Err(why) = self.shell.restart_warm_game() {
            eprintln!("scenario: warm batch: the reset failed: {why}; the batch ends");
            if let Some(warm) = self.warm.as_mut() {
                warm.queue.clear();
            }
            return false;
        }
        // The reset's own first frame is posed before its scene hand-over lands: the renderer
        // must already be a fresh start's then.
        sf_render::forget_temporal_state_before_next_frame();
        self.begin_warm_scenario(prepared);
        self.warm_reset_armed = true;
        true
    }

    /// Put the driver back to the start of a fresh scenario: its own `Scenario`, the run's
    /// counters zeroed, its run folder and log.
    fn begin_warm_scenario(&mut self, prepared: crate::scenario::WarmPrepared) {
        let crate::scenario::WarmPrepared {
            scenario,
            out,
            save_root,
        } = prepared;
        self.out = out;
        self.scenario = scenario;
        self.next = 0;
        self.current = None;
        self.acts.clear();
        self.block = None;
        self.capture_path = None;
        self.capture_since = None;
        self.captures.clear();
        self.log.clear();
        self.frame = 0;
        self.pointer = (0.0, 0.0);
        self.step_failed = None;
        self.expect_failures = 0;
        self.finished = None;
        self.closing = None;
        self.closing_since = None;
        self.focus_sent = false;
        self.os_checked = false;
        self.notes.clear();
        self.vars.clear();
        self.kept.clear();
        self.peace = false;
        self.alone = false;
        self.follow = None;
        self.watch_paths.clear();
        self.handed_over = false;
        self.started = Instant::now();
        self.speed = self.scenario.settings.speed;
        reset_drag_presses();
        crate::ingame::reset_charwin_presses();
        crate::crash::set_harness_dir(&self.out);
        crate::ledger::install_panic_hook(&self.out);
        if let Some(root) = save_root {
            let removed = crate::scenario::clear_saves_public(&root);
            if removed > 0 {
                eprintln!(
                    "scenario {}: cleared {removed} save(s) of an earlier run under {}",
                    self.scenario.name,
                    root.display()
                );
            }
        }
        eprintln!(
            "scenario: warm batch: playing {} from the freshly built game",
            self.scenario.name
        );
    }

    /// Whether the shell is still putting the map's scene on the GPU (a warm reset's hand-over):
    /// a scenario's steps wait for the game it started, as a cold run's first wait does
    /// (`wait_until cutscene` runs while Loading, and `advance` must not step past it).
    fn waiting_for_scene(&self) -> bool {
        matches!(self.shell.phase(), crate::shell::Phase::Loading) && self.warm.is_some()
    }

    /// The run's `speed` as ticks per frame (a fixed run's base rate).
    fn ticks_per_frame(&self) -> u32 {
        (self.speed.round() as i64)
            .clamp(1, 50)
            .try_into()
            .unwrap_or(1)
    }

    /// Ticks the frame about to be drawn runs (`docs/TESTING.md`): a counted wait or a polled
    /// `wait_until` runs at the run's `speed`; a step's settle frames, a `pan_to` and a capture
    /// run one tick, so clicks stay a tick apart and the view's scroll converges.
    fn frame_tick_budget(&self) -> u32 {
        if self.clock == Clock::Real {
            return 0;
        }
        match self.block {
            // A recording (`set frame_dir`) advances the sim by the run's `speed` per captured
            // frame, so a sped-up walk is recorded at a watchable cadence; an ordinary capture
            // is one tick (the golden captures' rule).
            Some(Block::Capture) if self.scenario.settings.frame_dir.is_some() => {
                self.ticks_per_frame()
            }
            Some(Block::Frames(_) | Block::Pan(..) | Block::Capture | Block::Until(_)) => 1,
            // The dev menu is pure UI and its row is read each frame: one tick a press.
            Some(Block::DevRow { .. }) => 1,
            Some(Block::Ticks(_) | Block::Cond(..)) | None => self.ticks_per_frame(),
            // A `watch` samples once per tick (the per-tick sequence is the point).
            Some(Block::Watch(_)) => 1,
        }
    }

    /// The sim tick now (0 before the game runs).
    /// `view follow ai_wave`: re-pin the capture camera over the campaign attack wave. The wave
    /// walks while a state is held and the pace of a run is the machine's, so a camera on fixed
    /// cells lost part of it (`aiwave25_review`). The view eases to its target, a wider spread
    /// backs it off.
    fn follow_view(&mut self) {
        let Some((ty, last)) = self.follow else {
            return;
        };
        let Some(game) = self.shell.game() else {
            return;
        };
        let world = game.world_ref();
        let cells: Vec<[f32; 2]> = world
            .ai
            .clans
            .values()
            .flat_map(|c| c.goal.groups.values())
            .filter(|g| matches!(g.activity, sf_game::ai::Activity::Attack { .. }))
            .flat_map(|g| g.members.iter())
            .filter_map(|m| world.figure(*m))
            .map(|f| [f32::from(f.cell.x), f32::from(f.cell.y)])
            .collect();
        let Some(wanted) = wave_view(&cells, ty) else {
            return;
        };
        let view = last.map_or(wanted, |from| {
            let mut v = from;
            for (v, to) in v.iter_mut().zip(wanted) {
                *v += (to - *v) * FOLLOW_EASE;
            }
            v
        });
        self.follow = Some((ty, Some(view)));
        super::set_view(Some(view));
    }

    fn tick(&self) -> u64 {
        self.shell.game().map_or(0, |g| g.tick())
    }

    /// `wait_until cutscene == false` (the intro every autostart scenario waits out): the sim
    /// runs the frames' ticks, `speed` per frame as before, but the frames between are not drawn
    /// (only with `OPENFORCE_SCENARIO_FFWD=1`; see [`ffwd_enabled`]).
    /// The wait ends on the same tick: the condition is looked at after every chunk of ticks.
    fn fast_forward_cutscene_wait(&mut self) {
        if self.clock != Clock::Fixed || self.remote.is_some() || !ffwd_enabled() {
            return;
        }
        let Some(Block::Cond(cond, ..)) = &self.block else {
            return;
        };
        if cond.path != "cutscene" || cond.cmp != Cmp::Eq || cond.value != serde_json::json!(false)
        {
            return;
        }
        let chunk = self.ticks_per_frame();
        if let Some(game) = self.shell.game_mut() {
            game.fast_forward_cutscene(chunk, 4000);
        }
    }

    /// A wait of `secs` on the run's clock: sim ticks at 10 Hz once the game runs, presented
    /// frames at the nominal 60 fps before it (menus and loads: no sim time passes there, and a
    /// wall-clock budget would expire under load while the work is still pending), wall time on
    /// the real-time clock.
    fn deadline(&self, secs: f32) -> Deadline {
        if self.clock == Clock::Fixed {
            if self.shell.game().is_some() {
                Deadline::Ticks(TickWait {
                    until: self.tick() + secs_to_ticks(secs),
                    // A held session (mp_hold, sim time stopped): the wait's nominal wall time
                    // in presented frames, not the frames at the speed rate (net25_place).
                    by_frame: self.frame + secs_to_frames(secs),
                })
            } else {
                Deadline::Ticks(TickWait {
                    until: u64::MAX,
                    by_frame: self.frame + secs_to_frames(secs),
                })
            }
        } else {
            Deadline::Instant(Instant::now() + Duration::from_secs_f32(secs))
        }
    }

    /// A wait of `secs` as a block, on the run's clock.
    fn wait_block(&self, secs: f32) -> Block {
        match self.deadline(secs) {
            Deadline::Ticks(w) => Block::Ticks(w),
            Deadline::Instant(t) => Block::Until(t),
        }
    }

    /// Whether the run passed; the reason when it did not.
    pub fn outcome(&self) -> Result<(), String> {
        // A live session is not a pass or a fail: it ends when the player does.
        if self.remote.is_some() {
            return Ok(());
        }
        match &self.finished {
            Some(r) => r.clone(),
            None => Err("the window closed before the scenario ended".into()),
        }
    }

    /// Write `log.json`.
    pub fn write_log(&self, adapter: &str, frames: u64) -> Result<PathBuf, String> {
        let doc = self.log_doc(adapter, frames);
        let path = self.out.join("log.json");
        let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&self.out).map_err(|e| format!("{}: {e}", self.out.display()))?;
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(path)
    }

    /// Write `log.json` for the scenario a warm batch started with, which `run_with` does after
    /// the window loop (by then the driver's `out` is the last scenario's): the first scenario's
    /// folder and its own recorded steps.
    pub fn write_first_log(&self, adapter: &str, frames: u64) -> Option<std::path::PathBuf> {
        let warm = self.warm.as_ref()?;
        let first = warm.reports.first()?;
        let doc = json!({
            "scenario": first.name,
            "input": self.mode.name(),
            "clock": self.clock.name(),
            "result": match &first.verdict {
                Ok(()) => "pass".to_string(),
                Err(e) => format!("fail: {e}"),
            },
            "known_failure": first.known,
            "adapter": adapter,
            "frames": frames,
            "steps_total": first.steps_total,
            "steps_run": first.steps.len(),
            "steps": first.steps,
            "notes": first.notes,
            "captures": first.captures,
            "seconds": first.seconds,
        });
        let path = first.out.join("log.json");
        let text = serde_json::to_string_pretty(&doc).ok()?;
        std::fs::create_dir_all(&first.out).ok()?;
        std::fs::write(&path, text).ok()?;
        Some(path)
    }

    /// `log.json` of this driver as the scenario left it, as a warm batch finishes one (the
    /// run's own `write_log` happens after the window loop, which a batch's middle scenarios
    /// never reach).
    pub fn write_log_at_end(&self, adapter: &str, frames: u64) {
        if let Err(e) = self.write_log(adapter, frames) {
            eprintln!("scenario: the log was not written: {e}");
        }
    }

    /// The log as a document (`log.json`, and a live session's `report`).
    fn log_doc(&self, adapter: &str, frames: u64) -> Value {
        let steps: Vec<Value> = self
            .log
            .iter()
            .map(|l| {
                json!({
                    "n": l.n, "line": l.line, "step": l.text, "ok": l.ok, "detail": l.detail,
                    "frame": l.frame, "tick": l.tick, "ms": l.ms,
                })
            })
            .collect();
        json!({
            "scenario": self.scenario.name,
            "input": self.mode.name(),
            "clock": self.clock.name(),
            "ticks_per_frame": if self.clock == Clock::Fixed { self.ticks_per_frame() } else { 0 },
            "speed": self.speed,
            "peace": self.peace,
            "window": [self.viewport.0, self.viewport.1],
            "handed_over": self.handed_over,
            "adapter": adapter,
            "frames": frames,
            "result": match &self.finished {
                Some(Ok(())) => "pass".to_string(),
                Some(Err(e)) => format!("fail: {e}"),
                None => "fail: window closed early".to_string(),
            },
            "known_failure": self.scenario.settings.known_failure,
            "expect_failures": self.expect_failures,
            "steps_total": self.scenario.steps.len(),
            "steps_run": self.log.len(),
            "captures": self.captures,
            "notes": self.notes,
            "steps": steps,
            "seconds": self.started.elapsed().as_secs_f32(),
        })
    }

    // ----- delivery --------------------------------------------------------------------------

    fn emit(&mut self, act: &Act) -> Result<(), String> {
        let viewport = self.viewport;
        match (self.mode, act) {
            (InputMode::Inject, Act::Move(x, y)) => {
                self.pointer = (*x, *y);
                self.shell
                    .event(LiveEvent::Cursor { x: *x, y: *y }, viewport);
            }
            (InputMode::Inject, Act::Button(b, pressed)) => self.shell.event(
                LiveEvent::Button {
                    button: match b {
                        Btn::Left => LiveButton::Left,
                        Btn::Middle => LiveButton::Middle,
                        Btn::Right => LiveButton::Right,
                    },
                    pressed: *pressed,
                },
                viewport,
            ),
            (InputMode::Inject, Act::Key(k, pressed)) => self.shell.event(
                LiveEvent::Key {
                    key: *k,
                    pressed: *pressed,
                },
                viewport,
            ),
            (InputMode::Inject, Act::Wheel(n)) => self.shell.event(LiveEvent::Wheel(*n), viewport),
            (InputMode::Inject, Act::Text(c)) => self.shell.event(LiveEvent::Text(*c), viewport),
            (InputMode::Os, act) => {
                let os = self.os.as_ref().ok_or("no OS input attached")?;
                match act {
                    Act::Move(x, y) => {
                        self.pointer = (*x, *y);
                        os.mouse_move(*x, *y)?;
                    }
                    Act::Button(b, p) => os.button(*b, *p)?,
                    Act::Key(k, p) => os.key(*k, *p)?,
                    Act::Wheel(n) => os.wheel(*n)?,
                    Act::Text(c) => os.text(*c)?,
                    Act::Frames(_) | Act::Seconds(_) | Act::Aim(_) => {}
                }
            }
            (_, Act::Frames(_) | Act::Seconds(_) | Act::Aim(_)) => {}
        }
        Ok(())
    }

    fn settle(&self) -> u32 {
        match self.mode {
            InputMode::Inject => 2,
            InputMode::Os => 4,
        }
    }

    // ----- steps -----------------------------------------------------------------------------

    fn click_acts(&self, button: Btn, at: (f32, f32), target: &Target) -> Vec<Act> {
        click_acts(self.settle(), button, at, target)
    }

    fn aim(&mut self, target: &Target) -> Result<(f32, f32), String> {
        // A free site is one nobody stands on: the scripts' walkers are wherever their walk has
        // got to, so they are stepped off the site before it is looked up (as `setup building`).
        if let Target::Site(kind) = target {
            if let Some(note) = probe::clear_site(self.shell, *kind, self.viewport) {
                self.notes.push(note);
            }
        }
        if let Target::Rts(name) = target {
            self.turn_plan_row(name);
        }
        probe::resolve(self.shell, target, self.viewport, &self.vars)
    }

    /// Turn a worker's plan row to the page the `click rts Place(k)` step's plan is on: the row
    /// shows eight plans a page and pages the rest through its navigator (UI-01-127, O-F10). A
    /// click aimed at a plan on a later page used to land outside the row - the click armed
    /// nothing and said nothing (pt-free6 F6-13's ten `Place(k)` steps).
    fn turn_plan_row(&mut self, name: &str) {
        let Some(game) = self.shell.running_game_mut() else {
            return;
        };
        let view = game.rts_view();
        if !crate::ingame::planrow::needs_pages(&view.buttons) {
            return;
        }
        let want = name.to_ascii_lowercase();
        let Some(index) = view
            .buttons
            .iter()
            .position(|b| format!("{:?}", b.action).to_ascii_lowercase() == want)
        else {
            return;
        };
        let page = index / crate::ingame::planrow::PLAN_PAGE;
        if let Some(ui) = game.ui_mut() {
            let mut guard = 0;
            while ui.row_page() < page && guard < 32 {
                ui.flip_plans(1);
                guard += 1;
            }
            while ui.row_page() > page && guard < 64 {
                ui.flip_plans(-1);
                guard += 1;
            }
        }
    }

    /// Turn a step into acts / a block. `Err` fails the scenario.
    /// Turn a step into acts / a block. `Err` fails the scenario.
    fn begin(&mut self, step: &Step) -> Result<(), String> {
        let s = self.settle();
        match &step.op {
            Op::Wait(Wait::Frames(n)) => self.block = Some(Block::Frames(*n)),
            Op::Wait(Wait::Seconds(t)) => self.block = Some(self.wait_block(*t)),
            Op::Wait(Wait::Wall(t)) => {
                self.block = Some(Block::Until(Instant::now() + Duration::from_secs_f32(*t)));
            }
            Op::Wait(Wait::Ticks(n)) => {
                self.block = Some(Block::Ticks(TickWait::new(
                    self.tick(),
                    *n,
                    self.frame,
                    self.ticks_per_frame(),
                )));
            }
            Op::WaitUntil(cond, within) => {
                self.block = Some(Block::Cond(cond.clone(), self.deadline(*within), None));
            }
            Op::WaitUntilUnless(cond, within, unless) => {
                self.block = Some(Block::Cond(
                    cond.clone(),
                    self.deadline(*within),
                    Some(unless.clone()),
                ));
            }
            Op::Move(t) => {
                let at = self.aim(t)?;
                self.acts.extend([Act::Move(at.0, at.1), Act::Frames(s)]);
            }
            Op::Click(b, t) => {
                let at = self.aim(t)?;
                self.acts.extend(self.click_acts(*b, at, t));
            }
            Op::Double(t) => {
                let at = self.aim(t)?;
                // A double click reaches the game as two presses in the same tick: the game's
                // window is a few ticks wide (INPUT-01-12 has no double click; ours does).
                self.acts.extend(click_acts(0, Btn::Left, at, t));
                self.acts.extend(click_acts(0, Btn::Left, at, t));
                self.acts.push_back(Act::Frames(s));
            }
            Op::Down(b) => self.acts.extend([Act::Button(*b, true), Act::Frames(s)]),
            Op::Up(b) => self.acts.extend([Act::Button(*b, false), Act::Frames(s)]),
            Op::Drag(b, from, to) => {
                DRAG_PRESSES_SENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let (a, z) = (self.aim(from)?, self.aim(to)?);
                self.acts
                    .extend([Act::Move(a.0, a.1), Act::Frames(s), Act::Button(*b, true)]);
                for i in 1..=8u8 {
                    let t = f32::from(i) / 8.0;
                    self.acts.extend([
                        Act::Move(a.0 + (z.0 - a.0) * t, a.1 + (z.1 - a.1) * t),
                        Act::Frames(1),
                    ]);
                }
                self.acts
                    .extend([Act::Frames(s), Act::Button(*b, false), Act::Frames(s)]);
            }
            Op::PanTo(t) => {
                // A pan runs one sim tick per frame (`frame_tick_budget`), so its 60 s deadline
                // counts frames at one tick each, not at the run's `speed`: at speed 30 the
                // speed-sized frame bound expired after 20 frames before a long pan arrived.
                let deadline = if self.clock == Clock::Fixed && self.shell.game().is_some() {
                    Deadline::Ticks(TickWait::new(
                        self.tick(),
                        secs_to_ticks(60.0),
                        self.frame,
                        1,
                    ))
                } else {
                    Deadline::Instant(Instant::now() + Duration::from_secs_f32(60.0))
                };
                self.block = Some(Block::Pan(
                    t.clone(),
                    deadline,
                    Vec::new(),
                    PanWatch::default(),
                ));
            }
            Op::DevMenuRow(want) => {
                self.block = Some(Block::DevRow {
                    want: want.clone(),
                    presses: 0,
                });
            }
            Op::Speed(x) => {
                self.speed = *x;
                super::set_time_scale(*x);
            }
            Op::Window(w, h) => sf_render::resize_harness_window(*w, *h),
            Op::Clock(seconds) => super::set_clock(Some(*seconds)),
            Op::Sea(look, flash) => super::set_sea(*look, *flash),
            Op::Weather(kind, hold, transition) => {
                super::set_weather(Some(*kind), *hold, *transition)
            }
            Op::WeatherSim => super::set_weather_sim(true),
            Op::WindOff => {
                sf_render::wind::reset();
                self.notes.push(format!(
                    "line {}: wind off: the director's own wind (RENDER-03-18)",
                    step.line
                ));
            }
            Op::DevWeather(kind) => sf_render::devtweak::set_weather(*kind),
            Op::Environment(coupling) => {
                sf_render::orchestra::set_coupling(*coupling);
                self.notes.push(format!(
                    "line {}: environment {:?} (RENDER-03-18)",
                    step.line, coupling
                ));
            }
            Op::Classic(look) => {
                // RENDER-08: the parts that draw the original's rules, from here on.
                sf_render::classic::set_classic(*look);
                self.notes.push(format!(
                    "line {}: classic water {} / sky {} / light {} (RENDER-08)",
                    step.line, look.water, look.sky, look.light
                ));
            }
            Op::GroundTone(tone) => {
                sf_render::lighting::set_ground_tone(Some(*tone));
                self.notes
                    .push(format!("line {}: ground tone {tone:?}", step.line));
            }
            Op::Ao(on) => {
                sf_render::quality::set_ao(*on);
                self.notes.push(format!(
                    "line {}: ambient occlusion {} (visao31)",
                    step.line, *on
                ));
            }
            Op::NormalMaps(mode) => {
                sf_render::devtweak::set_normal_maps(*mode);
                self.notes.push(format!(
                    "line {}: surface relief {} (RENDER-01-83)",
                    step.line,
                    mode.name()
                ));
            }
            Op::Bloom(on) => {
                sf_render::quality::set_bloom(*on);
                self.notes
                    .push(format!("line {}: bloom {} (visao31)", step.line, *on));
            }
            Op::CutoutEdge(on, sheets) => {
                sf_render::cutout::set_smooth(*on);
                sf_render::cutout::set_smooth_sheets(*sheets);
            }
            Op::Measure(None) => self.stretch.start(),
            Op::Measure(Some(name)) => {
                let scene = self
                    .shell
                    .game()
                    .map_or_else(Default::default, |g| g.scene_size());
                let line = self.stretch.line(name, scene);
                eprintln!("{line}");
                self.notes.push(line);
                #[cfg(feature = "mem-count")]
                crate::mem_probe::mark(&format!("measure {name}"));
                // The device's own line comes from the render thread, after its next frame.
                sf_render::vram::ask_report(name);
                self.block = Some(Block::Frames(5));
            }
            Op::ClothFull => {
                sf_render::cloth::set_enabled(true);
                sf_render::cloth::set_simplify_share(Some(0.0));
                self.notes.push(format!(
                    "line {}: cloth physics on, full at every size (PERF-01-106)",
                    step.line
                ));
            }
            Op::Cloth(on) => {
                sf_render::cloth::set_enabled(*on);
                sf_render::cloth::set_simplify_share(None);
                self.notes.push(format!(
                    "line {}: cloth physics {} (RENDER-10)",
                    step.line, on
                ));
            }
            Op::Birds(on) => {
                sf_render::birds::set_enabled(*on);
                self.notes
                    .push(format!("line {}: birds {} (BIRDS-01)", step.line, on));
            }
            Op::Traces(on) => {
                sf_render::ground_marks::set_enabled(*on);
                self.notes.push(format!(
                    "line {}: ground traces {} (TRACES-01)",
                    step.line, on
                ));
            }
            Op::BuildParts(on) => {
                sf_render::collapse::set_pieces(*on);
                self.notes.push(format!(
                    "line {}: dynamic buildings {} (DESTRUCT-01-BUILDUP)",
                    step.line, on
                ));
            }
            Op::Ambient(level) => {
                sf_render::quality::set_ambient(*level);
                self.notes.push(format!(
                    "line {}: ambient particles {level:?} (RENDER-04 V-07)",
                    step.line
                ));
            }
            Op::DialogCam(on) => {
                crate::play::dialog_cam::set_countershot(*on);
                self.notes.push(format!(
                    "line {}: dialog countershot camera {} (DIALOG-01-20)",
                    step.line, on
                ));
            }
            Op::PostAa(preset) => {
                sf_render::quality::set_post_aa(*preset);
                self.notes.push(format!(
                    "line {}: post-process anti-aliasing {} (V-10)",
                    step.line,
                    preset.name()
                ));
            }
            Op::Sharpness(level) => {
                sf_render::quality::set_sharpness(*level);
                self.notes.push(format!(
                    "line {}: contrast-adaptive sharpening {} (V-10)",
                    step.line,
                    level.name()
                ));
            }
            Op::XLight(on) => {
                sf_render::quality::set_extreme_lights(*on);
                self.notes.push(format!(
                    "line {}: Lighting Extreme {}",
                    step.line,
                    if *on { "on" } else { "off" }
                ));
            }
            Op::XTune(row) => {
                let note = match row {
                    Some((name, value)) => {
                        let took = sf_render::xtune::set(name, *value).unwrap_or(f32::NAN);
                        format!("{name} = {took}")
                    }
                    None => {
                        sf_render::xtune::reset_all();
                        "every row at its default".to_string()
                    }
                };
                self.notes.push(format!("line {}: xtune {note}", step.line));
            }
            Op::HourRun(hour) => {
                // The game's own day reaches the renderer again, from `hour` on.
                sf_render::live_window::follow_game_day(true);
                crate::scenario::set_sun_run(Some(*hour));
                self.notes
                    .push(format!("line {}: hour {hour}, running", step.line));
            }
            Op::Hour(hour) => {
                sf_render::live_window::follow_game_day(false);
                crate::scenario::set_sun_run(None);
                sf_render::live_window::set_day_override(*hour);
                self.notes.push(format!(
                    "line {}: hour {}",
                    step.line,
                    hour.map(|h| h.to_string())
                        .unwrap_or_else(|| "off".to_string())
                ));
            }
            Op::Wind(degrees, speed, gustiness) => {
                // RENDER-04: the map's own wind from here on, over the weather machine's; the
                // note says what was asked.
                sf_render::wind::set_wind_override(
                    sf_render::environment::Wind {
                        direction: {
                            let angle = degrees.rem_euclid(360.0).to_radians();
                            let (sin, cos) = angle.sin_cos();
                            [cos, sin]
                        },
                        speed: *speed,
                    },
                    *gustiness,
                );
                self.notes.push(format!(
                    "line {}: wind: {} degrees at {} units/s, gustiness {} (RENDER-04)",
                    step.line, degrees, speed, gustiness
                ));
            }
            Op::WindSchedule(drift, gust) => {
                // RENDER-04 §12: a review fixture pins the map's wind schedule (the drift and
                // the gust's share) so a demo holds one state for the eye.
                sf_render::wind_schedule::set_override(Some(
                    sf_render::wind_schedule::ScheduleOverride {
                        drift: *drift,
                        gust: *gust,
                    },
                ));
                self.notes.push(format!(
                    "line {}: wind_schedule: drift {drift}, gust {gust} (RENDER-04 §12)",
                    step.line
                ));
            }
            Op::WindScheduleOff => {
                sf_render::wind_schedule::set_override(None);
                self.notes.push(format!(
                    "line {}: wind_schedule off: the map's own schedule",
                    step.line
                ));
            }
            Op::Gush(x, y, radius, strength) => {
                // RENDER-04: a blast at the cell; the play recap says where. The birth stays the
                // renderer's own stamped clock (the push starts at the next draw), because the
                // scenario's pinned clock and the sim's tick do not agree.
                sf_render::wind::gush_cell(*x, *y, *radius, *strength, None);
                self.notes.push(format!(
                    "line {}: gush: cell ({x},{y}), radius {radius}, strength {strength} (RENDER-04)",
                    step.line
                ));
                // Let the sim catch its breath before the capture, so the swell shows.
                self.block = Some(Block::Frames(s.max(3)));
            }
            Op::View(v) => {
                self.follow = None;
                super::set_view(Some(*v));
            }
            Op::ViewOff => {
                self.follow = None;
                super::set_view(None);
            }
            Op::ViewFollow(ty) => {
                self.follow = Some((*ty, None));
                self.follow_view();
            }
            Op::Wheel(n) => self.acts.extend([Act::Wheel(*n), Act::Frames(s)]),
            Op::Tap(k) => self.acts.extend([
                Act::Key(*k, true),
                Act::Frames(s),
                Act::Key(*k, false),
                Act::Frames(s),
            ]),
            Op::KeyDown(k) => self.acts.extend([Act::Key(*k, true), Act::Frames(s)]),
            Op::KeyUp(k) => self.acts.extend([Act::Key(*k, false), Act::Frames(s)]),
            Op::Hold(k, secs) => self.acts.extend([
                Act::Key(*k, true),
                Act::Seconds(*secs),
                Act::Key(*k, false),
                Act::Frames(s),
            ]),
            Op::Text(t) => {
                for c in t.chars() {
                    self.acts.extend([Act::Text(c), Act::Frames(1)]);
                }
            }
            Op::Capture(name) => {
                let path = match &self.scenario.settings.frame_dir {
                    // A frame sequence for a recording (H15): a fixed-width number so ffmpeg's
                    // `%05d` pattern reads them in order.
                    Some(dir) => dir.join(format!("{:05}.png", self.captures.len() + 1)),
                    None => self
                        .out
                        .join(format!("{:02}_{name}.png", self.captures.len() + 1)),
                };
                // upscale-r41: how many upscaled copies the loader has drawn so far (the proof
                // that the HD switch changed the textures a capture shows).
                self.notes.push(format!(
                    "line {}: capture {name}: hd copies loaded so far {}",
                    step.line,
                    sf_render::curated::hd_loads()
                ));
                self.capture_path = Some(path);
                self.capture_since = Some(Instant::now());
                self.block = Some(Block::Capture);
            }
            Op::Expect(cond) => {
                let path = self.subst(&cond.path);
                // `%NAME` as the path reads the value a `keep` remembered, so two kept
                // filtered snapshots compare (`expect %AFTER == %BEFORE`).
                let have = match path.strip_prefix('%').and_then(|name| self.kept.get(name)) {
                    Some(kept) => Some(kept.clone()),
                    None => probe::read(self.shell, &path, self.frame, self.viewport),
                };
                if !probe::holds(have.as_ref(), &self.with_value(cond)) {
                    self.expect_failures += 1;
                    self.step_failed = Some(format!(
                        "expected {} {:?} {}, got {}",
                        path,
                        cond.cmp,
                        cond.value,
                        have.map_or("nothing (no such value)".to_string(), |v| v.to_string())
                    ));
                }
            }
            Op::Setup(setup) => {
                // The cheat ledger (PLAYTEST-008): a fixture is a state change no click made.
                let kind = crate::ledger::setup_kind(&format!("{setup:?}"));
                crate::ledger::set_tick(self.tick());
                if crate::ledger::is_assist(&kind) {
                    crate::ledger::cheat_assist(&kind);
                } else {
                    crate::ledger::cheat_setup(&kind);
                }
                let note = probe::apply_setup(self.shell, setup, &self.vars, self.viewport)?;
                self.notes
                    .push(format!("line {}: setup: {note}", step.line));
                if matches!(setup, Setup::Peace) {
                    self.peace = true;
                }
                if matches!(setup, Setup::Alone) {
                    self.alone = true;
                }
                if matches!(
                    setup,
                    Setup::HeroBeside(..)
                        | Setup::HeroAt(..)
                        | Setup::Teleport(..)
                        | Setup::HeroSide(..)
                ) {
                    // Let the sim and the camera catch up with the move.
                    self.block = Some(Block::Frames(10));
                }
            }
            Op::Note(text) => self.notes.push(format!("line {}: {text}", step.line)),
            Op::Let(name, target) => {
                let slot = match self.shell.game() {
                    Some(game) => probe::figure_of(game, target, &self.vars)?,
                    None => return Err("no game is running".into()),
                };
                self.notes
                    .push(format!("line {}: ${name} = figure {slot}", step.line));
                self.vars.insert(name.clone(), slot);
            }
            Op::Print(path) => {
                let path = &self.subst(path);
                let have = probe::read(self.shell, path, self.frame, self.viewport);
                let text = format!(
                    "line {}: {path} = {}",
                    step.line,
                    have.map_or("(nothing)".to_string(), |v| v.to_string())
                );
                eprintln!("scenario: {text}");
                self.notes.push(text);
            }
            Op::Keep(name, path) => {
                let path = self.subst(path);
                let have = probe::read(self.shell, &path, self.frame, self.viewport)
                    .ok_or_else(|| format!("keep {name}: {path} reads nothing"))?;
                self.notes
                    .push(format!("line {}: %{name} = {path} = {have}", step.line));
                self.kept.insert(name.clone(), have);
            }
            Op::KeepExcept(name, path, except) => {
                let path = self.subst(path);
                let have = probe::read(self.shell, &path, self.frame, self.viewport)
                    .ok_or_else(|| format!("keep {name}: {path} reads nothing"))?;
                let have = without_prefixes(have, except);
                self.notes
                    .push(format!("line {}: %{name} = {path} = {have}", step.line));
                self.kept.insert(name.clone(), have);
            }
            Op::Watch { ticks, paths } => {
                let paths: Vec<String> = paths.iter().map(|p| self.subst(p)).collect();
                self.watch_paths = paths;
                self.block = Some(Block::Watch(*ticks));
            }
            Op::HandOver if super::handover_ends_the_run() => {
                self.notes.push(format!(
                    "line {}: handover: OPENFORCE_HANDOVER=end, the run ends here",
                    step.line
                ));
            }
            Op::HandOver => self.hand_over(step.line),
            Op::Quicksave => {
                let path = self
                    .shell
                    .quicksave()
                    .map_err(|e| format!("quicksave failed: {e}"))?;
                let bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
                if bytes == 0 {
                    return Err(format!("quicksave wrote no bytes to {}", path.display()));
                }
                self.notes.push(format!(
                    "line {}: quicksave: {} ({bytes} bytes)",
                    step.line,
                    path.display()
                ));
            }
            Op::Load(name) => {
                let path = self
                    .shell
                    .load_named_save(name)
                    .map_err(|e| format!("load {name}: {e}"))?;
                self.notes.push(format!(
                    "line {}: load: {} (the run continues from it)",
                    step.line,
                    path.display()
                ));
                // The load list's own path: an in-game load swaps the world within the call;
                // from no game it starts the loading screen. Give the window frames to show it.
                self.block = Some(Block::Frames(10));
            }
            Op::SetMap(path) => {
                // `set map PATH` mid-run (RENDER-09's review: a snow map, then a lava map, in
                // one take). The shell leaves the game and starts the new map as its own run. The
                // step does **not** wait for the new world: it blocks ten frames so the window can
                // show its screen, and a scenario that needs the world names it (`wait map.stem`
                // or `wait phase InGame`) - the load itself takes seconds of wall time and may
                // still be uploading when this step returns.
                let path = PathBuf::from(&self.subst(path));
                self.shell.start_map(&path);
                self.notes.push(format!(
                    "line {}: set map {}: the run starts the map",
                    step.line,
                    path.display()
                ));
                self.block = Some(Block::Frames(10));
                self.finish_step();
                return Ok(());
            }
        }
        Ok(())
    }

    /// `handover` (`docs/TESTING.md`): the script's part is over. Input comes from the operating
    /// system through winit, the clock is the wall clock, and nothing more is checked or
    /// recorded; the run ends when the window closes or the player quits.
    fn hand_over(&mut self, line: usize) {
        self.release_all();
        self.notes.push(format!(
            "line {line}: handover: the player drives from tick {}",
            self.tick()
        ));
        self.mode = InputMode::Os;
        self.clock = Clock::Real;
        self.speed = 1.0;
        self.handed_over = true;
        super::release_to_player();
        // The verdict of the scripted part: it is what the run reports when the window closes.
        self.finished = Some(self.verdict());
        eprintln!("scenario: handover: the window is yours; close it or quit to end the run");
    }

    /// Whether the scripted steps passed.
    fn verdict(&self) -> Result<(), String> {
        if self.expect_failures == 0 {
            Ok(())
        } else {
            Err(format!("{} expectation(s) failed", self.expect_failures))
        }
    }

    /// The condition with a value written `@path` replaced by what that path reads now
    /// (`expect hero.mana < hero.mana_max` is `expect hero.mana < @hero.mana_max`).
    fn with_value(&self, cond: &Cond) -> Cond {
        let mut c = cond.clone();
        // `%NAME`: the value a `keep NAME <path>` remembered (portalfx20).
        if let Some(kept) = cond
            .value
            .as_str()
            .and_then(|s| s.strip_prefix('%'))
            .and_then(|name| self.kept.get(name))
        {
            c.value = kept.clone();
            return c;
        }
        if let Some(path) = cond.value.as_str().and_then(|s| s.strip_prefix('@')) {
            let path = self.subst(path);
            if let Some(v) = probe::read(self.shell, &path, self.frame, self.viewport) {
                c.value = v;
            }
        }
        c
    }

    /// A path with its `$name` parts replaced by the slots `let` stored.
    fn subst(&self, path: &str) -> String {
        let mut out = path.to_string();
        for (name, slot) in &self.vars {
            out = out.replace(&format!("${name}"), &slot.to_string());
        }
        out
    }

    /// The scenario just ended and a warm batch follows: the next scenario's result.
    fn warm_report(&mut self, verdict: Result<(), String>) -> Option<(String, WarmReport)> {
        let (name, known) = (
            self.scenario.name.clone(),
            self.scenario.settings.known_failure.clone(),
        );
        let steps = self
            .log
            .iter()
            .map(|l| {
                json!({
                    "n": l.n, "line": l.line, "step": l.text, "ok": l.ok, "detail": l.detail,
                    "frame": l.frame, "tick": l.tick, "ms": l.ms
                })
            })
            .collect();
        Some((
            name.clone(),
            WarmReport {
                name,
                verdict,
                known,
                steps,
                notes: self.notes.clone(),
                captures: self.captures.clone(),
                out: self.out.clone(),
                steps_total: self.scenario.steps.len(),
                seconds: self.started.elapsed().as_secs_f32(),
            },
        ))
    }

    /// Print the results of the warm scenarios this process played, as the cold runner prints
    /// its own, and the batch's summary line. `None` for an ordinary one-scenario run.
    pub fn warm_summary(&self) -> Option<String> {
        let warm = self.warm.as_ref()?;
        let mut lines: Vec<String> = Vec::new();
        let mut passed = 0usize;
        let mut failed: Vec<String> = Vec::new();
        for report in &warm.reports {
            match (&report.verdict, &report.known) {
                (Ok(()), None) => {
                    passed += 1;
                    lines.push(format!("scenario {}: PASS (warm)", report.name));
                }
                (Ok(()), Some(k)) => lines.push(format!(
                    "scenario {}: FIXED: it passes but is marked known_failure ({k}); drop the mark",
                    report.name
                )),
                (Err(why), Some(k)) => lines.push(format!(
                    "scenario {}: KNOWN FAILURE ({k}): {why} (warm)",
                    report.name
                )),
                (Err(why), None) => {
                    failed.push(report.name.clone());
                    lines.push(format!("scenario {}: FAIL: {why} (warm)", report.name));
                }
            }
        }
        lines.push(format!(
            "[warm] {} scenario(s) in one process: {passed} passed{}",
            warm.reports.len(),
            if failed.is_empty() {
                String::new()
            } else {
                format!(", {} failed", failed.len())
            }
        ));
        if !failed.is_empty() {
            lines.push(format!("[warm] FAIL {}", failed.join(", ")));
        }
        Some(lines.join("\n"))
    }

    fn fail(&mut self, why: String) {
        if self.remote.is_some() {
            return self.remote_fail(why);
        }
        if self.finished.is_some() {
            return;
        }
        if let Some((step, started, n)) = self.current.take() {
            self.log.push(Logged {
                n,
                line: step.line,
                text: step.text,
                ok: false,
                detail: why.clone(),
                frame: self.frame,
                tick: self.shell.game().map(|g| g.tick()),
                ms: started.elapsed().as_millis(),
            });
        }
        eprintln!("scenario: FAILED: {why}");
        self.acts.clear();
        self.block = None;
        self.release_all();
        self.finished = Some(Err(why));
        self.close_with("failure.png");
    }

    /// The run is over: take one last picture, then leave.
    fn close_with(&mut self, name: &str) {
        self.closing = Some(self.out.join(name));
        self.closing_since = Some(Instant::now());
        self.capture_path = self.closing.clone();
        self.block = Some(Block::Capture);
    }

    /// Let go of anything a failed run left held.
    fn release_all(&mut self) {
        for b in [Btn::Left, Btn::Right, Btn::Middle] {
            let _ = self.emit(&Act::Button(b, false));
        }
    }

    fn finish_step(&mut self) {
        let Some((step, started, n)) = self.current.take() else {
            return;
        };
        let failure = self.step_failed.take();
        if let Some(remote) = self.remote.as_mut() {
            match &failure {
                Some(why) => remote.rec.failed(step.line, &step.text, why),
                None => remote.rec.passed(step.line, &step.text),
            }
        }
        self.log.push(Logged {
            n,
            line: step.line,
            text: step.text,
            ok: failure.is_none(),
            detail: failure.clone().unwrap_or_default(),
            frame: self.frame,
            tick: self.shell.game().map(|g| g.tick()),
            ms: started.elapsed().as_millis(),
        });
        // A failed step ends its request, not the session.
        if let Some(why) = failure.filter(|_| self.remote.is_some()) {
            self.remote_abort(&why);
        }
    }

    // ----- the live session (`openforce run --serve`) ----------------------------------------

    /// A reply with the fixed fields filled from the game's present state.
    fn reply(&self, id: &Value, ok: bool, detail: &str, started: Instant, extra: Value) {
        if let Some(remote) = &self.remote {
            remote.serve.reply(&remote::envelope(
                id,
                ok,
                detail,
                self.tick(),
                self.frame,
                started.elapsed().as_millis(),
                extra,
            ));
        }
    }

    /// The results of the steps a request ran: the log entries since `first`.
    fn results_since(&self, first: usize) -> Vec<Value> {
        self.log
            .iter()
            .skip(first)
            .map(|l| json!({"step": l.text, "ok": l.ok, "detail": l.detail, "tick": l.tick, "ms": l.ms as u64}))
            .collect()
    }

    /// The pictures taken since `first`, as absolute paths.
    fn captures_since(&self, first: usize) -> Vec<String> {
        self.captures
            .iter()
            .skip(first)
            .map(|p| std::path::absolute(p).map_or_else(|_| p.clone(), |a| a.display().to_string()))
            .collect()
    }

    /// A failed step in a live session: the step is logged, the request is answered with the
    /// failure and the rest of its steps are dropped; the session goes on.
    fn remote_fail(&mut self, why: String) {
        if let Some((step, started, n)) = self.current.take() {
            if let Some(remote) = self.remote.as_mut() {
                remote.rec.failed(step.line, &step.text, &why);
            }
            self.log.push(Logged {
                n,
                line: step.line,
                text: step.text,
                ok: false,
                detail: why.clone(),
                frame: self.frame,
                tick: self.shell.game().map(|g| g.tick()),
                ms: started.elapsed().as_millis(),
            });
        }
        eprintln!("scenario: step failed: {why}");
        self.remote_abort(&why);
    }

    /// Stop what a failed request had in flight and answer it.
    fn remote_abort(&mut self, why: &str) {
        self.acts.clear();
        self.block = None;
        self.capture_path = None;
        self.capture_since = None;
        self.release_all();
        let Some(pending) = self.remote.as_mut().and_then(|r| r.pending.take()) else {
            return;
        };
        self.next = self.next.max(pending.end);
        let results = self.results_since(pending.first_log);
        let ran = results.len();
        self.reply(
            &pending.id,
            false,
            &format!("step {ran} failed: {why}"),
            pending.started,
            json!({"failed_at": ran, "results": results,
                   "captures": self.captures_since(pending.first_capture)}),
        );
    }

    /// The pending request's steps all ran: answer it.
    fn remote_complete(&mut self, pending: Pending) {
        let results = self.results_since(pending.first_log);
        let captures = self.captures_since(pending.first_capture);
        // The window says a picture is taken before its file is complete (the PNG is encoded and
        // written behind the call): a reader that opens the path at once must find the whole
        // file, so the reply waits for its size to hold still.
        for path in &captures {
            wait_file_settled(Path::new(path));
        }
        let mut extra = json!({"results": results, "captures": captures});
        if pending.capture {
            if let Some(map) = extra.as_object_mut() {
                map.insert(
                    "png".into(),
                    captures.last().map_or(Value::Null, |p| json!(p)),
                );
            }
        }
        self.reply(
            &pending.id,
            true,
            &format!("{} step(s) ok", results.len()),
            pending.started,
            extra,
        );
    }

    /// Queue the steps of a request; an unparsable line refuses the whole request before anything
    /// runs. Returns whether steps were queued.
    fn remote_queue(&mut self, id: Value, lines: &[String], capture: bool) -> bool {
        let started = Instant::now();
        let Some(mut line_no) = self.remote.as_ref().map(|r| r.next_line) else {
            return false;
        };
        let mut steps = Vec::new();
        for (i, text) in lines.iter().enumerate() {
            line_no += 1;
            match parse_session_line(line_no, text) {
                Ok(parsed) => steps.extend(parsed),
                Err(why) => {
                    self.reply(
                        &id,
                        false,
                        &format!("line {} of the request: {why}; nothing ran", i + 1),
                        started,
                        json!({}),
                    );
                    return false;
                }
            }
        }
        if let Some(remote) = self.remote.as_mut() {
            remote.next_line = line_no;
        }
        if steps.is_empty() {
            self.reply(&id, true, "0 step(s) ok", started, json!({"results": []}));
            return false;
        }
        let end = self.scenario.steps.len() + steps.len();
        self.scenario.steps.extend(steps);
        let first_log = self.log.len();
        let first_capture = self.captures.len();
        if let Some(remote) = self.remote.as_mut() {
            remote.pending = Some(Pending {
                id,
                end,
                first_log,
                first_capture,
                started,
                capture,
            });
        }
        true
    }

    /// The script has run out of steps in a live session: answer the finished request, or take
    /// the next one. Returns whether steps were queued (the caller keeps going).
    fn remote_idle(&mut self) -> bool {
        if let Some(pending) = self.remote.as_mut().and_then(|r| r.pending.take()) {
            self.remote_complete(pending);
            return false;
        }
        let Some(request) = self.remote.as_ref().and_then(|r| r.serve.try_next()) else {
            return false;
        };
        let started = Instant::now();
        let id = request.id;
        match request.op {
            remote::Op::Hello(_) => self.reply(
                &id,
                false,
                "hello is only accepted before the game boots",
                started,
                json!({}),
            ),
            remote::Op::Step(line) => return self.remote_queue(id, &[line], false),
            remote::Op::Steps(lines) => return self.remote_queue(id, &lines, false),
            remote::Op::Capture(name) => {
                let name = crate::rundir::safe_component(&name);
                return self.remote_queue(id, &[format!("capture {name}")], true);
            }
            remote::Op::Read(paths) => {
                let mut values = serde_json::Map::new();
                let mut cache = None;
                let mut missing = Vec::new();
                for path in &paths {
                    let key = self.subst(path);
                    match probe::read_in(self.shell, &key, self.frame, self.viewport, &mut cache) {
                        Some(v) => {
                            values.insert(path.clone(), v);
                        }
                        None => {
                            values.insert(path.clone(), Value::Null);
                            missing.push(path.clone());
                        }
                    }
                }
                let detail = if missing.is_empty() {
                    format!("{} path(s)", paths.len())
                } else {
                    format!("no value at: {}", missing.join(", "))
                };
                self.reply(
                    &id,
                    true,
                    &detail,
                    started,
                    json!({"values": values, "missing": missing}),
                );
            }
            remote::Op::Snapshot => {
                let tree = probe::snapshot(self.shell, self.frame, self.viewport);
                self.reply(&id, true, "snapshot", started, json!({"snapshot": tree}));
            }
            remote::Op::Report => {
                let report = self.session_report();
                self.reply(&id, true, "report", started, report);
            }
            remote::Op::Quit => {
                let report = self.session_report();
                self.reply(&id, true, "bye", started, report);
                self.finished = Some(Ok(()));
                if let Some(remote) = self.remote.as_mut() {
                    remote.quit = true;
                }
            }
        }
        false
    }

    /// The live session's report: the log so far, the replay's path and (as the ledgers land) the
    /// error and cheat ledgers. Writes the replay `.scn` into the run dir.
    fn session_report(&mut self) -> Value {
        let replay = self.write_replay();
        let log = self.log_doc("", self.frame);
        json!({
            "log": log,
            "errors": crate::ledger::errors_json(self.shell.game().and_then(|g| g.script())),
            "cheats": crate::ledger::cheats_json(),
            "replay": replay.map_or(Value::Null, |p| json!(p)),
            "run_dir": std::path::absolute(&self.out)
                .map_or_else(|_| self.out.display().to_string(), |p| p.display().to_string()),
        })
    }

    /// The record of a run that ends outside the normal close (a device loss, a window that
    /// went away): the reason as a note, then `session.scn` and `log.json`, each line on stderr.
    pub(super) fn write_exit_trace(&mut self, why: &str) {
        let note = format!(
            "the run ends at frame {} (tick {}): {why}",
            self.frame,
            self.tick()
        );
        eprintln!("scenario: {note}");
        self.notes.push(note);
        let _ = self.write_replay();
        match self.write_log("(run ended early)", self.frame) {
            Ok(path) => eprintln!("scenario: log written to {}", path.display()),
            Err(e) => eprintln!("scenario: log not written: {e}"),
        }
    }

    /// Write the recorded steps as `session.scn` in the run dir; the absolute path.
    fn write_replay(&self) -> Option<String> {
        let remote = self.remote.as_ref()?;
        let path = self.out.join("session.scn");
        std::fs::create_dir_all(&self.out).ok()?;
        std::fs::write(&path, remote.rec.scn()).ok()?;
        std::path::absolute(&path)
            .ok()
            .map(|p| p.display().to_string())
    }

    /// Whether a live session has nothing in flight: the sim holds still until the next request.
    fn remote_is_idle(&self) -> bool {
        self.remote.as_ref().is_some_and(|r| r.pending.is_none())
            && self.block.is_none()
            && self.acts.is_empty()
            && self.current.is_none()
    }

    /// Run the script as far as the next wait.
    fn advance(&mut self) {
        if self.handed_over {
            return;
        }
        if self.os.is_none() && self.mode == InputMode::Os && self.viewport.0 > 0 {
            match Os::attach() {
                Ok(os) => self.os = Some(os),
                Err(e) => return self.fail(format!("os input: {e}")),
            }
        }
        if self.mode == InputMode::Os && !self.os_checked && self.frame > 30 {
            if let Some(os) = self.os.as_ref() {
                self.os_checked = true;
                match os.client_size() {
                    Ok(size) if size == self.viewport => {}
                    Ok(size) => {
                        return self.fail(format!(
                            "os input: the window's client area is {}x{} but the surface is {}x{}: pointer positions would be off (a DPI scale?)",
                            size.0, size.1, self.viewport.0, self.viewport.1
                        ));
                    }
                    Err(e) => return self.fail(format!("os input: {e}")),
                }
            }
        }
        if !self.focus_sent && self.mode == InputMode::Inject {
            self.focus_sent = true;
            self.shell.event(LiveEvent::Focus(true), self.viewport);
        }
        if self.peace && self.shell.game().is_some() {
            // `setup peace`: a figure the player gained since the last frame (a worker out of the
            // monument's queue) is left alone too.
            let _ = probe::keep_peace(self.shell);
        }
        if self.alone && self.shell.game().is_some() {
            let _ = probe::keep_alone(self.shell);
        }
        if self.finished.is_none()
            && self.remote.is_none()
            && self.started.elapsed().as_secs_f32() > self.scenario.settings.timeout_s
        {
            return self.fail(format!(
                "the scenario's {} s time limit passed",
                self.scenario.settings.timeout_s
            ));
        }
        // A warm reset's game is put on the GPU before its first step, exactly as a cold run's
        // loading screen holds its scenario: the upload's frames advance no step.
        if self.waiting_for_scene() {
            return;
        }
        for _ in 0..10_000 {
            if self.closing.is_some() {
                // Only the closing capture is left. A warm batch's middle scenario takes its
                // picture and hands over to the next one, which starts from a rebuilt game, and
                // this frame goes on to its first step.
                if self.capture_path.is_none() && self.warm.is_some() {
                    let verdict = self.verdict();
                    self.closing = None;
                    self.closing_since = None;
                    self.block = None;
                    if !self.warm_advance(verdict) {
                        return;
                    }
                    continue;
                }
                return;
            }
            match self.block.take() {
                Some(Block::Frames(n)) if n > 0 => {
                    self.block = Some(Block::Frames(n - 1));
                    return;
                }
                Some(Block::Frames(_)) => {}
                Some(Block::Until(t)) => {
                    if Instant::now() < t {
                        self.block = Some(Block::Until(t));
                        return;
                    }
                }
                Some(Block::Watch(left)) if left > 0 => {
                    let tick = self.tick();
                    // One probe tree per sample for all watched paths: each path used to build
                    // the whole snapshot again (six per tick in avatarjump20, where the watch
                    // steps were 170 of the run's 186 s - flaky29/avatarjump-scn).
                    let mut tree = None;
                    let mut text = format!("watch t{tick}:");
                    for path in &self.watch_paths {
                        let have =
                            probe::read_in(self.shell, path, self.frame, self.viewport, &mut tree);
                        text.push_str(&format!(
                            " {path}={}",
                            have.map_or("(nothing)".to_string(), |v| v.to_string())
                        ));
                    }
                    eprintln!("scenario: {text}");
                    self.notes.push(text);
                    self.block = Some(Block::Watch(left - 1));
                    return;
                }
                Some(Block::Watch(_)) => {}
                Some(Block::Ticks(w)) => {
                    if !w.done(self.tick(), self.frame) {
                        self.block = Some(Block::Ticks(w));
                        return;
                    }
                }
                Some(Block::Cond(cond, deadline, abort)) => {
                    let path = self.subst(&cond.path);
                    let have = probe::read(self.shell, &path, self.frame, self.viewport);
                    if !probe::holds(have.as_ref(), &self.with_value(&cond)) {
                        // `unless`: a wait that would hide a dead peer (the host's post-load
                        // tick wait while the joiner has exited) ends here, naming both.
                        if let Some(abort) = &abort {
                            let abort_path = self.subst(&abort.path);
                            let seen =
                                probe::read(self.shell, &abort_path, self.frame, self.viewport);
                            if seen
                                .as_ref()
                                .is_some_and(|v| probe::holds(Some(v), &self.with_value(abort)))
                            {
                                return self.fail(format!(
                                    "stopped waiting for {} {:?} {}: {} {:?} {} is {}",
                                    path,
                                    cond.cmp,
                                    cond.value,
                                    abort_path,
                                    abort.cmp,
                                    abort.value,
                                    seen.map_or("none".to_string(), |v| v.to_string())
                                ));
                            }
                        }
                        if deadline.reached(self.tick(), self.frame) {
                            return self.fail(format!(
                                "waited for {} {:?} {}, last value {}",
                                path,
                                cond.cmp,
                                cond.value,
                                have.map_or("none".to_string(), |v| v.to_string())
                            ));
                        }
                        self.block = Some(Block::Cond(cond, deadline, abort));
                        return;
                    }
                }
                Some(Block::Capture) => {
                    self.block = Some(Block::Capture);
                    return;
                }
                Some(Block::DevRow { want, presses }) => {
                    // `devmenu row TEXT`: Down until the panel's own row label carries the text.
                    // The label is read from the probe (not from a count), so a row inserted
                    // above the wanted one cannot move the selection somewhere else.
                    let mut tree = None;
                    let open = probe::read_in(
                        self.shell,
                        "devmenu.open",
                        self.frame,
                        self.viewport,
                        &mut tree,
                    )
                    .and_then(|v| v.as_bool());
                    if open != Some(true) {
                        return self.fail(format!(
                            "devmenu row {want:?}: the panel is {}",
                            if open.is_none() {
                                "not readable (is the game running?)"
                            } else {
                                "closed"
                            }
                        ));
                    }
                    let label = probe::read_in(
                        self.shell,
                        "devmenu.row",
                        self.frame,
                        self.viewport,
                        &mut tree,
                    )
                    .and_then(|v| v.as_str().map(str::to_string));
                    match devmenu_row_step(label.as_deref(), &want, presses) {
                        DevRowStep::Done => {}
                        DevRowStep::Press => {
                            let _ = self.emit(&Act::Key(LiveKey::Down, true));
                            let _ = self.emit(&Act::Key(LiveKey::Down, false));
                            self.block = Some(Block::DevRow {
                                want,
                                presses: presses + 1,
                            });
                            return;
                        }
                        DevRowStep::Failed(message) => return self.fail(message),
                    }
                }
                Some(Block::Pan(target, deadline, mut held, mut watch)) => {
                    let (w, h) = (self.viewport.0 as f32, self.viewport.1 as f32);
                    let want: Vec<LiveKey> =
                        match probe::locate(self.shell, &target, self.viewport, &self.vars) {
                            Ok(at) => {
                                let (dx, dy) = (at.0 - w / 2.0, at.1 - h * 0.4);
                                let mut want = Vec::new();
                                if dx > w * 0.15 {
                                    want.push(LiveKey::Right);
                                } else if dx < -w * 0.15 {
                                    want.push(LiveKey::Left);
                                }
                                if dy > h * 0.15 {
                                    want.push(LiveKey::Down);
                                } else if dy < -h * 0.15 {
                                    want.push(LiveKey::Up);
                                }
                                want
                            }
                            Err(e) => {
                                // A world target **behind the eye** has no pixel (`project`
                                // answers `None` there), and a scenario scrolls to a figure or a
                                // cell far off the view (buildq20's plain worker on the owner's
                                // save stands behind the save's camera). The direction comes from
                                // the target's own map cell and the view's rows: screen-right is
                                // the camera's right row, and a target further along the forward
                                // row is *above* the middle (so Up), one behind it below (Down).
                                // Within two cells the ordinary projection answers again and the
                                // loop settles on the screen rule.
                                let Some(cell) = probe::target_cell(
                                    self.shell,
                                    &target,
                                    &self.vars,
                                    self.viewport,
                                ) else {
                                    return self.fail(format!("pan_to: {e}"));
                                };
                                let Some(game) = self.shell.game() else {
                                    return self.fail(format!("pan_to: {e}"));
                                };
                                let (cx, cy) = game.camera_cell();
                                let (wx, wy) =
                                    (f32::from(cell.x) - cx as f32, f32::from(cell.y) - cy as f32);
                                let (sin, cos) = game.camera_yaw().sin_cos();
                                let right = wx * cos + wy * sin;
                                let away = -wx * sin + wy * cos;
                                let mut want = Vec::new();
                                if right > 2.0 {
                                    want.push(LiveKey::Right);
                                } else if right < -2.0 {
                                    want.push(LiveKey::Left);
                                }
                                if away < -2.0 {
                                    want.push(LiveKey::Down);
                                } else if away > 2.0 {
                                    want.push(LiveKey::Up);
                                }
                                want
                            }
                        };
                    for k in held.iter().filter(|k| !want.contains(k)) {
                        let _ = self.emit(&Act::Key(*k, false));
                    }
                    for k in want.iter().filter(|k| !held.contains(k)) {
                        let _ = self.emit(&Act::Key(*k, true));
                    }
                    held = want;
                    if held.is_empty() {
                        // In the middle: settled.
                    } else {
                        let stalled = self
                            .shell
                            .game()
                            .is_some_and(|g| watch.stalled(g.camera_cell()));
                        if stalled || deadline.reached(self.tick(), self.frame) {
                            for k in &held {
                                let _ = self.emit(&Act::Key(*k, false));
                            }
                            let why = if stalled {
                                "pan_to: the view stopped moving (the map's edge?) before it reached the target"
                            } else {
                                "pan_to: the view never reached the target"
                            };
                            return self.fail(why.into());
                        }
                        self.block = Some(Block::Pan(target, deadline, held, watch));
                        return;
                    }
                }
                None => {}
            }
            if let Some(act) = self.acts.pop_front() {
                match act {
                    Act::Frames(n) => self.block = Some(Block::Frames(n)),
                    Act::Seconds(t) => self.block = Some(self.wait_block(t)),
                    other => {
                        let other = match other {
                            Act::Aim(target) => match self.aim(&target) {
                                Ok((x, y)) => Act::Move(x, y),
                                Err(e) => return self.fail(e),
                            },
                            act => act,
                        };
                        if let Err(e) = self.emit(&other) {
                            return self.fail(e);
                        }
                    }
                }
                continue;
            }
            if self.block.is_none() && self.current.is_some() {
                self.finish_step();
            }
            let Some(step) = self.scenario.steps.get(self.next).cloned() else {
                if self.remote.is_some() {
                    // A live session: answer what ran, or take the next request.
                    if self.remote_idle() {
                        continue;
                    }
                    return;
                }
                // The script is done.
                if self.warm_next() {
                    continue;
                }
                self.finished = Some(self.verdict());
                self.close_with("final.png");
                return;
            };
            self.next += 1;
            self.current = Some((step.clone(), Instant::now(), self.next));
            if let Err(e) = self.begin(&step) {
                return self.fail(format!("line {}: `{}`: {e}", step.line, step.text));
            }
            if self.block.is_none() && self.acts.is_empty() {
                self.finish_step();
            }
            if self.handed_over {
                return;
            }
        }
    }
}

impl sf_render::VeilSource for Driver<'_> {
    fn fog_veil(&mut self) -> sf_render::fogveil::VeilState {
        sf_render::VeilSource::fog_veil(self.shell)
    }
}

impl LiveApp for Driver<'_> {
    fn event(&mut self, event: LiveEvent, viewport: (u32, u32)) {
        // In OS mode this is the road the OS input came in on; in inject mode a stray real
        // event (the player touching the window) is dropped so it cannot disturb the script.
        if self.mode == InputMode::Os {
            self.shell.event(event, viewport);
        }
    }

    fn frame(&mut self, viewport: (u32, u32)) -> LiveFrame {
        if self.viewport != viewport && self.viewport.0 > 0 {
            let note = format!(
                "frame {}: the window changed from {}x{} to {}x{}",
                self.frame, self.viewport.0, self.viewport.1, viewport.0, viewport.1
            );
            eprintln!("scenario: {note}");
            self.notes.push(note);
        }
        self.viewport = viewport;
        self.frame += 1;
        self.stretch.frame();
        // A scenario capture the window never reads back (no frame reached the surface) fails
        // with its cause, instead of holding the run to its whole time limit (r42: 855 s).
        if self.closing.is_none()
            && self.finished.is_none()
            && self
                .capture_since
                .is_some_and(|t| t.elapsed() > CAPTURE_PATIENCE)
        {
            let which = self
                .capture_path
                .as_ref()
                .map_or_else(String::new, |p| p.display().to_string());
            self.fail(format!(
                "capture {which}: no frame was read back within {} s ({} frames drawn since; the window's surface gave no picture)",
                CAPTURE_PATIENCE.as_secs(),
                self.frame
            ));
        }
        crate::ledger::set_tick(self.tick());
        if self.remote.is_some() && self.frame.is_multiple_of(30) {
            // A live session folds the script host's tallies and the missing texts into the
            // ledger as it goes, so `errors.jsonl` is written while the fault is fresh.
            if let Some(api) = self.shell.game().and_then(|g| g.script()) {
                crate::ledger::sync_script(api);
            }
            crate::ledger::sync_text();
        }
        if self.closing.is_none() || self.warm.is_some() {
            // A warm batch keeps stepping through a middle scenario's closing capture: the
            // next scenario starts from there (`advance`'s closing branch).
            self.fast_forward_cutscene_wait();
            self.advance();
        } else if self
            .closing_since
            .is_some_and(|t| t.elapsed() > Duration::from_secs(15))
        {
            // The picture never came (no surface to read back): leave without it.
            self.notes.push("the closing capture timed out".into());
            self.block = None;
        }
        // The fixed clock (`docs/TESTING.md`): this frame is worth a stated number of ticks.
        sf_render::set_frame_tick_budget(self.frame_tick_budget());
        // A live session between requests: the sim holds still (so what the player reads is what
        // the next step starts from) and the idle frames do not spin the GPU. A step in flight
        // runs exactly as in a scenario.
        if self.remote.is_some() {
            let idle = self.remote_is_idle();
            super::set_remote_idle(idle);
            if idle {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        if !self.handed_over {
            self.follow_view();
        }
        // A capture is pending: the HUD's bust pictures are built by a worker, so wait for the
        // step's own picture before the frame is painted (r47: the live path does not wait, and
        // two runs of one script could catch different steps).
        if self.capture_path.is_some() {
            self.shell.settle_capture();
        }
        // A device loss ends the process inside the shell's frame (it saves, then exits), so the
        // run's own record is written before it (ROBUST-01-10).
        if let Some(code) = crate::crash::device_loss_waiting() {
            self.write_exit_trace(&format!("GPU device error, exit code {code}"));
        }
        let frame = self.shell.frame(viewport);
        if self.finished.is_none() && self.shell.wants_exit() {
            // The window is about to close before the script ended: say where it happened, so a
            // lost run is diagnosable instead of reading as a mysterious early end.
            let note = format!(
                "the app asked to close at frame {} (tick {}, phase {:?}) before the scenario ended",
                self.frame,
                self.tick(),
                self.shell.phase()
            );
            eprintln!("scenario: {note}");
            self.notes.push(note);
        }
        frame
    }

    fn wants_exit(&self) -> bool {
        // The closing capture done: leave. The shell asking to exit early ends the run too.
        let closed = self.finished.is_some() && self.closing.is_some() && self.block.is_none();
        // A warm batch with scenarios still queued does not end the window at the scenario's
        // closing capture: the next scenario starts from the reset in the same window.
        let more = self
            .warm
            .as_ref()
            .is_some_and(|w| !w.closing && !w.queue.is_empty());
        (closed && !more) || self.shell.wants_exit() || self.remote.as_ref().is_some_and(|r| r.quit)
    }

    fn take_scene(&mut self) -> Option<sf_render::Scene> {
        let mut scene = self.shell.take_scene();
        // A warm reset's scene hand-over is a cold one: the renderer must not carry the previous
        // scenario's fade, sun or wind into the new game (`Scene::cold_reset`). The reset's own
        // game has no pending scene of its own (it starts in game), so the first scene after the
        // reset began is the one.
        if self.warm_reset_armed {
            if let Some(scene) = scene.as_mut() {
                if !scene.cold_reset {
                    scene.cold_reset = true;
                    self.warm_reset_armed = false;
                }
            }
        }
        scene
    }

    fn scene_extended(&mut self, extended: bool) {
        LiveApp::scene_extended(self.shell, extended);
    }

    fn scene_rejected(&mut self) {
        LiveApp::scene_rejected(self.shell);
    }

    fn scene_uploaded(&mut self, textures: usize) {
        LiveApp::scene_uploaded(self.shell, textures);
    }

    fn texture_art(&mut self) -> Option<sf_render::Art> {
        LiveApp::texture_art(self.shell)
    }

    fn late_mesh_updates(&mut self, drawn: &[bool]) -> Vec<sf_render::MeshUpdate> {
        LiveApp::late_mesh_updates(self.shell, drawn)
    }

    fn effect_art(&mut self) -> Option<std::sync::Arc<sf_render::effects::EffectArt>> {
        self.shell.effect_art()
    }

    fn capture_request(&mut self) -> Option<PathBuf> {
        // The shell's own request (a debug screenshot chord) is served when the script has none.
        self.capture_path
            .clone()
            .or_else(|| LiveApp::capture_request(self.shell))
    }

    fn thumbnail_wanted(&mut self) -> bool {
        LiveApp::thumbnail_wanted(self.shell)
    }

    fn thumbnail_taken(&mut self, bgr: Vec<u8>) {
        LiveApp::thumbnail_taken(self.shell, bgr);
    }

    fn ignores_close_request(&self) -> bool {
        // An unattended run ends on its own: a stray close request (the X, Alt+F4, the session
        // manager) must not read as a scenario failure (it is logged by the host). After a
        // `handover` the player closes the window.
        !self.handed_over
    }

    fn capture_done(&mut self, path: &Path, result: Result<(u32, u32), String>) {
        if self.capture_path.as_deref() != Some(path) {
            LiveApp::capture_done(self.shell, path, result);
            return;
        }
        self.capture_path = None;
        self.capture_since = None;
        let closing = self.closing.is_some();
        match result {
            Ok((w, h)) => {
                self.captures.push(path.display().to_string());
                eprintln!("scenario: captured {} ({w}x{h})", path.display());
                self.block = None;
            }
            Err(e) => {
                self.block = None;
                if closing {
                    self.notes.push(format!("closing capture failed: {e}"));
                } else {
                    self.fail(format!("capture {}: {e}", path.display()));
                }
            }
        }
    }
}

/// Wait (at most about 5 s) until `path` exists and its size has not changed for 100 ms.
fn wait_file_settled(path: &Path) {
    let mut last = None;
    let mut still = 0;
    for _ in 0..250 {
        let size = std::fs::metadata(path)
            .ok()
            .map(|m| m.len())
            .filter(|n| *n > 0);
        if size.is_some() && size == last {
            still += 1;
            if still >= 5 {
                return;
            }
        } else {
            still = 0;
        }
        last = size;
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// How long a scenario capture may wait for its frame. A 4K capture takes about 2 s on the owner's
/// machine (r43 measurements, alone and with three other windows); 120 s is a generous bound.
const CAPTURE_PATIENCE: Duration = Duration::from_secs(120);

/// A duration in seconds as sim ticks: the fixed step is 10 Hz (CORE-01), so 1 s is 10 ticks,
/// 500 ms is 5. A positive wait is at least one tick.
fn secs_to_ticks(secs: f32) -> u64 {
    if secs <= 0.0 {
        return 0;
    }
    (f64::from(secs) * 10.0).round().max(1.0) as u64
}

/// A duration in seconds as presented frames at the fixed clock's nominal 60 fps, for the waits
/// before the game runs (menus and loads).
fn secs_to_frames(secs: f32) -> u64 {
    if secs <= 0.0 {
        return 1;
    }
    (f64::from(secs) * 60.0).round().max(1.0) as u64
}

/// Whether the target is a figure that walks on while a click settles.
fn walks(target: &Target) -> bool {
    matches!(
        target,
        Target::Figure(_)
            | Target::Var(_)
            | Target::Hero
            | Target::Nearest(_)
            | Target::Summon(_)
            | Target::Body(_)
    )
}

/// The acts of one click: settle on the target, aim again (a figure walks on while the cursor
/// settles), press, release.
///
/// A **figure's** press and release share one frame, as a hand's click does: the release picks at
/// the pointer's own pixel (the select tool's release 0x00A3D1A0 reads the cursor there), and the
/// fixed clock runs the scenario's `speed` ticks a frame - two settle frames at speed 6 are 1.2 s
/// of game time, in which a walking worker leaves the pixel and the click takes what stands there
/// instead (buildq20's `click figure 288` took the shrine behind him). A HUD control keeps its
/// settle frames: its press and release want a frame each.
fn click_acts(settle: u32, button: Btn, at: (f32, f32), target: &Target) -> Vec<Act> {
    let hold = if walks(target) { 0 } else { settle };
    vec![
        Act::Move(at.0, at.1),
        Act::Frames(settle),
        Act::Aim(target.clone()),
        Act::Button(button, true),
        Act::Frames(hold),
        Act::Button(button, false),
        Act::Frames(settle),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::unwrap_used)]
    fn the_following_camera_looks_at_the_waves_middle_and_backs_off_when_it_spreads() {
        // A wave standing together: the standard 40 up and 30 cells back over its middle.
        let v = wave_view(&[[200.0, 300.0], [210.0, 310.0]], 20.0).unwrap();
        let (x, z) = (205.0 * 1.4, 305.0 * 1.4);
        for (got, want) in v.iter().zip([x, 60.0, z - 42.0, x, 20.0, z]) {
            assert!((got - want).abs() < 1e-3, "{v:?}");
        }
        // A wave strung out 80 cells: twice as far.
        let wide = wave_view(&[[200.0, 300.0], [280.0, 300.0]], 20.0).unwrap();
        assert!((wide[1] - 100.0).abs() < 1e-3, "{wide:?}");
        assert!(wave_view(&[], 20.0).is_none());
    }

    #[test]
    fn a_click_aims_again_just_before_the_press() {
        let acts = click_acts(2, Btn::Left, (1.0, 2.0), &Target::Hero);
        let aim = acts.iter().position(|a| matches!(a, Act::Aim(_)));
        let press = acts.iter().position(|a| matches!(a, Act::Button(_, true)));
        assert!(aim.is_some() && aim.map(|a| a + 1) == press);
    }

    /// The frames a click waits between its press and its release.
    fn held_frames(acts: &[Act]) -> u32 {
        let press = acts.iter().position(|a| matches!(a, Act::Button(_, true)));
        let release = acts.iter().position(|a| matches!(a, Act::Button(_, false)));
        let (Some(press), Some(release)) = (press, release) else {
            return 0;
        };
        acts.get(press..release)
            .unwrap_or(&[])
            .iter()
            .map(|a| match a {
                Act::Frames(n) => *n,
                _ => 0,
            })
            .sum()
    }

    /// A figure's press and release share a frame (it walks on between two frames at a fast
    /// scenario speed; the release picks at the pointer, so a held press lets it leave the
    /// pixel). A HUD control keeps its settle frames.
    #[test]
    fn a_figures_click_is_pressed_and_released_in_one_frame() {
        for target in [
            Target::Figure(3),
            Target::Var("u".into()),
            Target::Hero,
            Target::Nearest(crate::scenario::script::Who::Ally),
            Target::Summon(0),
        ] {
            let acts = click_acts(2, Btn::Left, (1.0, 2.0), &target);
            assert_eq!(held_frames(&acts), 0, "{target:?} holds no frame");
        }
        let acts = click_acts(2, Btn::Left, (1.0, 2.0), &Target::Px(3.0, 4.0));
        assert_eq!(held_frames(&acts), 2, "a HUD click keeps a frame each");
    }

    /// `handover`: the parser takes it as the last step only, and after it the driver forwards the
    /// operating system's input on the wall clock, asks for no more steps and lets the window
    /// close.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn after_a_handover_the_player_drives_on_the_real_clock() {
        let script = Scenario::parse("t", "set window 800 600\nwait 1f\nhandover\n").unwrap();
        assert_eq!(script.steps.last().map(|s| &s.op), Some(&Op::HandOver));
        assert!(Scenario::parse("t", "handover\nwait 1s\n").is_err());
        assert!(Scenario::parse("t", "repeat 2 handover\n").is_err());
        assert!(parse_session_line(1, "handover").is_err());

        let mut shell = crate::shell::tests::bare_shell(None);
        let mut driver = Driver::new(
            &mut shell,
            script,
            InputMode::Inject,
            Clock::Fixed,
            std::env::temp_dir().join("openforce-handover-test"),
        );
        driver.viewport = (800, 600);
        for _ in 0..8 {
            driver.frame += 1;
            driver.advance();
        }
        assert_eq!(driver.mode, InputMode::Os);
        assert_eq!(driver.clock, Clock::Real);
        assert_eq!(driver.frame_tick_budget(), 0, "the wall clock");
        assert!(driver.handed_over);
        assert!(
            !driver.ignores_close_request(),
            "the player closes the window"
        );
        assert!(!driver.wants_exit(), "the run waits for the player");
        assert_eq!(driver.outcome(), Ok(()));
        assert_eq!(driver.next, 2, "no step is left to run");
    }

    /// The fixed clock counts waits in ticks at the sim's 10 Hz (`docs/TESTING.md`); before the
    /// game runs it counts presented frames at 60 fps, so a loaded machine's slow frames do not
    /// spend the budget while the work (menu boot, conversion, load) is still pending.
    #[test]
    fn a_second_is_ten_ticks() {
        assert_eq!(secs_to_ticks(1.0), 10);
        assert_eq!(secs_to_ticks(0.5), 5);
        assert_eq!(secs_to_ticks(30.0), 300);
        assert_eq!(secs_to_ticks(1.5), 15);
        assert_eq!(secs_to_ticks(0.0), 0);
        assert_eq!(secs_to_ticks(0.01), 1);
        assert_eq!(secs_to_frames(1.0), 60);
        assert_eq!(secs_to_frames(35.0), 2100);
        let wait = TickWait {
            until: u64::MAX,
            by_frame: 100 + secs_to_frames(35.0),
        };
        assert!(!wait.done(0, 100 + 2099), "the frame budget still stands");
        assert!(wait.done(0, 100 + 2100), "and ends after its frames");
    }

    /// round 26: `devmenu row` walks to its row by the label, so a row inserted above the wanted
    /// one cannot move it; a text no row carries fails after one turn instead of hunting forever.
    #[test]
    fn a_devmenu_row_step_finds_its_row_by_label() {
        // The panel's selectable rows, walked with Down and wrapped at the end (as the menu's
        // `step_selection` does).
        let rows = [
            "Time of day",
            "Sun intensity",
            "Shadow strength",
            "Wind direction (deg)",
            "Game speed",
            "Fog of war (off = reveal all)",
        ];
        // From the first row: five presses whatever sits above Fog; the capital does not matter.
        let mut at = 0usize;
        let mut presses = 0u32;
        let mut failure = None;
        let reached = loop {
            let Some(row) = rows.get(at).copied() else {
                failure = Some("the list ran out".to_string());
                break presses;
            };
            match devmenu_row_step(Some(row), "Fog", presses) {
                DevRowStep::Done => break presses,
                DevRowStep::Press => {
                    at = (at + 1) % rows.len();
                    presses += 1;
                }
                DevRowStep::Failed(why) => {
                    failure = Some(why);
                    break presses;
                }
            }
        };
        assert_eq!(failure, None);
        assert_eq!(reached, 5);
        assert!(devmenu_row_matches("> Give goods", "> give"));

        // A row that exists nowhere: one turn, then a failure that names the last row.
        assert_eq!(
            devmenu_row_step(Some("Game speed"), "Not a row", DEVROW_TURN),
            DevRowStep::Failed(
                "devmenu row: no row contains \"Not a row\" within 64 Down presses (last row \"Game speed\")"
                    .into()
            )
        );
        assert_eq!(
            devmenu_row_step(None, "Fog", 0),
            DevRowStep::Failed(
                "devmenu row: the panel's row is not readable (is the game running?)".into()
            )
        );
    }

    /// `keep ... except PREFIX...`: only string rows with one of the prefixes leave the array.
    #[test]
    fn keep_except_drops_the_named_effect_rows() {
        let rows = serde_json::json!([
            "BuildingLightHuman@246,155",
            "BuildingLightElf@181,244",
            "HumanMonumentClaimed@245,159",
            "Destroy@248,155"
        ]);
        let kept = without_prefixes(
            rows,
            &["BuildingLightHuman@".into(), "HumanMonumentClaimed@".into()],
        );
        assert_eq!(
            kept,
            serde_json::json!(["BuildingLightElf@181,244", "Destroy@248,155"])
        );
        assert_eq!(without_prefixes(serde_json::json!(7), &["x".into()]), 7);
    }

    /// pt-lia L1/L9: a pan that cannot move the view fails after its stall frames, not after the
    /// 60 s deadline; a view that keeps moving never counts as stalled.
    #[test]
    fn a_pan_that_cannot_move_the_view_fails_fast() {
        let mut watch = PanWatch::default();
        for i in 0..PAN_STALL_FRAMES * 2 {
            assert!(
                !watch.stalled((i as i32, 0)),
                "a moving view is not stalled"
            );
        }
        let mut watch = PanWatch::default();
        let frames = (0..PAN_STALL_FRAMES * 2).find(|_| watch.stalled((5, 5)));
        assert_eq!(frames, Some(PAN_STALL_FRAMES));
    }
}

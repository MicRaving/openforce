// SPDX-License-Identifier: GPL-3.0-or-later
//! The windowed test harness (`docs/PLAN.md` E.3 item 1, `docs/TESTING.md`).
//!
//! `openforce run --scenario <name|file.scn> [--input inject|os]` opens the real game window,
//! plays a scripted sequence of clicks, drags and keys into it, checks the game state after
//! each step and writes PNG captures of the window plus a JSON log of every step. It is a
//! wrapper around the shell ([`driver::Driver`]) and changes nothing in how the game runs.

mod driver;
mod measure;
pub(crate) mod observe;
mod osinput;
pub(crate) mod probe;
pub(crate) mod remote;
pub(crate) mod screenpin;
mod script;
pub(crate) mod warm;

use crate::args::Args;
use crate::rundir;
use crate::shell::{Shell, ShellOptions};
pub use driver::InputMode;
pub use measure::SceneSize;
pub use script::Scenario;
/// The click targets a step names (`click rts Place(4)`): the shell's tests resolve one through
/// `probe::resolve` to prove the plan row's paging (pt-free6 F6-13).
#[cfg(test)]
pub(crate) use script::{Setup, Target};
use sf_render::{err, run_live, ErrorKind, Scene, WindowOptions, R};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

/// A live playtest session (`--serve`) has no request in flight: the sim holds still until the
/// next one (the driver sets it every frame).
static REMOTE_IDLE: AtomicBool = AtomicBool::new(false);

/// Whether a live session is between requests (`play::FixedStep::advance` runs no tick then).
pub fn remote_idle() -> bool {
    REMOTE_IDLE.load(Ordering::Relaxed)
}

/// Set by the driver each frame of a live session.
pub(crate) fn set_remote_idle(idle: bool) {
    REMOTE_IDLE.store(idle, Ordering::Relaxed);
}

/// The sim clock's speed relative to real time; 1.0 unless a scenario sets `speed`.
static TIME_SCALE: AtomicU32 = AtomicU32::new(0x3F80_0000); // 1.0f32

/// The factor the fixed-step clock multiplies real time by (harness only).
pub fn time_scale() -> f32 {
    f32::from_bits(TIME_SCALE.load(Ordering::Relaxed))
}

/// Set the sim clock's speed (a scenario's `speed`).
pub fn set_time_scale(scale: f32) {
    TIME_SCALE.store(scale.to_bits(), Ordering::Relaxed);
}

/// The sea's look chosen by a scenario step (ours, RENDER-01-26: the wild-sea study; `None` is
/// the calm water that every other run uses).
static SEA: AtomicU8 = AtomicU8::new(0);
static SEA_SET: AtomicBool = AtomicBool::new(false);
static SEA_FLASH: AtomicU32 = AtomicU32::new(0);

/// The look a scenario word names.
pub fn set_sea(look: sf_render::fluid::SeaLook, flash: f32) {
    SEA.store(look.code() as u8, Ordering::Relaxed);
    SEA_FLASH.store(flash.to_bits(), Ordering::Relaxed);
    SEA_SET.store(true, Ordering::Relaxed);
}

/// The sea's look this scenario run asked for, if any.
pub fn sea() -> Option<(sf_render::fluid::SeaLook, f32)> {
    if !SEA_SET.load(Ordering::Relaxed) {
        return None;
    }
    let code = SEA.load(Ordering::Relaxed);
    let flash = f32::from_bits(SEA_FLASH.load(Ordering::Relaxed));
    let look = match code {
        1 => sf_render::fluid::SeaLook::Swell,
        2 => sf_render::fluid::SeaLook::Magic,
        3 => sf_render::fluid::SeaLook::Flash,
        _ => sf_render::fluid::SeaLook::Calm,
    };
    Some((look, flash))
}

/// The clock the water and the clouds move by, seconds, pinned by a scenario's `clock` step
/// (`f32::NAN` = not pinned, follow the wall clock).
static CLOUD_CLOCK: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());
pub fn set_clock(seconds: Option<f32>) {
    let bits = seconds
        .filter(|s| s.is_finite())
        .unwrap_or(f32::NAN)
        .to_bits();
    CLOUD_CLOCK.store(bits, Ordering::Relaxed);
}

/// The pinned water/cloud clock, if a scenario step set one.
pub fn clock() -> Option<f32> {
    let seconds = f32::from_bits(CLOUD_CLOCK.load(Ordering::Relaxed));
    seconds.is_finite().then_some(seconds)
}

/// A camera a scenario's `view` step pins (eye and target, renderer space), for a capture of a
/// spot the standard camera cannot reach (the sky, the sun).
static VIEW: std::sync::Mutex<Option<[f32; 6]>> = std::sync::Mutex::new(None);

/// What a scenario run's save, load and import lists read (harness-r68, WP-11): the run's own save
/// root and the folders beside it, as `shell::options` gave them to the shell. `None` when nothing
/// recorded it (the run was not a scenario, or the lists fell back to the machine's folders: the
/// probe's `saves.machine` then reads `null`, which no scenario accepts).
static SAVE_READ: std::sync::Mutex<Option<(String, Vec<String>)>> = std::sync::Mutex::new(None);

/// Record the folders a scenario run's save lists read (`shell::options`).
pub fn note_save_read(root: &Path, sources: &[PathBuf]) {
    if let Ok(mut slot) = SAVE_READ.lock() {
        *slot = Some((
            root.display().to_string(),
            sources
                .iter()
                .map(|d| d.display().to_string())
                .collect::<Vec<_>>(),
        ));
    }
}

/// The recorded save root and read folders (the probe's `saves`), if a scenario run recorded them.
pub fn save_read() -> Option<(String, Vec<String>)> {
    SAVE_READ.lock().ok().and_then(|slot| slot.clone())
}

/// The weather kind a scenario's `weather` step forced (RENDER-03, the review lane); `8` is
/// unset, so the run's own rule stands (a pinned run holds the clear default, a live run
/// carries the map's machine). The hold's seconds ride beside it (`0` = hold for the run), and
/// the transition (`0x00879330`'s third argument; below 1 snaps, unset blends).
static WEATHER: AtomicU8 = AtomicU8::new(8);
static WEATHER_HOLD: AtomicU32 = AtomicU32::new(0);
static WEATHER_TRANSITION: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());
/// The kinds' codes, in [`sf_render::weather::WeatherKind::ALL`]'s order; `8` unset.
const WEATHER_UNSET: u8 = 8;

/// `weather sim`: a pinned run draws the weather the world's own scheduler names, instead of clear.
static WEATHER_SIM: AtomicBool = AtomicBool::new(false);

/// Let a pinned run follow the world's weather scheduler (`weather sim`), or not.
pub fn set_weather_sim(on: bool) {
    WEATHER_SIM.store(on, Ordering::Relaxed);
}

/// Whether the pinned run follows the world's weather scheduler.
pub fn weather_sim() -> bool {
    WEATHER_SIM.load(Ordering::Relaxed)
}

/// Force the weather kind (a scenario's `weather` step) for `hold` sim seconds (`None`: hold
/// for the run), with an optional transition (`None`: blend; below 1: snap). `None` kind
/// clears the force.
pub fn set_weather(
    kind: Option<sf_render::weather::WeatherKind>,
    hold: Option<f32>,
    transition: Option<f32>,
) {
    let code = kind.map_or(WEATHER_UNSET, |kind| {
        sf_render::weather::WeatherKind::ALL
            .iter()
            .position(|k| *k == kind)
            .map_or(WEATHER_UNSET, |p| p as u8)
    });
    WEATHER.store(code, Ordering::Relaxed);
    WEATHER_HOLD.store(hold.unwrap_or(0.0).to_bits(), Ordering::Relaxed);
    WEATHER_TRANSITION.store(transition.unwrap_or(f32::NAN).to_bits(), Ordering::Relaxed);
}

/// The weather kind a scenario forced, if any.
pub fn weather() -> Option<sf_render::weather::WeatherKind> {
    let index = WEATHER.load(Ordering::Relaxed);
    sf_render::weather::WeatherKind::ALL
        .get(index as usize)
        .copied()
}

/// The hold the `weather` step gave, sim seconds (`0` = hold for the run).
pub fn weather_hold() -> f32 {
    f32::from_bits(WEATHER_HOLD.load(Ordering::Relaxed))
}

/// The transition the `weather` step gave (`0x00879330`'s third argument; `NaN` when unset, so
/// the switch blends). Below 1 the switch snaps to the new kind.
pub fn weather_transition() -> Option<f32> {
    let transition = f32::from_bits(WEATHER_TRANSITION.load(Ordering::Relaxed));
    transition.is_finite().then_some(transition)
}

/// Pin the capture camera (`None` lets the game's own camera through).
pub fn set_view(view: Option<[f32; 6]>) {
    if let Ok(mut slot) = VIEW.lock() {
        *slot = view;
    }
    // The window re-applies the pin every frame (lane clouds-r46: the app hands the renderer
    // the game's camera each frame, which took the pinned view back after one frame).
    sf_render::set_scenario_view(view);
}

/// The pinned capture camera, if any.
pub fn view() -> Option<[f32; 6]> {
    VIEW.lock().ok().and_then(|v| *v)
}

/// Set while a scenario runs: the animation clocks follow the sim, not the wall clock, so the
/// captures can be compared with the approved ones (`docs/TESTING.md`, golden captures).
static PINNED: AtomicBool = AtomicBool::new(false);
/// Set only for a `set daylight run` scenario: its water/cloud clock follows the sim, so the
/// weather's motion plays live (RENDER-03's live cycle). Ordinary runs stay pinned.
static RUNNING_DAYLIGHT: AtomicBool = AtomicBool::new(false);

/// The hour of day (0..24) every scenario run draws the world's light at; `OPENFORCE_HOUR` wins,
/// and a scenario's own `set hour 22` (`M-A L4 vis-l7`) overrides the golden hour (10).
static HOUR: AtomicU8 = AtomicU8::new(10);

/// The hour of day (0..24) every scenario run draws the world's light at; `OPENFORCE_HOUR` wins.
pub const GOLDEN_HOUR: &str = "10";

/// The water and cloud clock (seconds) pinned in scenario runs; `OPENFORCE_CLOCK` wins.
pub const GOLDEN_CLOCK: &str = "30";

/// Whether a run that did not ask for `set wallclock on` pins the water/cloud/wind clock at
/// [`GOLDEN_CLOCK`]: every run does but one asked for with `--realtime`. `--input os` keeps the
/// pin (its set compares captures).
fn pins_water_clock(realtime_flag: bool) -> bool {
    !realtime_flag
}

/// The water/cloud clock of a running day (a scenario's `set daylight run`): the golden base
/// second (what a clock step pins to) plus the fixed 10 Hz sim clock's seconds, at `tick`.
/// Ordinary scenario runs stay pinned to the golden clock (`docs/TESTING.md`), so a running
/// day is what makes the rain fall and the clouds drift live in the window. `None` outside a
/// running-daylight run; the wall clock follows then.
pub fn running_clock(tick: u64) -> Option<f32> {
    RUNNING_DAYLIGHT
        .load(Ordering::Relaxed)
        .then_some(GOLDEN_CLOCK_BASE + tick as f32 * 0.1)
}

/// The base second the runs above add to (`GOLDEN_CLOCK`).
const GOLDEN_CLOCK_BASE: f32 = 30.0;

/// Pin the clocks for a benchmark's comparable captures (`--stress` with
/// `OPENFORCE_STRESS_PIN=1`, perf-r38): the animation and the water and clouds follow the sim
/// clock, as in a scenario run with a running day.
pub fn pin_for_bench() {
    PINNED.store(true, Ordering::Relaxed);
    RUNNING_DAYLIGHT.store(true, Ordering::Relaxed);
}

/// Whether this run is a scenario run (animation follows the sim clock).
pub fn is_pinned() -> bool {
    PINNED.load(Ordering::Relaxed)
}

/// The start of a pinned run's save clock, Unix seconds: 2026-01-01 12:00:00 UTC.
pub const SAVE_CLOCK_START: u32 = 1_767_268_800;

/// The Unix time a save records and the save/load lists show (SAVE-01-79). A pinned
/// scenario run draws every clock from the sim, so the stamp is [`SAVE_CLOCK_START`] plus the
/// sim's elapsed time at `tick` (the fixed 10 Hz clock) - two runs of one script stamp and show
/// the same date, where the system clock made `--twice` fail on every save list. A played game
/// (and a run that asked for the wall clock) keeps the system clock.
pub fn save_time(tick: u64) -> u32 {
    save_time_at(is_pinned(), tick)
}

/// [`save_time`] for a stated pin: the fixed stamp when `pinned`, else the system clock.
fn save_time_at(pinned: bool, tick: u64) -> u32 {
    if pinned {
        let elapsed = u32::try_from(tick / 10).unwrap_or(u32::MAX);
        SAVE_CLOCK_START.saturating_add(elapsed)
    } else {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as u32)
    }
}

/// The seconds an animation has run for: in a scenario run the sim clock (`tick` at the fixed
/// 10 Hz), so the same steps give the same pose; otherwise the wall time since `started`.
pub fn animation_seconds(started: std::time::Instant, tick: u64, pace_offset: f64) -> f32 {
    // A scenario's fixed clock (one frame, a fixed count of ticks) also drives the animation of a
    // `daylight`/`wallclock` scenario: its wall time made two runs pose a figure differently
    // (nondet28). After the hand-over the frame budget is 0 and the wall time returns.
    if is_pinned() || sf_render::frame_tick_budget() > 0 {
        tick as f32 * 0.1
    } else {
        (started.elapsed().as_secs_f64() + pace_offset) as f32
    }
}

/// [`animation_seconds`] between ticks: the fixed clock goes on by `alpha` of a tick (0..1), so a
/// motion drawn on it (the birds' flight, BIRDS-01) is smooth at speed 1 and still a pure function
/// of the steps; the wall time is smooth already.
pub fn animation_seconds_at(
    started: std::time::Instant,
    tick: u64,
    alpha: f32,
    pace_offset: f64,
) -> f32 {
    if is_pinned() || sf_render::frame_tick_budget() > 0 {
        (tick as f32 + alpha.clamp(0.0, 1.0)) * 0.1
    } else {
        (started.elapsed().as_secs_f64() + pace_offset) as f32
    }
}

/// The game's day fraction at `tick`; in a scenario run the fixed [`GOLDEN_HOUR`], so the HUD's
/// day mark and the minimap's light do not drift with the sim.
pub fn day_fraction(tick: u64) -> u16 {
    if let Some(hour) = dev_hour() {
        return (hour.rem_euclid(24.0) / 24.0 * 65_535.0) as u16;
    }
    if is_pinned() {
        let hour = HOUR.load(Ordering::Relaxed);
        sf_game::daytime::day_fraction(tick, Some(sf_game::daytime::FixedTime { hour, minute: 0 }))
    } else {
        sf_game::daytime::day_fraction(tick, None)
    }
}

/// The day the frame's light is drawn at, `0..1`: between two ticks the sun runs on with the
/// frame's `alpha`, so it and its shadows glide at every game speed and stand while
/// the game is held (RENDER-01-71, ours). A scenario's pinned hour and the developer menu's
/// stay as [`day_fraction`] gives them.
pub fn frame_day_fraction(tick: u64, alpha: f32) -> f32 {
    if let Some(day) = sun_run_day(tick, alpha) {
        return day;
    }
    if dev_hour().is_some() || is_pinned() {
        return f32::from(day_fraction(tick)) / 65_536.0;
    }
    sf_game::daytime::day_fraction_between(tick, alpha)
}

/// A scenario's `hour H run`: the hour the sun started from and the tick it started at (set by
/// the first frame drawn after the step).
static SUN_RUN: std::sync::Mutex<Option<(f32, Option<u64>)>> = std::sync::Mutex::new(None);

/// Let the sun run from `hour` on with the game's own pace (`None` stops it).
pub fn set_sun_run(hour: Option<f32>) {
    if let Ok(mut run) = SUN_RUN.lock() {
        *run = hour.map(|h| (h, None));
    }
}

fn sun_run_day(tick: u64, alpha: f32) -> Option<f32> {
    let mut run = SUN_RUN.lock().ok()?;
    let (hour, start) = run.as_mut()?;
    let start = *start.get_or_insert(tick);
    let ticks = tick.saturating_sub(start) as f32 + alpha;
    Some((*hour / 24.0 + ticks / sf_game::daytime::DAY_TICKS as f32).rem_euclid(1.0))
}

/// The hour of day (0..24) the developer menu forces (ours, `docs/DEVMENU.md`); NaN bits = off.
static DEV_HOUR: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// Force the drawn time of day from the developer menu; `None` hands it back to the clock.
pub fn set_dev_hour(hour: Option<f32>) {
    let bits = hour.filter(|h| h.is_finite()).unwrap_or(f32::NAN).to_bits();
    DEV_HOUR.store(bits, Ordering::Relaxed);
}

/// The developer menu's forced hour, if any.
pub fn dev_hour() -> Option<f32> {
    let hour = f32::from_bits(DEV_HOUR.load(Ordering::Relaxed));
    hour.is_finite().then_some(hour)
}

/// A scenario's `handover` (`docs/TESTING.md`): give the world's clocks and camera back to the
/// game, so it runs as a played one. The hour, the weather and the wind the script forced stay, so
/// the player judges the state the script built; every one-way harness pin goes.
pub(crate) fn release_to_player() {
    set_time_scale(1.0);
    set_view(None);
    set_clock(None);
    // A pinned run held clear weather by default; keep what is on screen.
    if is_pinned() && weather().is_none() {
        set_weather(Some(sf_render::weather::WeatherKind::Clear), None, None);
    }
    PINNED.store(false, Ordering::Relaxed);
    RUNNING_DAYLIGHT.store(false, Ordering::Relaxed);
    // The lighting lab: the hour a script pinned (`set hour`) is the script's, not the player's.
    // The light follows the game's clock again, and the lab's Time-of-day row moves it from there
    // (owner 2026-12-09: "it is always night in the scenario"). Any other run keeps its pin.
    if crate::play::devtweak_enabled() {
        sf_render::live_window::follow_game_day(true);
    }
    sf_render::live::set_pose_rate(sf_render::live::POSE_RATE);
    crate::ingame::bustanim::DIALOG_WALL_CLOCK.store(true, Ordering::Relaxed);
    sf_render::hand_over_to_player();
}

/// Whether a `handover` ends the run instead (`OPENFORCE_HANDOVER=end`, which `cargo xtask
/// scenarios` sets): an unattended run has nobody to take the window.
pub(crate) fn handover_ends_the_run() -> bool {
    std::env::var("OPENFORCE_HANDOVER").is_ok_and(|v| v.trim() == "end")
}

/// Where the shipped scenarios live: `OPENFORCE_SCENARIOS`, else `scenarios` beside the exe (a
/// shipped build), else the source tree's `apps/openforce/scenarios` - found from the exe
/// (`target/debug/openforce.exe`) or from the working directory, which is the tree's root in
/// every `cargo xtask scenarios` run. A shipped build therefore carries no build-machine path.
///
/// `cargo xtask scenarios` always names this folder in `OPENFORCE_SCENARIOS` (the checkout **it**
/// runs in), because the fallback above found the checkout above the exe's `target/`: a suite
/// built into another checkout (the lead's gate in `target/lead-gate`) played that tree's old
/// `.scn` text against this code, and every scenario added since was "not found".
fn scenarios_dir() -> PathBuf {
    // A unit test names the folder for its own thread (`tests::THREAD_SCENARIOS`): the
    // environment is the whole test process's, and a test that set it made the parallel
    // `the_shipped_scenarios_parse` read its one-file folder (flake48).
    #[cfg(test)]
    if let Some(dir) = tests::THREAD_SCENARIOS.with(|d| d.borrow().clone()) {
        return dir;
    }
    if let Some(dir) = std::env::var_os("OPENFORCE_SCENARIOS").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    let exe = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf));
    let cwd = std::env::current_dir().ok();
    scenario_roots(exe.as_deref(), cwd.as_deref())
        .into_iter()
        .find(|p| p.is_dir())
        .unwrap_or_else(|| PathBuf::from("scenarios"))
}

/// The folders a bare scenario name is looked up in, nearest first: `scenarios` beside the exe,
/// then `apps/openforce/scenarios` of the exe's folder and of **every** ancestor tree, then the
/// working directory's. Every ancestor is tried, not a fixed depth: a review exe copied straight
/// into `<worktree>/target/` sits one level shallower than `target/<profile>/openforce.exe`, and
/// skipping a fixed two ancestors found the checkout *above* the worktree (SCN-DIR: a review run
/// played the main checkout's scripts, not its own worktree's).
fn scenario_roots(exe: Option<&Path>, cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(exe) = exe {
        roots.push(exe.join("scenarios"));
        for ancestor in exe.ancestors() {
            roots.push(ancestor.join("apps").join("openforce").join("scenarios"));
        }
    }
    if let Some(cwd) = cwd {
        roots.push(cwd.join("apps").join("openforce").join("scenarios"));
        roots.push(cwd.join("scenarios"));
    }
    roots
}

/// Everything a run pins before its window opens, from the scenario's own `set` lines: the clock
/// and the speed, the hour and the light, the wind and the cut-outs. One scenario in a process
/// (`run_with`) and a warm process' every scenario (the driver's batch) both call it, so a warm
/// scenario starts from the same pins its cold run would.
pub(crate) fn apply_run_pins(scenario: &Scenario, realtime: bool, inject: bool) {
    set_time_scale(scenario.settings.speed);
    // A measuring window: uncapped frames, the size in device pixels.
    std::env::set_var("OPENFORCE_NOVSYNC", "1");
    std::env::set_var("OPENFORCE_WINDOW_PHYSICAL", "1");
    // The terrain light sweep lands on a fixed frame, not whenever its thread ends.
    std::env::set_var("OPENFORCE_SYNC_SWEEP", "1");
    // The partial-repaint self-checks a scenario asks for (`set hud_verify on`).
    if scenario.settings.hud_verify {
        std::env::set_var("OPENFORCE_HUD_VERIFY", "1");
    }
    // Injected input never touches the machine's pointer or focus (`live_window::inject_only`);
    // an OS-input run is the one that drives the real pointer.
    if inject {
        std::env::set_var("OPENFORCE_INJECT_ONLY", "1");
    } else {
        std::env::remove_var("OPENFORCE_INJECT_ONLY");
    }
    // Comparable captures: a fixed hour (no day/night drift) and a pinned water/cloud clock. A
    // scenario that shows the sun moving asks for the running clock (`set daylight on`); one
    // that shows the wind moving asks for the running wind clock (`set wallclock on`).
    PINNED.store(
        !(scenario.settings.daylight || scenario.settings.wallclock),
        Ordering::Relaxed,
    );
    RUNNING_DAYLIGHT.store(scenario.settings.daylight, Ordering::Relaxed);
    // A pinned run's poses stay on the goldens' 1/30 s steps (live.rs POSE_RATE).
    sf_render::live::set_pose_rate(
        if scenario.settings.daylight || scenario.settings.wallclock {
            sf_render::live::POSE_RATE
        } else {
            sf_render::live::PINNED_POSE_RATE
        },
    );
    SEA_SET.store(false, Ordering::Relaxed);
    // The wind (RENDER-04): the previous run's override and gushes cannot leak, nor the dev
    // weather pin (RENDER-03-18).
    sf_render::wind::reset();
    sf_render::devtweak::set_weather(None);
    set_weather_sim(false);
    sf_render::cutout::set_smooth(None);
    sf_render::cutout::set_smooth_sheets(true);
    let hour = scenario
        .settings
        .hour
        .unwrap_or_else(|| GOLDEN_HOUR.parse().unwrap_or(10));
    HOUR.store(hour, Ordering::Relaxed);
    set_sun_run(None);
    // A scenario's `hour H` / `hour off` steps (and the dev menu's slider) leave a renderer
    // override behind: the run's own hour is the `set hour` line's (or the golden hour), never
    // the previous scenario's mid-run pin.
    sf_render::live_window::set_day_override(scenario.settings.hour.map(f32::from));
    if true {
        std::env::set_var("OPENFORCE_HOUR", hour.to_string());
    }
    // The goldens draw the calibrated (Classic) light: since the settings' Lighting level
    // (r70) the player's default is the Modern light, so a run pins the old one unless the
    // environment already chose (`OPENFORCE_LIGHTING=new` for a lighting review; the warm
    // runner reset it unconditionally in warmrun29, so a lane could no longer photograph the
    // Modern light at all - lights31).
    let review_light = std::env::var("OPENFORCE_LIGHTING")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            v == "new" || v == "modern"
        })
        .unwrap_or(false);
    if !review_light {
        std::env::set_var("OPENFORCE_LIGHTING", "old");
    }
    // `set lighting modern` stands over that pin for this scenario alone: the override is read
    // each frame (the environment only once per process), so a warm batch's next scenario is
    // back on its own light. Without the line the override is left alone: the player's settings
    // set it too (`shell/settings.rs`), and clearing it here dropped their light level
    // (settingsload20, sun21); only an override a previous scenario put there is cleared.
    static SCENARIO_LIGHT: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    if scenario.settings.modern_light {
        sf_render::quality::set_light_override(Some(true));
        SCENARIO_LIGHT.store(true, std::sync::atomic::Ordering::Relaxed);
    } else if SCENARIO_LIGHT.swap(false, std::sync::atomic::Ordering::Relaxed) {
        sf_render::quality::set_light_override(None);
    }
    // The golden clock pins the water/cloud/wind clock; a `wallclock` demo lets it run, and so
    // does a `--realtime` run: the rain's fall is a function of this clock alone, so a pinned
    // review shows drops that hang in the air (weather25r). A `clock` step still pins it.
    if scenario.settings.wallclock {
        std::env::remove_var("OPENFORCE_CLOCK");
    } else if pins_water_clock(realtime) {
        std::env::set_var("OPENFORCE_CLOCK", GOLDEN_CLOCK);
    }
    // A golden capture must not depend on the display it was recorded on: a scenario presents
    // SDR (RENDER-02, hdr-r51) unless `OPENFORCE_HDR` names a format for a review run.
    if true {
        sf_render::set_hdr(sf_render::HdrOutput::Off);
    }
}

/// What `--warm` asks for: the batch's scenarios after the one this process starts with.
pub(crate) struct WarmBatchFile {
    /// Every scenario the batch file lists, in order (the first is the one `--scenario` names).
    pub(crate) names: Vec<String>,
}

/// Read a `--warm` batch file (`docs/TESTING.md`, "Warm runner"): the scenarios one process
/// plays, one per line; `#` comments and blank lines are ignored. The first name must be the one
/// `--scenario` plays (the process loads its world from it).
pub(crate) fn read_warm_batch(path: &Path, first: &str) -> R<WarmBatchFile> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| err(ErrorKind::Io, format!("--warm {}: {e}", path.display())))?;
    let names: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect();
    if names.first().map(String::as_str) != Some(first) {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "--warm {}: its first scenario must be the one --scenario names ({first})",
                path.display()
            ),
        ));
    }
    Ok(WarmBatchFile { names })
}

/// One warm scenario ready to play: its parsed script, the folder its pictures and log go into,
/// the save root to clear, and the speed it starts at.
pub(crate) struct WarmPrepared {
    pub(crate) scenario: Scenario,
    pub(crate) out: PathBuf,
    pub(crate) save_root: Option<PathBuf>,
}

/// Parse one of a warm batch's scenarios from its own file: the settings are the file's own, as
/// a cold run of it would parse them (a scenario never inherits another one's `set` lines).
pub(crate) fn warm_scenario(
    name: &str,
    run_root: &Path,
    save_dir: &Path,
) -> Result<WarmPrepared, String> {
    let path = scenarios_dir().join(format!("{name}.scn"));
    let source = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let scenario = Scenario::parse(name, &source)?;
    let out = run_root.join(rundir::safe_component(name));
    if out.is_dir() {
        let _ = std::fs::remove_dir_all(&out);
    }
    rundir::ensure(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let save_root = save_dir.join(rundir::safe_component(name));
    Ok(WarmPrepared {
        scenario,
        out,
        save_root: Some(save_root),
    })
}

/// Clear the `*.sav` files of a warm scenario's own save root (the same rule as a cold run's
/// `clear_saves`: only the files directly in that root, nothing of the player's).
pub(crate) fn clear_saves_public(root: &Path) -> usize {
    clear_saves(root)
}

/// Load the scenario `--scenario` names: a file path, or the name of a shipped scenario.
pub fn load(args: &Args) -> R<Option<Scenario>> {
    let Some(given) = args.value("scenario") else {
        return Ok(None);
    };
    let mut path = PathBuf::from(given);
    if !path.is_file() {
        path = scenarios_dir().join(format!("{given}.scn"));
    }
    let source = std::fs::read_to_string(&path).map_err(|e| {
        err(
            ErrorKind::Io,
            format!("scenario '{given}' ({}): {e}", path.display()),
        )
    })?;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("scenario");
    Scenario::parse(name, &source)
        .map(Some)
        .map_err(|e| err(ErrorKind::Schema, e))
}

/// What `--serve` hands the shell once the player's `hello` has arrived.
pub struct Session {
    pub serve: remote::Serve,
    /// The run's settings, as a scenario with no steps.
    pub scenario: Scenario,
    /// The `set` lines the hello gave (they head the recorded replay).
    pub settings: Vec<String>,
    /// The machine GPU slot the session holds while it plays.
    pub slots: Vec<sf_testkit::slots::SlotGuard>,
}

/// Start a live playtest session (`openforce run --serve ADDR`): bind the loopback address, print
/// `{"event":"serve.listening","addr":...}` as the first stdout line, and wait for the `hello`
/// that carries the run's settings. A request before it, or a hello that does not parse, is
/// refused and the wait goes on. A GPU slot is taken (waiting for one if the machine is full)
/// before the hello is answered, so the answer means the game may boot.
pub fn start_session(addr: &str) -> R<Session> {
    use std::io::Write;
    let serve = remote::Serve::start(addr).map_err(|e| err(ErrorKind::Schema, e))?;
    println!(
        "{}",
        serde_json::json!({"event": "serve.listening", "addr": serve.addr().to_string()})
    );
    let _ = std::io::stdout().flush();
    loop {
        let Some(request) = serve.wait_next() else {
            return Err(err(
                ErrorKind::Io,
                "the serve listener ended before a hello",
            ));
        };
        let refuse = |why: &str| {
            serve.reply(&remote::envelope(
                &request.id,
                false,
                why,
                0,
                0,
                0,
                serde_json::json!({}),
            ));
        };
        let remote::Op::Hello(settings) = &request.op else {
            refuse("send `hello` first (its settings list may be empty): the game has not booted");
            continue;
        };
        let scenario = match Scenario::parse("serve", &settings.join("\n")) {
            Ok(s) if s.steps.is_empty() => s,
            Ok(_) => {
                refuse("hello takes `set` lines only; steps go in `step`/`steps` after it");
                continue;
            }
            Err(e) => {
                refuse(&e);
                continue;
            }
        };
        let slots = sf_testkit::slots::take(
            &sf_testkit::slots::slot_home(&rust_root()),
            sf_testkit::slots::slots_for_width(scenario.settings.window.0),
            false,
        );
        serve.reply(&remote::envelope(
            &request.id,
            true,
            "settings accepted; booting",
            0,
            0,
            0,
            serde_json::json!({"gpu_slots": slots.len()}),
        ));
        return Ok(Session {
            serve,
            scenario,
            settings: settings.clone(),
            slots,
        });
    }
}

/// The Rust root a scenario path resolves against, the harness' own rule (`xtask/src/main.rs`):
/// `set save_fixture target/...` names the same folder from any working directory.
fn rust_root() -> PathBuf {
    if let Some(root) = std::env::var_os("OPENFORCE_RUST_ROOT") {
        return PathBuf::from(root);
    }
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("Cargo.toml").is_file() && cwd.join("xtask").is_dir() {
            return cwd;
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The folder a `set save_fixture` path names: an absolute path as given, else under the Rust root.
pub fn save_fixture_dir(given: &Path) -> PathBuf {
    if given.is_absolute() {
        given.to_path_buf()
    } else {
        rust_root().join(given)
    }
}

/// The read-only half of a save fixture (`<fixture>/readonly`): the folder the save and load
/// lists read besides the run's own save root. `None` when the fixture has none (the run then
/// reads no other folder).
pub fn fixture_readonly(fixture: &Path) -> Option<PathBuf> {
    let dir = fixture.join("readonly");
    dir.is_dir().then_some(dir)
}

/// The folders a scenario run's save, load and import lists read besides its own save root
/// (harness-r68, WP-11): the install's shipped `save\` (read-only game data: the Platinum
/// avatars), and **no folder of the machine's own** - never `Documents\OpenForce` and never the
/// original's `Documents\SpellForce`. A list built from the machine's saves made a capture depend
/// on whose saves that box holds: `save_load_menu` loaded `Hero~AUTOSAVE.sav` out of `Documents`
/// and broke on the review machine. A scenario that needs other saves names a fixture
/// (`set save_fixture`), which replaces this list.
pub fn default_save_sources(install: &Path) -> Vec<PathBuf> {
    vec![install.join("save")]
}

/// Whether `path` is a save file (the fixture replaces `*.sav`, any case).
fn is_save_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("sav"))
}

/// Whether `path` is `<rust_root>/target` or below, after resolving links: the only tree a
/// fixture run may write or clear (kb-r63c item 1 - the r63b attempt cleared the player's save
/// folder when `--save-dir` was absent).
fn inside_target(path: &Path) -> Result<bool, String> {
    let target = rust_root().join("target");
    std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
    let real = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let target =
        std::fs::canonicalize(&target).map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(real.starts_with(&target))
}

/// Start the run's save root from a save fixture's `own/` part (`set save_fixture`): every `*.sav`
/// the root holds is removed and the fixture's files are copied in, keeping their folders, so a
/// scenario that deletes a hero starts from the same files on every run. Both the fixture and the
/// root must lie under `target/`, and a missing fixture or `own/` folder is an error (a silent
/// pass on the machine's own saves is the defect the fixture exists for).
///
/// Pure filesystem work, so the harness' own tests can call it on a scratch folder.
pub fn seed_save_root(fixture: &Path, root: &Path) -> Result<String, String> {
    let own = fixture.join("own");
    if !fixture.is_dir() {
        return Err(format!(
            "save fixture {}: no such folder (`cargo xtask scenarios` builds it from the local retail saves)",
            fixture.display()
        ));
    }
    if !own.is_dir() {
        return Err(format!(
            "save fixture {}: no own/ folder to start the save root from",
            fixture.display()
        ));
    }
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    if !inside_target(fixture)? {
        return Err(format!(
            "save fixture {}: outside target/ (a fixture lives under target/)",
            fixture.display()
        ));
    }
    if !inside_target(root)? {
        return Err(format!(
            "save fixture {}: save root {} is outside target/ - a fixture run never writes a player's save folder",
            fixture.display(),
            root.display()
        ));
    }
    let mut removed = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if is_save_file(&path) && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }
    let mut copied = 0usize;
    let mut name = String::new();
    let mut stack = vec![own.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let Ok(relative) = path.strip_prefix(&own) else {
                continue;
            };
            let to = root.join(relative);
            if let Some(parent) = to.parent() {
                if std::fs::create_dir_all(parent).is_err() {
                    continue;
                }
            }
            if std::fs::copy(&path, &to).is_ok() {
                copied += 1;
                if name.is_empty() {
                    name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or_default()
                        .to_string();
                }
            }
        }
    }
    // An empty `own/` is a state a fixture may want (the load menu's: a list with no save of the
    // run's own), so it is not an error; a missing one is.
    Ok(format!(
        "save fixture {}: {copied} file(s) copied into {}, {removed} old save(s) removed{}",
        fixture.display(),
        root.display(),
        if name.is_empty() {
            String::new()
        } else {
            format!(" (first {name})")
        }
    ))
}

/// The run's own save root for a fixture: the explicit `--save-dir` and nothing else. The
/// fallback (`Documents\OpenForce\SAVE`) is the player's folder, so a fixture run without the
/// flag is refused before anything is read or cleared.
fn fixture_save_root(explicit: Option<&str>) -> Result<PathBuf, String> {
    explicit.map(PathBuf::from).ok_or_else(|| {
        "save fixture: pass an explicit --save-dir under target/ (a fixture never writes a player's save folder)"
            .to_string()
    })
}

/// Refuse a scenario that forces HD on when the curated folder cannot show it: the run would draw
/// the shipped meshes/textures and every capture would be compared against an HD reference (owner
/// row 2026-11-25: a test routine works from what it is given). The message names the folder and
/// the ways to give it one, instead of leaving a pixel diff to explain it.
pub fn require_forced_material(scenario: &Scenario) -> R<()> {
    let s = &scenario.settings;
    let folder = sf_assets::GamedataDir::resolve();
    let named = folder
        .as_ref()
        .map(|d| d.root().display().to_string())
        .unwrap_or_else(|| "no curated folder".to_string());
    let has = |sub: &str| {
        folder
            .as_ref()
            .is_some_and(|d| d.root().join(sub).is_dir() || d.folder_pack_path(sub).is_file())
    };
    if s.hd_models == Some(true) && !has("models_hd") {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "`set hdmodels on` but the curated game folder has no models_hd ({named}): the \
                 run would draw shipped meshes. Name the folder with OPENFORCE_GAMEDATA, or make \
                 the meshes with `sfkit hdmesh`"
            ),
        ));
    }
    if s.hd_textures == Some(true) && !has("textures_hd") {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "`set hdtextures on` but the curated game folder has no textures_hd ({named}): the \
                 run would draw shipped textures. Name the folder with OPENFORCE_GAMEDATA"
            ),
        ));
    }
    Ok(())
}

/// The shell options a scenario asks for.
pub fn apply(scenario: &Scenario, options: &mut ShellOptions) {
    let s = &scenario.settings;
    // The save lists read the fixture's read-only part (and nothing else: a fixture names every
    // folder a scenario lists, `readonly/` may be empty).
    if let Some(fixture) = &s.save_fixture {
        let dir = save_fixture_dir(fixture);
        options.save_sources = Some(fixture_readonly(&dir).into_iter().collect());
    }
    options.autostart = s.autostart;
    if let Some(join_lan) = &s.join_lan {
        options.join_lan = Some(join_lan.clone());
    }
    options.mp = s.mp.clone();
    options.tutorial = s.tutorial;
    options.art = s.art;
    options.border_scroll = s.border_scroll;
    options.cloak = s.cloak;
    crate::shell::hdtextures::force(s.hd_textures);
    crate::shell::hdmodels::force(s.hd_models);
    crate::shell::normalmaps::force(s.normal_maps);
    crate::shell::force_avatar_head(s.avatar_head);
    // The post chain (lane visao31): the ambient occlusion and the cautious bloom, from the
    // environment (`OPENFORCE_AO`, `OPENFORCE_BLOOM`; off when unset, the shipped look). A
    // scenario run has no player settings file to read them from, and the bloom has to be chosen
    // before the window opens (it decides the scene's target format).
    let env_flag = |name: &str| {
        std::env::var(name)
            .ok()
            .map(|v| !matches!(v.trim(), "0" | "off" | "false"))
            .unwrap_or(false)
    };
    sf_render::quality::set_ao(env_flag("OPENFORCE_AO"));
    sf_render::quality::set_bloom(s.bloom || env_flag("OPENFORCE_BLOOM"));
    if s.devtweak {
        crate::play::set_devtweak(true);
    }
    sf_render::quality::set_extreme_lights(s.extreme_light || env_flag("OPENFORCE_XLIGHT"));
    if let Some(segments) = s.figure_segments {
        sf_ui::options_levels::set_installed_figure_segments(&[segments]);
    }
    options.no_scripts = !s.scripts;
    if let Some((x, y)) = s.hero {
        options.hero_at = Some(sf_game::Cell::new(x, y));
    }
    if let Some(spells) = &s.hero_spells {
        options.hero_spells = Some(spells.clone());
    }
    options.campaign_dir = s.campaigns.clone();
    // `set mods <dir>`: the run's mods root, before anything reads `mods.json` or a mod's
    // `sfsf/screens.json` (`sf_mod::mods_root`). Left alone when the scenario names none, so a
    // caller's `OPENFORCE_MODS_ROOT` (the suite's `# env` header) still stands.
    if let Some(root) = &s.mods {
        // MODREPO-01-76: `sf_mod::Inventory::to_list(root)` writes each path relative to the
        // root and `sf_mod::mods_root` makes a relative root absolute once, so a relative
        // `set mods` keeps its manifest, name, options and `sfsf/screens.json` without the
        // old `std::path::absolute` workaround (which hid a double join in sf-mod).
        std::env::set_var("OPENFORCE_MODS_ROOT", root);
    }
    // A relative map path is the corpus's (`map/campaign/001_liannon.map`).
    let resolve_map = |map: &std::path::Path| -> PathBuf {
        if map.is_absolute() || map.exists() {
            return map.to_path_buf();
        }
        let root = options
            .corpus
            .clone()
            .unwrap_or_else(|| options.install.clone());
        // Loose under the corpus or the install, else in a root's `map.ofpak`.
        let mut roots = vec![root.clone(), options.install.clone()];
        if let Some(gamedata) = sf_assets::GamedataDir::resolve() {
            roots.push(gamedata.root().to_path_buf());
        }
        sf_mod::MapSources::new(&roots)
            .find(&map.to_string_lossy())
            .unwrap_or_else(|| root.join(map))
    };
    // Resolved before either field is written: the closure borrows `options` while it runs.
    let map = s.map.as_deref().map(resolve_map);
    let start_map = s.start_map.as_deref().map(resolve_map);
    if let Some(map) = map {
        options.map = Some(map);
    }
    // `set start_map PATH`: the full game on that map at once, the same start `--start-map` runs.
    if let Some(map) = start_map {
        options.start_map = Some(map);
    }
}

/// The save root a scenario run writes into: `--save-dir` when the caller names one, else the run's
/// own folder (`<run root>/scenario-saves/<name>`, `shell/options.rs` asks the same question). The
/// folder is the run's own: a scenario never writes a player's save folder (WP-11).
pub fn run_save_root(
    cwd: &Path,
    run_dir: Option<&str>,
    explicit: Option<&str>,
    name: &str,
) -> R<PathBuf> {
    match explicit {
        Some(dir) if !dir.trim().is_empty() => Ok(PathBuf::from(dir)),
        _ => Ok(
            rundir::run_root(cwd, run_dir, "scenario-saves")?.join(rundir::safe_component(name))
        ),
    }
}

/// Whether a path climbs (`..`): a run clears only paths it built, never one that names its place
/// by going up (the text comparison `same_or_inside` makes does not resolve `..`).
fn climbs(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
}

/// The user's Documents folder, from the same variables the game's own save root is built from
/// (`saves::default_save_dir` uses `USERPROFILE`, else `HOME`, then `Documents`).
pub fn documents_folder() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    if home.is_empty() {
        return None;
    }
    Some(PathBuf::from(home).join("Documents"))
}

/// The folders of the machine's own that a scenario run must neither read nor clear: OpenForce's
/// save root (`saves::save_root(None, None)`, the same call the shell makes with no flag) and the
/// original's `Documents\SpellForce` beside it.
pub fn machine_save_folders() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(root) = crate::saves::save_root(None, None) {
        out.push(root);
    }
    if let Some(docs) = documents_folder() {
        out.push(docs.join("SpellForce"));
    }
    out
}

/// Whether `path` is one of the machine's save folders or lies inside one: compared with the
/// folders the shell itself resolves (OpenForce's save root, `Documents\SpellForce`), after
/// resolving links and junctions, and - as a catch-all for a redirected or another user's tree -
/// with a `Documents` part anywhere in it. A path that climbs and cannot be resolved may land in
/// one of them, so it counts as theirs too.
pub fn reads_machine_folder(path: &Path) -> bool {
    let resolved = match path.canonicalize() {
        Ok(real) => real,
        Err(_) if climbs(path) => return true,
        Err(_) => path.to_path_buf(),
    };
    machine_save_folders()
        .iter()
        .any(|folder| crate::saves::same_or_inside(&resolved, folder))
        || resolved.components().any(|c| {
            c.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case("documents")
        })
}

/// The folder a scenario run may clear of its own earlier saves: the run root [`run_save_root`]
/// built itself (no `--save-dir`), or an explicit `--save-dir` that lies under this run's
/// `target/`. `None` for anything else - the player's save folder is never a run's to clear,
/// whatever `--save-dir` says (WP-11 review: a run started in `Documents` with
/// `--save-dir Documents\OpenForce\SAVE` used to pass the guard).
pub fn clearable_save_root(
    cwd: &Path,
    run_dir: Option<&str>,
    explicit: Option<&str>,
    name: &str,
) -> R<Option<PathBuf>> {
    let given = run_save_root(cwd, run_dir, explicit, name)?;
    // A relative `--save-dir` is the caller's working directory, which the run was given as `cwd`.
    let root = if given.is_absolute() {
        given
    } else {
        cwd.join(given)
    };
    if climbs(&root) || reads_machine_folder(&root) {
        return Ok(None);
    }
    // Resolve links and junctions before the "inside the run tree" test: a junction inside
    // `target/` that points at the player's folder must not pass it either.
    let real = match root.canonicalize() {
        Ok(real) => real,
        // Not there (nothing to clear) or unreadable: never an error, but also nothing to clear.
        Err(_) => return Ok(None),
    };
    if reads_machine_folder(&real) {
        return Ok(None);
    }
    let allowed = match explicit {
        // An explicit root: only inside this run's `target/`.
        Some(dir) if !dir.trim().is_empty() => inside(cwd.join("target"), &real),
        // The run root: exactly the folder `run_save_root` built (links resolved).
        _ => {
            let built = rundir::run_root(cwd, run_dir, "scenario-saves")?
                .join(rundir::safe_component(name));
            built.canonicalize().is_ok_and(|built| built == real)
        }
    };
    Ok(allowed.then_some(real))
}

/// Whether `path` is `root` or lies below it, both resolved (`root` need not exist).
fn inside(root: PathBuf, path: &Path) -> bool {
    let root = root.canonicalize().unwrap_or(root);
    path == root || path.starts_with(&root)
}

/// Remove the `*.sav` files directly under `root` (the run's own save folder), returning how
/// many. The run's save root starts empty: a second run of a scenario must not meet the saves of
/// the run before (the save window would ask "overwrite?", a question the script did not ask for).
/// A folder that is not there holds nothing; a link or junction is never entered or deleted, and
/// the folder is not walked into at all (a run writes its saves in its own root, `char\` aside).
fn clear_saves(root: &Path) -> usize {
    let Ok(read) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in read.filter_map(Result::ok) {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() || !kind.is_file() {
            continue;
        }
        if is_save_file(&path) && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Play `scenario` in the window. `Err` when the window cannot open or the scenario fails.
///
/// With `session` (`--serve`, the settings the `hello` gave) a live playtest session:
/// the same driver, clock and input path, fed one request at a time instead of a script file. The
/// run dir then is the session's own folder (never cleared: a resumed session keeps its saves and
/// pictures), and the run ends when the player quits or the window closes.
pub fn run_with(
    args: &Args,
    scenario: Scenario,
    shell: &mut Shell,
    max_frames: Option<u64>,
    session: Option<(remote::Serve, Vec<String>)>,
) -> R<()> {
    // A scenario's captures repeat: the dialog portraits step on the game clock, not the wall's.
    crate::ingame::bustanim::DIALOG_WALL_CLOCK.store(false, std::sync::atomic::Ordering::Relaxed);
    let mode = match args.value("input").unwrap_or("inject") {
        "inject" => InputMode::Inject,
        "os" => InputMode::Os,
        other => {
            return Err(err(
                ErrorKind::Schema,
                format!("--input expects inject or os, got '{other}'"),
            ))
        }
    };
    // The input counters start at zero (kb-r63c item 2): a drag scenario expects one received
    // press per press sent, so the run's own clicks before the sweep must not be in the count.
    driver::reset_drag_presses();
    crate::ingame::reset_charwin_presses();
    // The clock (`docs/TESTING.md`): a scenario runs at a fixed number of ticks per frame unless
    // `--realtime` asks for the wall clock. OS input needs the wall clock, because the events
    // travel through the operating system and the message loop before the game sees them.
    let realtime = args.flag("realtime") || mode == InputMode::Os;
    let clock = if realtime {
        driver::Clock::Real
    } else {
        driver::Clock::Fixed
    };
    let cwd = std::env::current_dir()
        .map_err(|e| err(ErrorKind::Io, format!("no working directory: {e}")))?;
    let live = session.is_some();
    let out = if live {
        rundir::run_root(&cwd, args.value("run-dir"), "serve")?
    } else {
        rundir::run_root(&cwd, args.value("run-dir"), "scenarios")?
            .join(rundir::safe_component(&scenario.name))
    };
    // Stale pictures from an earlier run would read as this run's (a live session's folder is its
    // own and is kept).
    if !live && out.is_dir() {
        let _ = std::fs::remove_dir_all(&out);
    }
    rundir::ensure(&out)?;
    // A device error's crash file goes into this folder (no game log in a harness run).
    crate::crash::set_harness_dir(&out);
    // A panic of a scenario run or a live session writes `panic.txt` into the run folder, and
    // every new fault goes to `errors.jsonl` there (`crate::ledger`, PLAYTEST-005).
    crate::ledger::install_panic_hook(&out);
    // The run's own save root starts empty (WP-11): a second run of a scenario must not meet the
    // saves of the run before it, or the save window asks "overwrite?" - a question the script
    // does not ask. Only the root this run built (or an explicit `--save-dir` under its
    // `target/`) is ever cleared, and never a folder of the player's own.
    if let Some(root) = clearable_save_root(
        &cwd,
        args.value("run-dir"),
        args.value("save-dir"),
        &scenario.name,
    )?
    .filter(|_| !live)
    {
        let removed = clear_saves(&root);
        if removed > 0 {
            eprintln!(
                "scenario {}: cleared {removed} save(s) of an earlier run under {}",
                scenario.name,
                root.display()
            );
        }
    }
    // A save fixture starts the run's own save root from its `own/` part before the game reads a
    // list (`set save_fixture`, kb-r63c item 1). Seeded after the run folder is cleared, because
    // that root is usually inside it (`--save-dir <run-dir>/<name>/save`). The root is the
    // explicit `--save-dir` only: the player's fallback folder is never a fixture's to clear.
    if let Some(fixture) = &scenario.settings.save_fixture {
        let fixture = save_fixture_dir(fixture);
        let root =
            fixture_save_root(args.value("save-dir")).map_err(|e| err(ErrorKind::Schema, e))?;
        let note = seed_save_root(&fixture, &root)
            .map_err(|e| err(ErrorKind::Schema, format!("save fixture: {e}")))?;
        eprintln!("scenario: {note}");
    }
    apply_run_pins(&scenario, realtime, mode == InputMode::Inject);
    let options = WindowOptions {
        title: format!(
            "OpenForce {} {}",
            if live { "session" } else { "scenario" },
            scenario.name
        ),
        width: args.u32_of("width")?.unwrap_or(scenario.settings.window.0),
        height: args.u32_of("height")?.unwrap_or(scenario.settings.window.1),
        // `OPENFORCE_SCENARIO_WINDOWED=1` keeps a borderless review scenario in its own `set
        // window` size: a lane running next to others (or the lead's gate) does not allocate a
        // monitor-sized (4K) target set per game, which is what ran the GPU out of memory (r66).
        // Owner-facing 4K proof leaves it unset.
        fullscreen: scenario.settings.fullscreen
            && std::env::var_os("OPENFORCE_SCENARIO_WINDOWED")
                .is_none_or(|v| v.is_empty() || v == "0"),
    };
    let name = scenario.name.clone();
    let known = scenario.settings.known_failure.clone();
    // A warm process (`--warm <file>`, `docs/TESTING.md` "Warm runner"): this scenario is the
    // first of a batch, and the ones after it play in this same window and process, each from the
    // freshly loaded world (`run_warm_batch`). Without a batch file this is the ordinary
    // one-scenario-per-process run.
    let batch = match args.value("warm") {
        Some(file) => Some(read_warm_batch(Path::new(file), &name)?),
        None => None,
    };
    let mut driver = driver::Driver::new(shell, scenario, mode, clock, out);
    if let Some((serve, settings)) = session {
        driver = driver.serve(serve, settings);
    }
    if let Some(batch) = batch {
        // The scenarios after this one play in this window, from the freshly loaded world.
        let mut queue = batch.names;
        if !queue.is_empty() {
            queue.remove(0);
        }
        let run_root = rundir::run_root(&cwd, args.value("run-dir"), "scenarios")?;
        // The batch's scenarios clear their own save roots, beside every run's `--save-dir`
        // (`target/scenario-runs/<name>/save`), the same rule as a cold run's.
        let save_dir = args
            .value("save-dir")
            .map(|d| {
                PathBuf::from(d)
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from(d))
            })
            .unwrap_or_else(|| run_root.clone());
        driver = driver.warm_batch(queue, mode, run_root, save_dir);
    }
    let report = run_live(&Scene::empty(), &options, &mut driver, max_frames)?;
    sf_render::set_frame_tick_budget(0);
    set_remote_idle(false);
    // A warm batch's own log is written per scenario (`write_first_log` for the one this process
    // started with); an ordinary run writes it here.
    // A warm batch's first scenario wrote its own log when the batch moved on (`out` is the last
    // scenario's folder by now); the last one's log is this one.
    let _ = driver.write_first_log(&report.adapter, report.frames_presented);
    let log = driver
        .write_log(&report.adapter, report.frames_presented)
        .map_err(|e| err(ErrorKind::Io, e))?;
    let outcome = driver.outcome();
    match (&outcome, &known) {
        (Ok(()), None) => eprintln!(
            "scenario {name}: PASS ({} frames, {}); log {}",
            report.frames_presented,
            mode.name(),
            log.display()
        ),
        (Ok(()), Some(k)) => eprintln!(
            "scenario {name}: FIXED: it passes but is marked known_failure ({k}); drop the mark; log {}",
            log.display()
        ),
        (Err(why), Some(k)) => {
            eprintln!(
                "scenario {name}: KNOWN FAILURE ({k}): {why}; log {}",
                log.display()
            );
        }
        (Err(why), None) => eprintln!("scenario {name}: FAIL: {why}; log {}", log.display()),
    }
    // A warm batch: the scenarios this process played after the first one, printed as the cold
    // runner prints its own, and the batch's own summary line (a failure there fails the process
    // too, so the cold runner's per-scenario verdicts stay true).
    let mut warm_failed = false;
    if let Some(summary) = driver.warm_summary() {
        for line in summary.lines() {
            eprintln!("scenario: {line}");
        }
        warm_failed = summary.lines().any(|l| l.starts_with("[warm] FAIL"));
    }
    let result =
        outcome.map_err(|why| err(ErrorKind::Schema, format!("scenario {name} failed: {why}")));
    if warm_failed {
        return result.and(Err(err(
            ErrorKind::Schema,
            "a warm scenario failed (its own line names it and the log has the steps)",
        )));
    }
    result
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    thread_local! {
        /// The scenario folder this thread's `scenarios_dir` answers, ahead of
        /// `OPENFORCE_SCENARIOS` (`None`: the variable and the fallbacks decide).
        pub(super) static THREAD_SCENARIOS: std::cell::RefCell<Option<PathBuf>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Names the scenario folder for this test's thread alone; dropped (also on a failure), the
    /// thread reads `OPENFORCE_SCENARIOS` again.
    struct ScenariosForThisThread;

    impl ScenariosForThisThread {
        fn set(dir: &Path) -> Self {
            THREAD_SCENARIOS.with(|d| *d.borrow_mut() = Some(dir.to_path_buf()));
            ScenariosForThisThread
        }
    }

    impl Drop for ScenariosForThisThread {
        fn drop(&mut self) {
            THREAD_SCENARIOS.with(|d| *d.borrow_mut() = None);
        }
    }

    /// weather25r: the rain's fall and its rings are functions of the water clock alone, so a run
    /// asked for with `--realtime` must not pin it; every other run keeps the golden second.
    #[test]
    fn a_realtime_run_lets_the_rain_fall() {
        assert!(!pins_water_clock(true));
        assert!(pins_water_clock(false));
    }

    /// SAVE-01-79: a pinned run stamps a save from the scenario clock (a fixed start
    /// plus the sim's seconds at 10 Hz), so two runs of one script write the same date; a played
    /// game keeps the system clock.
    #[test]
    fn a_pinned_run_stamps_saves_from_the_scenario_clock() {
        assert_eq!(save_time_at(true, 0), SAVE_CLOCK_START);
        assert_eq!(save_time_at(true, 12), SAVE_CLOCK_START + 1);
        assert_eq!(save_time_at(true, 1234), SAVE_CLOCK_START + 123);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as u32);
        let stamp = save_time_at(false, 0);
        assert!(
            stamp.abs_diff(now) <= 1,
            "a played game keeps the system clock: {stamp} vs {now}"
        );
    }

    /// Every shipped scenario parses and has something to do: a typo in a script is caught here,
    /// without a window or an install.
    #[test]
    fn the_shipped_scenarios_parse() {
        let mut count = 0;
        for entry in std::fs::read_dir(scenarios_dir()).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("scn") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap();
            let scenario = Scenario::parse(name, &source).unwrap_or_else(|e| panic!("{e}"));
            assert!(!scenario.steps.is_empty(), "{name} has no steps");
            count += 1;
        }
        assert!(count >= 5, "only {count} scenarios shipped");
    }

    /// The folder `cargo xtask scenarios` names in `OPENFORCE_SCENARIOS` is the one the game reads
    /// a bare scenario name from, before any folder beside or above its own exe: a suite built
    /// into another checkout's target directory played that tree's old scripts (43 false
    /// failures and every new scenario "not found").
    #[test]
    fn a_named_scenario_folder_wins_over_the_exe_tree() {
        let dir = std::env::temp_dir().join(format!("openforce-scenarios-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("warmfolderprobe.scn");
        std::fs::write(&file, "set window 320 200\nwait 1f\n").unwrap();
        // The folder is named for this test's thread alone: the environment is the whole test
        // process's, and `the_shipped_scenarios_parse` read this one-file folder when it ran
        // while the variable was set (flake48).
        let _named = ScenariosForThisThread::set(&dir);
        let resolved = scenarios_dir();
        let loaded = load(
            &Args::parse(&[
                "run".to_string(),
                "--scenario".to_string(),
                "warmfolderprobe".to_string(),
            ])
            .expect("the arguments parse"),
        )
        .expect("the scenario reads")
        .expect("it was named");
        assert_eq!(resolved, dir);
        let scenario = loaded;
        assert_eq!(scenario.name, "warmfolderprobe");
        assert_eq!(scenario.steps.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SCN-DIR: a review exe copied straight into `<worktree>/target/` (one level shallower than
    /// `target/<profile>/openforce.exe`) reads **its own** worktree's scenarios, not the checkout
    /// above it: every ancestor is tried, nearest first.
    #[test]
    fn a_review_exe_in_target_reads_its_own_worktrees_scenarios() {
        let base = std::env::temp_dir().join(format!("openforce-scn-roots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let checkout = base.join("checkout");
        let tree = checkout.join(".claude").join("worktrees").join("lane");
        let own = tree.join("apps").join("openforce").join("scenarios");
        let above = checkout.join("apps").join("openforce").join("scenarios");
        for dir in [&own, &above] {
            std::fs::create_dir_all(dir).unwrap();
        }
        // The exe sits directly in the worktree's target folder.
        let target = tree.join("target");
        let roots = scenario_roots(Some(&target), None);
        let beside = target.join("scenarios");
        assert_eq!(
            roots.first(),
            Some(&beside),
            "scenarios beside the exe is tried first"
        );
        assert_eq!(
            roots.iter().find(|p| p.is_dir()),
            Some(&own),
            "the exe's own tree comes before the checkout above it"
        );
        // `target/<profile>/openforce.exe` finds the same tree.
        let profile = target.join("debug");
        assert_eq!(
            scenario_roots(Some(&profile), None)
                .iter()
                .find(|p| p.is_dir()),
            Some(&own)
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// harness-r68, WP-11: a scenario run reads the install's shipped saves and its own save root
    /// and nothing under `Documents`. The machine's own files are what made a save list (and its
    /// capture) differ between machines; a scenario with other saves names a fixture. (The real
    /// wiring is `shell::options::tests`, which takes a shell through it.)
    #[test]
    fn a_scenario_run_reads_no_folder_of_the_machine() {
        let install = Path::new("C:/SpellForce Platinum");
        let sources = default_save_sources(install);
        assert_eq!(sources, vec![install.join("save")]);
        for dir in &sources {
            assert!(
                !reads_machine_folder(dir),
                "a scenario run must not list a folder of the machine's own: {}",
                dir.display()
            );
        }
        // The machine's folders are the two the shell itself resolves, and their interiors.
        let machine = machine_save_folders();
        assert!(!machine.is_empty(), "no Documents folder on this machine?");
        for folder in &machine {
            assert!(reads_machine_folder(folder));
            assert!(reads_machine_folder(&folder.join("sub")));
        }
        assert!(reads_machine_folder(Path::new(
            "C:/Users/x/Documents/OpenForce/SAVE"
        )));
        assert!(!reads_machine_folder(Path::new(
            "C:/dev/rust/target/run/save"
        )));
        // A path that climbs may land in one, so it counts as the machine's too.
        assert!(reads_machine_folder(Path::new(
            "run/../../Documents/OpenForce"
        )));
    }

    /// harness-r68, WP-11 (review): the run's own save root starts empty, so a second run of a
    /// scenario does not meet the saves of the run before it (the save window would ask
    /// "overwrite?"). Only `*.sav` files directly under that root go; a link is not followed, and
    /// a root the run did not build - the player's folders, a `..` path, a junction, an explicit
    /// `--save-dir` outside `target/` - is never cleared.
    #[test]
    fn the_runs_save_root_starts_empty_and_never_a_players() {
        let base = rust_root()
            .join("target")
            .join("harness-r68")
            .join("clear-saves");
        let _ = std::fs::remove_dir_all(&base);
        let cwd = base.join("cwd");
        let root = cwd.join("target").join("run").join("scenario");
        std::fs::create_dir_all(root.join("char")).unwrap();
        std::fs::write(root.join("Hero~A.SAV"), "save").unwrap();
        std::fs::write(root.join("char").join("Hero~B.sav"), "save").unwrap();
        std::fs::write(root.join("notes.txt"), "not a save").unwrap();
        // A file the run's own root holds stays; nothing under a subfolder is walked into.
        assert_eq!(clear_saves(&root), 1);
        assert!(!root.join("Hero~A.SAV").exists());
        assert!(root.join("char").join("Hero~B.sav").is_file());
        assert!(root.join("notes.txt").is_file());
        // A folder that is not there holds nothing, and clearing it is not an error.
        assert_eq!(clear_saves(&cwd.join("missing")), 0);

        // The root the run builds itself is clearable; an explicit one only under its `target/`.
        let run_dir = Some("target/run");
        let built = clearable_save_root(&cwd, run_dir, None, "scenario").unwrap();
        assert_eq!(built, Some(root.canonicalize().unwrap()));
        let explicit = "target/run/scenario/save";
        std::fs::create_dir_all(cwd.join(explicit)).unwrap();
        assert!(
            clearable_save_root(&cwd, run_dir, Some(explicit), "scenario")
                .unwrap()
                .is_some()
        );
        // A `--save-dir` that climbs, or that names a place outside `target/`, is refused.
        assert!(
            clearable_save_root(&cwd, run_dir, Some("target/../../Documents/OpenForce"), "x")
                .unwrap()
                .is_none()
        );
        assert!(
            clearable_save_root(&cwd, run_dir, Some("elsewhere/save"), "scenario")
                .unwrap()
                .is_none()
        );
        // The player's folders are refused even when they lie under the run tree by name.
        let player = crate::saves::save_root(None, None);
        if let Some(player) = player {
            let dir = cwd.join(&player).to_string_lossy().to_string();
            assert!(
                clearable_save_root(&cwd, run_dir, Some(&dir), "x")
                    .unwrap()
                    .is_none(),
                "the player's save root {} is never cleared",
                player.display()
            );
        }
        // A junction inside the run tree that leads to the player's folder is not cleared either
        // (`mklink /J` needs no admin on Windows and NTFS; where it cannot be made the step says
        // so and is skipped).
        let player_dir = base.join("player").join("SAVE");
        std::fs::create_dir_all(&player_dir).unwrap();
        std::fs::write(player_dir.join("Player~1.sav"), "player").unwrap();
        let link = cwd.join("target").join("run").join("junction");
        if win_junction(&player_dir, &link) {
            assert!(
                clearable_save_root(&cwd, run_dir, Some(&link.to_string_lossy()), "x")
                    .unwrap()
                    .is_none(),
                "a junction that leads to the player's folder is never cleared"
            );
            // And the save inside it is still there.
            assert!(player_dir.join("Player~1.sav").is_file());
        } else {
            eprintln!("junction check skipped: mklink /J is not available here");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Make `link` a directory junction to `target` (`mklink /J`, no admin needed); `false` when
    /// the host cannot (another platform, or a filesystem without junctions).
    #[cfg(windows)]
    fn win_junction(target: &Path, link: &Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    #[cfg(not(windows))]
    fn win_junction(_target: &Path, _link: &Path) -> bool {
        false
    }

    /// kb-r63c item 1: a fixture run without `--save-dir` is refused. The r63b attempt fell back
    /// to the game's save root (the player's own folder) and cleared every `*.sav` in it.
    #[test]
    fn a_save_fixture_run_needs_an_explicit_save_dir() {
        let refused = fixture_save_root(None).unwrap_err();
        assert!(
            refused.contains("--save-dir") && refused.contains("player's save folder"),
            "the refusal says what is missing and why: {refused}"
        );
        assert_eq!(
            fixture_save_root(Some("target/scenario-runs/x/save")).unwrap(),
            PathBuf::from("target/scenario-runs/x/save")
        );
    }

    /// kb-r63c item 1: a save root outside `target/` is refused before a single file is removed,
    /// so the player's save folder cannot be cleared even if a scenario names it.
    #[test]
    fn a_save_fixture_refuses_a_save_root_outside_target() {
        let fixture = rust_root().join("target").join("kb-r63c").join("refusal");
        let own = fixture.join("own");
        // The path must be outside `target/`; `%TEMP%` now sits under it when a build slot runs
        // (xtask/src/buildslot.rs sets TMP/TEMP to `<target>/tmp`), so fall back to the tree's
        // parent, which is outside `target/` by construction.
        let temp = std::env::temp_dir();
        let base = if temp.starts_with(rust_root().join("target")) {
            rust_root()
                .parent()
                .map_or_else(|| temp.clone(), Path::to_path_buf)
        } else {
            temp
        };
        let outside = base.join(format!(
            "openforce-save-root-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(own.join("Fixture~1.sav"), "fixture").unwrap();
        std::fs::write(outside.join("Player~1.sav"), "the player's save").unwrap();
        let refused = seed_save_root(&fixture, &outside).unwrap_err();
        assert!(
            refused.contains("outside target/"),
            "the refusal names the rule: {refused}"
        );
        assert!(
            outside.join("Player~1.sav").is_file(),
            "nothing was cleared outside target/"
        );
        let _ = std::fs::remove_dir_all(&outside);
        // Only this test's own folder: the tests run in parallel and share `target/kb-r63c`.
        let _ = std::fs::remove_dir_all(&fixture);
    }

    /// kb-r63c item 1: a root under `target/` is seeded - its old saves go, the fixture's files
    /// (folders kept) come in.
    #[test]
    fn a_save_fixture_seeds_the_runs_own_saves() {
        let base = rust_root().join("target").join("kb-r63c").join("seed");
        let fixture = base.join("fixture");
        let root = base.join("run").join("save");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(fixture.join("own").join("char")).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(fixture.join("own").join("ZZDelete~1.sav"), "new").unwrap();
        std::fs::write(
            fixture.join("own").join("char").join("ZZDelete~C.sav"),
            "char",
        )
        .unwrap();
        std::fs::write(root.join("Old~1.sav"), "old").unwrap();
        std::fs::write(root.join("notes.txt"), "keep").unwrap();
        let note = seed_save_root(&fixture, &root).unwrap();
        assert!(note.contains("2 file(s) copied"), "{note}");
        assert!(root.join("ZZDelete~1.sav").is_file());
        assert!(root.join("char").join("ZZDelete~C.sav").is_file());
        assert!(!root.join("Old~1.sav").exists(), "an old save is replaced");
        assert!(root.join("notes.txt").is_file(), "only saves are cleared");
        let _ = std::fs::remove_dir_all(&base);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The game's timing probes (ours, perf-r38; `--stress`): the sim's stages through
//! [`sf_game::probe`], and the named spans of a drawn frame.
//!
//! Both are off unless a benchmark turns them on, and neither touches the world: the sim
//! stage hook only reads the clock, the frame laps only push a number.

use sf_game::probe::Stage;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Instant;

#[derive(Default)]
struct SimRecord {
    stack: Vec<(Stage, Instant)>,
    /// Each stage's exclusive milliseconds (a nested stage's time is not its parent's).
    totals: BTreeMap<Stage, f64>,
    /// How often each stage was entered.
    calls: BTreeMap<Stage, u32>,
}

struct FrameRecord {
    last: Instant,
    spans: Vec<(&'static str, f64)>,
}

thread_local! {
    static SIM: RefCell<SimRecord> = RefCell::new(SimRecord::default());
    static FRAME: RefCell<Option<FrameRecord>> = const { RefCell::new(None) };
}

fn ms(from: Instant, to: Instant) -> f64 {
    to.saturating_duration_since(from).as_secs_f64() * 1000.0
}

fn sim_hook(stage: Stage, enter: bool) {
    let now = Instant::now();
    SIM.with(|r| {
        let mut r = r.borrow_mut();
        if enter {
            if let Some(&(top, since)) = r.stack.last() {
                *r.totals.entry(top).or_insert(0.0) += ms(since, now);
            }
            r.stack.push((stage, now));
            *r.calls.entry(stage).or_insert(0) += 1;
        } else {
            if let Some((top, since)) = r.stack.pop() {
                *r.totals.entry(top).or_insert(0.0) += ms(since, now);
            }
            if let Some(top) = r.stack.last_mut() {
                top.1 = now;
            }
        }
    });
}

thread_local! {
    static TICK_PARTS: RefCell<(u32, BTreeMap<&'static str, f64>)> =
        const { RefCell::new((0, BTreeMap::new())) };
}

thread_local! {
    static TICK_LAST: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Start the lap clock of the tick profile (the laps inside `post_tick` read it).
pub fn lap_reset() {
    TICK_LAST.with(|l| l.set(Some(Instant::now())));
}

/// `OPENFORCE_TICK_PROFILE=<n>`: the headless `Shell::tick` adds each part's milliseconds, and
/// every `n` ticks one line with the parts and the sim's stages goes to stderr (testspeed28b).
/// Unset costs one cached lookup per tick.
pub fn tick_profile_every() -> Option<u32> {
    static N: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        let n = std::env::var("OPENFORCE_TICK_PROFILE")
            .ok()?
            .parse::<u32>()
            .ok()?;
        Some(n.max(1))
    })
}

/// Add the time since `since` to the tick part `name` and return the new instant.
pub fn tick_part(name: &'static str, since: Instant) -> Instant {
    let now = Instant::now();
    TICK_PARTS.with(|p| *p.borrow_mut().1.entry(name).or_insert(0.0) += ms(since, now));
    now
}

/// One finished tick: print and clear the sums every `every` ticks.
pub fn tick_done(every: u32) {
    // The sim's stage hook is per thread: switch it on for the thread that ticks.
    thread_local! { static HOOKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    if !HOOKED.with(|h| h.replace(true)) {
        start_sim();
    }
    let line = TICK_PARTS.with(|p| {
        let mut p = p.borrow_mut();
        p.0 += 1;
        if p.0 % every != 0 {
            return None;
        }
        let parts = std::mem::take(&mut p.1);
        Some((p.0, parts))
    });
    if let Some((n, parts)) = line {
        let (stages, calls) = take_sim();
        let fmt = |m: Vec<(String, f64)>| {
            m.into_iter()
                .map(|(k, v)| format!("{k} {:.1}", v / f64::from(every)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        eprintln!(
            "tickprofile: tick {n}, ms per tick: parts [{}] sim stages [{}] (stage calls {})",
            fmt(parts.into_iter().map(|(k, v)| (k.to_string(), v)).collect()),
            fmt(stages
                .into_iter()
                .map(|(k, v)| (k.name().to_string(), v))
                .collect()),
            calls.values().sum::<u32>()
        );
    }
}

/// Measure the sim's stages on this thread from now on.
pub fn start_sim() {
    SIM.with(|r| *r.borrow_mut() = SimRecord::default());
    sf_game::probe::set_hook(Some(sim_hook));
}

/// The stages' exclusive milliseconds and entries since the last take (and keep measuring).
pub fn take_sim() -> (BTreeMap<Stage, f64>, BTreeMap<Stage, u32>) {
    SIM.with(|r| {
        let mut r = r.borrow_mut();
        (std::mem::take(&mut r.totals), std::mem::take(&mut r.calls))
    })
}

/// The stages' cumulative milliseconds since the last take, without taking them. The
/// slow-tick attribution (PERF-01-FRAME) diffs two peeks around the work it measures;
/// a peek does not disturb the longrun's sums.
pub fn peek_sim() -> BTreeMap<&'static str, f64> {
    SIM.with(|r| {
        r.borrow()
            .totals
            .iter()
            .map(|(stage, ms)| (stage.name(), *ms))
            .collect()
    })
}

/// Stop measuring the sim.
pub fn stop_sim() {
    sf_game::probe::set_hook(None);
}

/// Start recording a frame's spans.
pub fn begin_frame() {
    FRAME.with(|f| {
        *f.borrow_mut() = Some(FrameRecord {
            last: Instant::now(),
            spans: Vec::new(),
        });
    });
}

/// Close the span `name` of the frame being recorded (nothing when none is).
pub fn lap(name: &'static str) {
    if tick_profile_every().is_some() {
        let now = Instant::now();
        TICK_LAST.with(|l| {
            if let Some(since) = l.replace(Some(now)) {
                TICK_PARTS.with(|p| *p.borrow_mut().1.entry(name).or_insert(0.0) += ms(since, now));
            }
        });
    }
    FRAME.with(|f| {
        if let Some(rec) = f.borrow_mut().as_mut() {
            let now = Instant::now();
            rec.spans.push((name, ms(rec.last, now)));
            rec.last = now;
        }
    });
}

/// The recorded frame's spans; recording stops.
pub fn end_frame() -> Vec<(&'static str, f64)> {
    FRAME.with(|f| f.borrow_mut().take().map(|r| r.spans).unwrap_or_default())
}

/// What the HUD's repaints did since the last report (perf15, OWNER-5): every whole-picture
/// repaint by what caused it, every partial repaint by the zones it covered, each with its count
/// and its milliseconds. Printed by [`LongRun::report`] as one `hudstats` line.
#[derive(Default)]
struct HudRecord {
    full: BTreeMap<String, (u32, f64)>,
    partial: BTreeMap<String, (u32, f64)>,
}

thread_local! {
    static HUD: RefCell<HudRecord> = RefCell::new(HudRecord::default());
}

/// A whole-picture HUD repaint caused by `why` (a call site or a changed key), taking `ms`.
pub fn hud_full(why: &str, ms: f64) {
    if !profiling() {
        return;
    }
    HUD.with(|h| {
        let mut h = h.borrow_mut();
        let e = h.full.entry(why.to_string()).or_insert((0, 0.0));
        e.0 += 1;
        e.1 += ms;
    });
}

/// A partial HUD repaint of `zones` (the zone names joined), taking `ms`.
pub fn hud_partial(zones: &str, ms: f64) {
    if !profiling() {
        return;
    }
    HUD.with(|h| {
        let mut h = h.borrow_mut();
        let e = h.partial.entry(zones.to_string()).or_insert((0, 0.0));
        e.0 += 1;
        e.1 += ms;
    });
}

/// The HUD counters as a `hudstats` line body, and start over.
fn take_hud() -> Option<String> {
    HUD.with(|h| {
        let h = std::mem::take(&mut *h.borrow_mut());
        if h.full.is_empty() && h.partial.is_empty() {
            return None;
        }
        let list = |m: &BTreeMap<String, (u32, f64)>| {
            m.iter()
                .map(|(k, (n, ms))| format!("{{{k}}} x{n} {ms:.2}ms"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        Some(format!(
            "full {} | partial {}",
            list(&h.full),
            list(&h.partial)
        ))
    })
}

/// The long-run probe (`OPENFORCE_PROFILE=1`, ours, perf2-r39; owner finding I9): the live
/// game's per-frame laps and per-tick stages, summed and printed every two seconds of wall time
/// together with the sizes the caller reports (collections that could grow over a session).
pub struct LongRun {
    since: Instant,
    frames: u32,
    ticks: u32,
    step_ms: f64,
    frame_ms: f64,
    laps: BTreeMap<&'static str, f64>,
    /// Counts summed over the frames (reported per frame).
    counts: BTreeMap<&'static str, usize>,
    /// Whether the sim hook is installed: on the first frame, on the thread that steps the
    /// world (a game is built on the loader's thread).
    hooked: bool,
}

/// A named stopwatch over the steps of one job of the load: each [`Laps::done`] prints
/// `profile: <job>, <step> <ms>` under `OPENFORCE_PROFILE`.
pub struct Laps {
    job: &'static str,
    since: Instant,
}

impl Laps {
    pub fn new(job: &'static str) -> Self {
        Self {
            job,
            since: Instant::now(),
        }
    }

    /// The step that just ended.
    pub fn done(&mut self, step: &str) {
        let now = Instant::now();
        if profiling() {
            eprintln!(
                "profile: {}, {step} {:.1} ms",
                self.job,
                ms(self.since, now)
            );
        }
        #[cfg(feature = "mem-count")]
        crate::mem_probe::mark(&format!("{} {step}", self.job));
        self.since = Instant::now();
    }
}

/// Whether `OPENFORCE_PROFILE` asks for the long-run probe (read once).
pub fn profiling() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OPENFORCE_PROFILE").is_some())
}

/// Whether `OPENFORCE_MENU_TIMING` asks for a line per menu event and frame (ours, J6): the
/// frame time around a click, so the click's blocking work can be read off a scenario's log.
pub fn menu_timing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OPENFORCE_MENU_TIMING").is_some())
}

impl Default for LongRun {
    fn default() -> Self {
        Self::new()
    }
}

impl LongRun {
    pub fn new() -> Self {
        Self {
            since: Instant::now(),
            frames: 0,
            ticks: 0,
            step_ms: 0.0,
            frame_ms: 0.0,
            laps: BTreeMap::new(),
            counts: BTreeMap::new(),
            hooked: false,
        }
    }

    /// Install the sim hook on this thread (the one that steps the world), once.
    pub fn hook(&mut self) {
        if !self.hooked {
            self.hooked = true;
            start_sim();
        }
    }

    /// One frame: `ticks` sim ticks took `step_ms`, the drawing's laps are `laps`.
    pub fn frame(&mut self, ticks: u32, step_ms: f64, laps: &[(&'static str, f64)]) {
        #[cfg(feature = "alloc-count")]
        crate::alloc_count::enable();
        self.frames += 1;
        self.ticks += ticks;
        self.step_ms += step_ms;
        for (name, ms) in laps {
            *self.laps.entry(name).or_insert(0.0) += ms;
            self.frame_ms += ms;
        }
    }

    /// The window's late ask of a frame: `posed` of the `held` poses were drawn, in `ms`.
    pub fn late(&mut self, ms: f64, posed: usize, held: usize) {
        *self.laps.entry("late_pose").or_insert(0.0) += ms;
        self.frame_ms += ms;
        *self.counts.entry("late.posed").or_insert(0) += posed;
        *self.counts.entry("late.held").or_insert(0) += held;
    }

    /// Whether two seconds passed since the last report.
    pub fn due(&self) -> bool {
        self.since.elapsed().as_secs_f64() >= 2.0
    }

    /// Print the report (`tick` is the sim's, `sizes` the caller's counts) and start over.
    pub fn report(&mut self, tick: u64, sizes: &[(&'static str, usize)]) {
        let (stages, _) = take_sim();
        let frames = f64::from(self.frames.max(1));
        let ticks = f64::from(self.ticks.max(1));
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut line = format!(
            "longrun tick {tick} at {unix}: {} frames {} ticks in {:.2} s; per frame draw {:.2} ms [",
            self.frames,
            self.ticks,
            self.since.elapsed().as_secs_f64(),
            self.frame_ms / frames
        );
        for (name, ms) in &self.laps {
            line.push_str(&format!(" {name} {:.2}", ms / frames));
        }
        let sim: f64 = stages.values().sum();
        line.push_str(&format!(
            " ]; per tick step {:.2} ms (sim {:.2}, app+scripts {:.2}) [",
            self.step_ms / ticks,
            sim / ticks,
            (self.step_ms - sim).max(0.0) / ticks
        ));
        for (stage, ms) in &stages {
            line.push_str(&format!(" {} {:.2}", stage.name(), ms / ticks));
        }
        line.push_str(" ]; per frame");
        for (name, n) in &self.counts {
            line.push_str(&format!(" {name} {:.1}", *n as f64 / frames));
        }
        line.push_str("; sizes");
        for (name, n) in sizes {
            line.push_str(&format!(" {name}={n}"));
        }
        eprintln!("{line}");
        if let Some(hud) = take_hud() {
            eprintln!("hudstats {hud}");
        }
        #[cfg(feature = "alloc-count")]
        eprintln!("allocprof {}", crate::alloc_count::report(self.frames));
        *self = Self {
            since: Instant::now(),
            frames: 0,
            ticks: 0,
            step_ms: 0.0,
            frame_ms: 0.0,
            laps: BTreeMap::new(),
            counts: BTreeMap::new(),
            hooked: true,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_stages_are_counted_exclusively_and_laps_only_while_recording() {
        start_sim();
        {
            let _outer = sf_game::probe::span(Stage::Figures);
            let _inner = sf_game::probe::span(Stage::Path);
        }
        stop_sim();
        let (totals, calls) = take_sim();
        assert_eq!(calls.get(&Stage::Path), Some(&1));
        assert!(totals.contains_key(&Stage::Figures) && totals.contains_key(&Stage::Path));
        lap("ignored");
        begin_frame();
        lap("a");
        let spans = end_frame();
        assert_eq!(spans.len(), 1);
        assert!(end_frame().is_empty());
    }
}

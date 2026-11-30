// SPDX-License-Identifier: GPL-3.0-or-later
//! How long each stage takes: the weights of the overall bar and the estimated time left.
//!
//! # The record
//!
//! `<location>/openforce-setup-timings.json` keeps, per stage and the setting that changes its
//! cost (`textures:x4`, `models`, ...), the wall time of its earlier finished runs (a running
//! average, the latest run weighted half). A stage with no record uses its default
//! ([`crate::job::StageId::default_seconds`], measured on the owner's install, 11-08).
//!
//! # The work and its rate
//!
//! The HD source upscale is the one stage whose cost follows neither a file count nor a recorded
//! wall time: it runs on the GPU through Real-ESRGAN, and one texture's cost follows its **input
//! texels** (a 1024² ground costs a thousand 32² props). The converter therefore reports the work
//! of the pass in input megapixels ([`crate::job::StageWork`]), and this module measures the rate
//! the running stage actually reaches: an [`Rate`], an exponential moving average of input Mpx/s
//! that starts from a conservative prior ([`upscale_prior`]) and takes the stage's own first
//! weighed interval whole. A stage that counts items instead (the faces, the cutscenes) gets a
//! [`Pace`] from its fraction - the same average and stall rule.
//!
//! # The estimate
//!
//! Two estimates of the time left, blended by how far the run has come:
//!
//! * **from the record**: each lane's remaining seconds (a stage's recorded time times the part
//!   of it still to do) - for a stage that measures its work, the work left at its measured rate
//!   instead ([`StageCost::left`]); the GPU lane on its own and the CPU stages shared over their
//!   workers; the run ends when the slower lane does;
//! * **from this run**: the elapsed time times what is left over what is done, the done part
//!   weighted by the record. This is only used for stages that measure nothing better.
//!
//! Early on the record speaks (this run has measured little); near the end this run does (the
//! record cannot know that most files were already current). A stage that measures its own
//! remainder is believed as it is: a stall (a busy GPU, a paused tool) must not inflate the time
//! left, and the elapsed/done ratio would.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The record's file name in the install location.
pub const TIMINGS_FILE: &str = "openforce-setup-timings.json";

/// Input megapixels of a retail install's HD sources: what the bar and the estimate start from
/// when nothing has been measured yet. Counted on the owner's install (2026-11-23): 4,623 stems,
/// 1,152.0 Mpx of `texture/*.dds|.tga`, terrain levels collapsed to their largest (the plan's
/// rule), so the same set the upscale makes.
pub const RETAIL_INPUT_MPX: f64 = 1150.0;

/// The upscaler's prior rate on the GPU, input Mpx/s: the owner's own run of the 4,666 HD sources
/// on an RX 7800 XT took about 3.9 h, i.e. 1,150 Mpx / 14,040 s.
pub const GPU_MPX_PER_S: f64 = 0.08;

/// The parallel Lanczos filter's prior rate, **output** Mpx/s (`assets_convert`'s upscale probe,
/// upscale17, on the machine's threads).
pub const CPU_OUTPUT_MPX_PER_S: f64 = 11.0;

/// The prior rate of an upscale, in input Mpx/s: the GPU figure above, or the CPU filter's output
/// rate divided by `factor`² (one input texel becomes `factor`² output texels).
pub fn upscale_prior(gpu: bool, factor: u32) -> f64 {
    if gpu {
        GPU_MPX_PER_S
    } else {
        CPU_OUTPUT_MPX_PER_S / f64::from(factor.clamp(1, 8)).powi(2)
    }
}

/// How much work a sample of a rate must weigh before it moves it: one texture of a modest
/// 512² (0.26 Mpx) is too small a measurement, a batch of 128 textures is plenty.
pub const SAMPLE_MPX: f64 = 1.0;

/// A sample slower than this multiple of the current rate is a stall, not a slower machine.
const STALL_FACTOR: f64 = 4.0;

/// The number of samples whose running mean the rate keeps before it is an EMA of 1/`SAMPLES`.
const SAMPLES: f64 = 8.0;

/// One stage's record.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    /// The running average, seconds.
    pub seconds: f64,
    /// How many finished runs it averages.
    pub runs: u32,
}

/// The record.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Timings {
    pub stages: BTreeMap<String, Entry>,
}

impl Timings {
    pub fn path(location: &Path) -> PathBuf {
        location.join(TIMINGS_FILE)
    }

    /// The record in `location` (none yet: empty).
    pub fn load(location: &Path) -> Timings {
        std::fs::read_to_string(Self::path(location))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, location: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(Self::path(location), text)
    }

    /// The recorded seconds of `key`, if any.
    pub fn seconds(&self, key: &str) -> Option<f64> {
        self.stages
            .get(key)
            .filter(|e| e.runs > 0 && e.seconds.is_finite())
            .map(|e| e.seconds)
    }

    /// Add one finished run of `key`.
    pub fn add(&mut self, key: &str, seconds: f64) {
        let entry = self.stages.entry(key.to_string()).or_default();
        entry.seconds = if entry.runs == 0 {
            seconds
        } else {
            0.5 * entry.seconds + 0.5 * seconds
        };
        entry.runs = entry.runs.saturating_add(1);
    }
}

/// The work of a stage that measures it, in input megapixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Work {
    /// How much of the work the stage reports done.
    pub done_mpx: f64,
    /// The whole work the stage planned (only the stale/missing sources of an upscale).
    pub total_mpx: f64,
}

impl Work {
    /// Whether the stage has told what its work is.
    pub fn is_known(&self) -> bool {
        self.total_mpx.is_finite() && self.total_mpx > 0.0
    }

    /// The work still to do.
    pub fn left_mpx(&self) -> f64 {
        if !self.is_known() {
            return 0.0;
        }
        (self.total_mpx - self.done_mpx).clamp(0.0, self.total_mpx)
    }
}

/// The measured rate of a stage's work: an exponential moving average of input Mpx/s.
///
/// It starts from a conservative prior and takes the first weighed interval whole (the stage's
/// own measurement beats any earlier number), then smooths: the running mean of the first
/// [`SAMPLES`] intervals, an EMA of 1/[`SAMPLES`] after, so an early outlier washes out and a
/// real change of speed is followed within a few intervals. An interval below [`SAMPLE_MPX`]
/// waits for more work, so one line per texture is as good as one per batch.
#[derive(Clone, Debug, PartialEq)]
pub struct Rate {
    prior: f64,
    mpx_per_s: f64,
    samples: u32,
    /// Work and seconds of the intervals not yet weighed (below [`SAMPLE_MPX`]).
    pending_mpx: f64,
    pending_seconds: f64,
}

impl Rate {
    /// A rate that starts at `prior` (input Mpx/s) until it measures its own.
    pub fn new(prior: f64) -> Rate {
        let prior = if prior.is_finite() && prior > 0.0 {
            prior
        } else {
            GPU_MPX_PER_S
        };
        Rate {
            prior,
            mpx_per_s: prior,
            samples: 0,
            pending_mpx: 0.0,
            pending_seconds: 0.0,
        }
    }

    /// The current rate, input Mpx/s (the prior until measured).
    pub fn mpx_per_s(&self) -> f64 {
        self.mpx_per_s
    }

    /// Whether it has measured the stage itself (the prior is no longer the rate).
    pub fn measured(&self) -> bool {
        self.samples > 0
    }

    /// One interval of the stage: `mpx` of work done in `seconds`. A pause is not a slower
    /// machine: an interval more than [`STALL_FACTOR`] times slower than the current rate (a
    /// stopped tool, a GPU busy with something else) is dropped, and while nothing is measured
    /// at all a sample that weighs almost nothing is not taken either.
    pub fn observe(&mut self, mpx: f64, seconds: f64) {
        if mpx <= 0.0 || seconds <= 0.0 || !mpx.is_finite() || !seconds.is_finite() {
            return;
        }
        self.pending_mpx += mpx;
        self.pending_seconds += seconds;
        if self.pending_mpx < SAMPLE_MPX {
            return;
        }
        let (mpx, seconds) = (self.pending_mpx, self.pending_seconds);
        self.pending_mpx = 0.0;
        self.pending_seconds = 0.0;
        let expected = mpx / self.mpx_per_s.max(f64::MIN_POSITIVE);
        if self.samples > 0 && seconds > STALL_FACTOR * expected {
            return;
        }
        let sample = mpx / seconds;
        if !sample.is_finite() || sample <= 0.0 {
            return;
        }
        self.samples = self.samples.saturating_add(1);
        let weight = 1.0 / f64::from(self.samples).min(SAMPLES);
        self.mpx_per_s += weight * (sample - self.mpx_per_s);
    }

    /// The seconds the work left takes at the current rate.
    pub fn left_seconds(&self, left_mpx: f64) -> f64 {
        left_mpx.max(0.0) / self.mpx_per_s.max(f64::MIN_POSITIVE)
    }
}

/// The measured pace of a stage that reports a fraction: an exponential moving average of
/// fraction per second, and the seconds its rest takes.
///
/// Faces and the cutscenes report counts (a head, a clip's MiB) rather than a machine's work, and
/// their cost per count is not the same (a 25-minute clip, a 33-texel mouth): the fraction is the
/// only measure they have. The pace is taken from the intervals in which the stage **advanced**,
/// so a stage that waits (another stage's file, ffmpeg starting up) is not read as slower, and an
/// interval more than [`STALL_FACTOR`] times slower than the current pace is dropped.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pace {
    per_s: Option<f64>,
    samples: u32,
    /// The fraction advanced since the last weighed interval.
    pending: f64,
    pending_seconds: f64,
}

impl Pace {
    pub fn new() -> Pace {
        Pace::default()
    }

    /// One interval: `moved` of the stage in `seconds`. A sample must be 0.5 % of the stage (a
    /// per-file line is below that), and a stall is dropped as in [`Rate::observe`].
    pub fn observe(&mut self, moved: f64, seconds: f64) {
        if moved <= 0.0 || seconds <= 0.0 || !moved.is_finite() || !seconds.is_finite() {
            return;
        }
        self.pending += moved;
        self.pending_seconds += seconds;
        if self.pending < MIN_PACE_SAMPLE {
            return;
        }
        let (moved, seconds) = (self.pending, self.pending_seconds);
        self.pending = 0.0;
        self.pending_seconds = 0.0;
        let current = self.per_s.unwrap_or(0.0);
        if self.samples > 0 && current > 0.0 && seconds > STALL_FACTOR * moved / current {
            return;
        }
        let sample = moved / seconds;
        if !sample.is_finite() || sample <= 0.0 {
            return;
        }
        self.samples = self.samples.saturating_add(1);
        let weight = 1.0 / f64::from(self.samples).min(SAMPLES);
        let current = self.per_s.unwrap_or(sample);
        self.per_s = Some(current + weight * (sample - current));
    }

    /// The seconds the stage has left (`fraction` done), never more than `cap` - a pace measured
    /// over the first per-cent of a stage must not project hours. `None` until measured.
    pub fn left(&self, fraction: f64, cap: f64) -> Option<f64> {
        let per_s = self.per_s?;
        if per_s <= 0.0 {
            return None;
        }
        let rest = (1.0 - fraction.clamp(0.0, 1.0)).max(0.0);
        Some((rest / per_s).min(cap.max(0.0)))
    }
}

/// The fraction a [`Pace`] sample must move before it is weighed.
const MIN_PACE_SAMPLE: f64 = 0.005;

/// One stage as the estimate sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageCost {
    /// The expected seconds of the whole stage.
    pub seconds: f64,
    /// 0..=1 done.
    pub fraction: f64,
    /// Whether it runs on the GPU lane (else one of the CPU workers).
    pub gpu: bool,
    /// The stage's own remaining seconds when it measures them (its work at its rate); the
    /// record's share of the stage is used for it otherwise.
    pub left: Option<f64>,
}

impl StageCost {
    /// The seconds the stage has left: its own measurement when it has one, the record's part
    /// of it otherwise.
    fn left_seconds(&self) -> f64 {
        self.left
            .unwrap_or_else(|| self.seconds.max(0.0) * (1.0 - self.fraction.clamp(0.0, 1.0)))
    }
}

/// The overall fraction done, each stage weighted by its expected seconds.
pub fn overall(stages: &[StageCost]) -> f64 {
    let total: f64 = stages.iter().map(|s| s.seconds.max(1.0)).sum();
    if total <= 0.0 {
        return 1.0;
    }
    let done: f64 = stages
        .iter()
        .map(|s| s.seconds.max(1.0) * s.fraction.clamp(0.0, 1.0))
        .sum();
    (done / total).clamp(0.0, 1.0)
}

/// The seconds left by the record alone: the slower of the GPU lane and the CPU stages spread
/// over `workers` (never less than the longest single CPU stage left).
pub fn left_by_record(stages: &[StageCost], workers: usize) -> f64 {
    let left = StageCost::left_seconds;
    let gpu: f64 = stages.iter().filter(|s| s.gpu).map(left).sum();
    let cpu_sum: f64 = stages.iter().filter(|s| !s.gpu).map(left).sum();
    let cpu_max = stages
        .iter()
        .filter(|s| !s.gpu)
        .map(left)
        .fold(0.0, f64::max);
    let cpu = (cpu_sum / workers.max(1) as f64).max(cpu_max);
    gpu.max(cpu)
}

/// The estimated seconds left, `None` while there is nothing to go on yet.
pub fn estimate(stages: &[StageCost], workers: usize, elapsed: f64) -> Option<f64> {
    let done = overall(stages);
    if done >= 1.0 {
        return Some(0.0);
    }
    let record = left_by_record(stages, workers);
    // A stage that measures its own remainder is believed: the elapsed/done ratio below would
    // let a stall (a paused tool, a busy GPU) push the estimate up while nothing is wrong.
    if stages.iter().any(|s| s.left.is_some()) {
        return Some(record);
    }
    // This run's own rate needs a little progress before it means anything.
    if done < 0.02 || elapsed < 5.0 {
        return (record > 0.0).then_some(record);
    }
    let measured = elapsed * (1.0 - done) / done;
    Some(done * measured + (1.0 - done) * record)
}

/// `1 h 05 min`, `12 min`, `40 s`.
pub fn words(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{} h {:02} min", s / 3600, (s % 3600) / 60)
    } else if s >= 90 {
        format!("{} min", (s + 30) / 60)
    } else {
        format!("{s} s")
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn cost(seconds: f64, fraction: f64, gpu: bool) -> StageCost {
        StageCost {
            seconds,
            fraction,
            gpu,
            left: None,
        }
    }

    #[test]
    fn the_overall_bar_weighs_each_stage_by_its_cost() {
        let stages = [cost(900.0, 0.5, true), cost(100.0, 1.0, false)];
        assert!((overall(&stages) - 0.55).abs() < 1e-9);
    }

    #[test]
    fn the_record_estimate_waits_for_the_slower_lane() {
        let stages = [
            cost(600.0, 0.5, true),
            cost(400.0, 0.0, false),
            cost(400.0, 0.0, false),
        ];
        // GPU 300 s left; CPU 800 s over two workers = 400 s.
        assert!((left_by_record(&stages, 2) - 400.0).abs() < 1e-9);
        // One worker: 800 s.
        assert!((left_by_record(&stages, 1) - 800.0).abs() < 1e-9);
    }

    #[test]
    fn the_estimate_moves_from_the_record_to_this_run() {
        let stages = [cost(100.0, 0.9, true)];
        // 90 % done in 900 s: this run says 100 s, the record 10 s; this run weighs 0.9.
        let left = estimate(&stages, 1, 900.0).unwrap();
        assert!((left - (0.9 * 100.0 + 0.1 * 10.0)).abs() < 1e-6);
        assert_eq!(words(3900.0), "1 h 05 min");
        assert_eq!(words(600.0), "10 min");
        assert_eq!(words(42.0), "42 s");
    }

    #[test]
    fn a_stage_that_measures_its_work_is_believed_over_the_elapsed_time() {
        // The GPU upscale: 1,150 Mpx of work, 10 % done, measured at 0.08 Mpx/s.
        let work = Work {
            done_mpx: 115.0,
            total_mpx: 1150.0,
        };
        let mut rate = Rate::new(upscale_prior(true, 4));
        rate.observe(5.0, 62.5);
        let left = rate.left_seconds(work.left_mpx());
        assert!((left - 1035.0 / 0.08).abs() < 1.0);
        let stages = [StageCost {
            seconds: 14_000.0,
            fraction: 0.1,
            gpu: true,
            left: Some(left),
        }];
        // The whole work at the rate (the record's 12,600 s is close; the measurement wins).
        assert!((estimate(&stages, 3, 3600.0).unwrap() - left).abs() < 1e-6);
    }

    #[test]
    fn the_prior_holds_until_the_stage_measures_and_then_the_stage_holds() {
        let work = Work {
            done_mpx: 0.0,
            total_mpx: 100.0,
        };
        let mut rate = Rate::new(upscale_prior(true, 4));
        assert!(!rate.measured());
        assert_eq!(rate.mpx_per_s(), GPU_MPX_PER_S);
        // The prior speaks: 100 Mpx at 0.08 Mpx/s.
        assert!((rate.left_seconds(work.left_mpx()) - 1250.0).abs() < 1e-6);
        // The stage measures 0.05 Mpx/s: the first weighed interval is taken whole.
        rate.observe(5.0, 100.0);
        assert!(rate.measured());
        assert!((rate.mpx_per_s() - 0.05).abs() < 1e-9);
        assert!((rate.left_seconds(100.0) - 2000.0).abs() < 1e-6);
        // Further intervals at the same speed keep it there.
        for _ in 0..8 {
            rate.observe(5.0, 100.0);
        }
        assert!((rate.mpx_per_s() - 0.05).abs() < 1e-9);
        // A faster one is followed within the average's window (8 intervals of 1/8 weight).
        for _ in 0..24 {
            rate.observe(5.0, 50.0);
        }
        assert!(rate.mpx_per_s() > 0.09, "{}", rate.mpx_per_s());
    }

    #[test]
    fn a_pause_does_not_blow_up_the_estimate() {
        let mut rate = Rate::new(upscale_prior(true, 4));
        // 20 Mpx at 0.08 Mpx/s, measured.
        rate.observe(2.0, 25.0);
        rate.observe(2.0, 25.0);
        let steady = rate.left_seconds(100.0);
        assert!((steady - 1250.0).abs() < 1e-6);
        // Ten minutes pass with 10 Mpx done (the machine was busy): a stall, not a slower GPU.
        rate.observe(10.0, 600.0);
        assert!((rate.mpx_per_s() - GPU_MPX_PER_S).abs() < 1e-9);
        assert!((rate.left_seconds(100.0) - steady).abs() < 1e-9);
        // No line at all for an hour: the estimate does not move either (it is work / rate).
        assert!((rate.left_seconds(100.0) - steady).abs() < 1e-9);
        // Small whispers below the sample size do not move it.
        rate.observe(0.2, 3.0);
        assert!((rate.left_seconds(100.0) - steady).abs() < 1e-9);
    }

    #[test]
    fn the_cpu_prior_follows_the_output_pixels_of_the_factor() {
        // 11 output Mpx/s: a x2 makes four output texels per input, a x4 sixteen.
        assert!((upscale_prior(false, 2) - 2.75).abs() < 1e-9);
        assert!((upscale_prior(false, 4) - 0.6875).abs() < 1e-9);
        assert!((upscale_prior(false, 8) - 11.0 / 64.0).abs() < 1e-9);
        assert_eq!(upscale_prior(true, 2), GPU_MPX_PER_S);
        // The retail install's whole set at the GPU prior: four hours, the owner's own figure.
        let hours = RETAIL_INPUT_MPX / GPU_MPX_PER_S / 3600.0;
        assert!((3.5..4.5).contains(&hours), "{hours}");
    }

    #[test]
    fn work_reports_what_is_left_and_how_far_it_is() {
        let work = Work {
            done_mpx: 25.0,
            total_mpx: 100.0,
        };
        assert_eq!(work.left_mpx(), 75.0);
        let unknown = Work::default();
        assert!(!unknown.is_known());
        assert_eq!(unknown.left_mpx(), 0.0);
    }

    #[test]
    fn a_pace_follows_a_stage_that_counts_items_and_a_pause_does_not_stretch_it() {
        let mut pace = Pace::new();
        assert_eq!(pace.left(0.5, 10_000.0), None);
        // 10 % of the stage in 60 s: the rest of it is 300 s at that pace.
        pace.observe(0.10, 60.0);
        assert!((pace.left(0.5, 10_000.0).unwrap() - 300.0).abs() < 1.0);
        // A per-file line below a half per cent waits for enough movement.
        pace.observe(0.001, 1.0);
        assert!((pace.left(0.5, 10_000.0).unwrap() - 300.0).abs() < 1.0);
        // A stall (a tenth of that movement in ten minutes) is not a slower stage.
        pace.observe(0.01, 600.0);
        assert!((pace.left(0.5, 10_000.0).unwrap() - 300.0).abs() < 1.0);
        // An early, far too slow pace is capped by the record's own figure.
        let mut slow = Pace::new();
        slow.observe(0.005, 600.0);
        assert_eq!(slow.left(0.1, 45.0), Some(45.0));
    }

    #[test]
    fn a_record_averages_its_runs_and_round_trips() {
        let mut timings = Timings::default();
        timings.add("models", 100.0);
        timings.add("models", 200.0);
        assert_eq!(timings.seconds("models"), Some(150.0));
        let text = serde_json::to_string(&timings).unwrap();
        let back: Timings = serde_json::from_str(&text).unwrap();
        assert_eq!(back, timings);
    }
}

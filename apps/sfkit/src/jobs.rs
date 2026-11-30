// SPDX-License-Identifier: GPL-3.0-or-later
//! Progress and cancel for the long conversions.
//!
//! `assets.convert` (textures) and `assets.hdmesh` (models) are minutes-long jobs that a command
//! line runs to completion and the setup programme must show. Both report through this one type,
//! so the installer's progress bars and its Stop button are the same seam for every stage, and a
//! cancelled run stops **between batches**, after a manifest save - the converted folder is
//! always consistent with its manifests, which is what makes an interrupted run resumable.
//!
//! The default watcher does nothing and never cancels: a CLI or MCP call behaves exactly as it
//! did before this type existed (`cmd_assets_convert` / `hdmesh::run` are thin wrappers).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Which conversion a progress line belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The install's textures into `<gamedata>/textures`.
    Textures,
    /// The HD sources themselves (the upscale pass), before their encode into
    /// `<gamedata>/textures_hd/<stem>.ktx2`.
    ///
    /// This is the long part of a GPU install (hours), and its work is its **input pixels**,
    /// not its file count: the setup's estimate measures its rate from [`Progress::done_work`].
    Upscale,
    /// The upscaled sources into `<gamedata>/textures_hd`.
    TexturesHd,
    /// The subdivided models into `<gamedata>/models_hd`.
    Models,
    /// The cutscenes' audio and video into `<gamedata>/videos` (the setup programme's own step).
    Audio,
    /// The sounds' Ogg Opus files into `<gamedata>/audio` (`assets.audio`).
    Sound,
    /// The speech tracks and face rigs into `<gamedata>/faces` (`face.convert`).
    FaceTracks,
    /// The modelled heads into `<gamedata>/faces/heads` (`face.insert`), counted per head.
    FaceHeads,
}

impl Stage {
    /// The stage in words (a progress line, a log).
    pub fn label(self) -> &'static str {
        match self {
            Stage::Textures => "textures",
            Stage::Upscale => "HD source upscale",
            Stage::TexturesHd => "HD textures",
            Stage::Models => "HD models",
            Stage::Audio => "cutscene audio",
            Stage::Sound => "sound conversion",
            Stage::FaceTracks => "face tracks and rigs",
            Stage::FaceHeads => "face heads",
        }
    }
}

/// The unit that did a stage's work, when the stage has a choice of them (the upscaler's
/// backend). The setup's estimate needs the fact and the line for its log; a stage that counts
/// items only leaves it [`Machine::default`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    /// Whether the GPU did the work (the Real-ESRGAN pass); `false` is the CPU filter.
    pub gpu: bool,
    /// The backend in one line ("Real-ESRGAN on the GPU (<path>)"), empty when the stage has
    /// no machine of its own.
    pub label: String,
}

/// One progress line: how far a stage has come and what the totals say so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub stage: Stage,
    pub done: usize,
    pub total: usize,
    pub written: usize,
    pub skipped: usize,
    pub failed: usize,
    /// The stage's work in its own unit — input pixels for [`Stage::Upscale`], 0 for a stage
    /// that counts items only. The setup measures the running rate from it (input Mpx/s), so a
    /// stage whose files differ hugely in cost still estimates honestly.
    pub work: u64,
    /// How much of [`Progress::work`] the stage had done at this line.
    pub done_work: u64,
    /// The unit that did the work (empty for a stage without one).
    pub machine: Machine,
}

impl Progress {
    /// A line of a stage counted in items, with no work unit and no machine.
    pub fn counted(stage: Stage, done: usize, total: usize) -> Progress {
        Progress {
            stage,
            done,
            total,
            written: 0,
            skipped: 0,
            failed: 0,
            work: 0,
            done_work: 0,
            machine: Machine::default(),
        }
    }
}

impl Progress {
    /// The fraction done, 0.0..=1.0 (a stage with no work is complete).
    ///
    /// A stage that reports its work (`work`) is as far along as that work, not as its file
    /// count: the upscale's files differ hugely in cost, so its bar follows its input pixels.
    pub fn fraction(&self) -> f32 {
        if self.work > 0 {
            return (self.done_work as f64 / self.work as f64).clamp(0.0, 1.0) as f32;
        }
        if self.total == 0 {
            return 1.0;
        }
        (self.done as f32 / self.total as f32).clamp(0.0, 1.0)
    }
}

/// What a conversion reports to and asks for a stop.
#[derive(Clone, Default)]
pub struct Watcher {
    progress: Option<Arc<dyn Fn(Progress) + Send + Sync>>,
    cancel: Option<Arc<AtomicBool>>,
}

impl Watcher {
    /// A watcher that does nothing (a command-line run).
    pub fn silent() -> Watcher {
        Watcher::default()
    }

    /// Report every batch to `f`.
    pub fn on_progress(mut self, f: impl Fn(Progress) + Send + Sync + 'static) -> Watcher {
        self.progress = Some(Arc::new(f));
        self
    }

    /// Stop between batches when `flag` is set.
    pub fn with_cancel(mut self, flag: Arc<AtomicBool>) -> Watcher {
        self.cancel = Some(flag);
        self
    }

    /// Report a line (a no-op without a listener).
    pub fn report(&self, progress: Progress) {
        if let Some(f) = &self.progress {
            f(progress);
        }
    }

    /// Whether a stop was asked for.
    pub fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn the_fraction_is_whole_when_there_is_no_work() {
        let progress = Progress::counted(Stage::Textures, 0, 0);
        assert_eq!(progress.fraction(), 1.0);
    }

    #[test]
    fn a_stage_that_reports_its_work_is_as_far_along_as_its_work() {
        // One of two textures done, but the first is the small one: 10 % of the pixels.
        let progress = Progress {
            work: 5_000_000,
            done_work: 500_000,
            ..Progress::counted(Stage::Upscale, 1, 2)
        };
        assert!((progress.fraction() - 0.1).abs() < 1e-6);
        // A stage counted in items alone keeps its item fraction.
        let items = Progress {
            written: 1,
            ..Progress::counted(Stage::Models, 1, 4)
        };
        assert!((items.fraction() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn a_line_reaches_the_listener_and_a_stop_is_seen() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let flag = Arc::new(AtomicBool::new(false));
        let watcher = Watcher::silent()
            .on_progress({
                let seen = Arc::clone(&seen);
                move |p: Progress| {
                    if let Ok(mut v) = seen.lock() {
                        v.push((p.done, p.work, p.done_work));
                    }
                }
            })
            .with_cancel(Arc::clone(&flag));
        assert!(!watcher.cancelled());
        watcher.report(Progress {
            written: 7,
            work: 4_000_000,
            done_work: 1_000_000,
            machine: Machine {
                gpu: true,
                label: "Real-ESRGAN on the GPU (x)".to_string(),
            },
            ..Progress::counted(Stage::Upscale, 7, 10)
        });
        assert_eq!(
            seen.lock().map(|v| v.clone()).unwrap_or_default(),
            vec![(7, 4_000_000, 1_000_000)]
        );
        flag.store(true, Ordering::Relaxed);
        assert!(watcher.cancelled());
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! A Texture quality switch in play (texswap36, `docs/spec/UI-01.md` UI-01-R37-texswap36-1): the
//! work of making the live scene's textures and ground follow the new tier runs on a worker, so the
//! game goes on simulating and drawing the old textures; the game thread only takes the result
//! and hands the scene over, one batch at a time when the swap would not fit the memory budget.

use super::*;
use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, TryRecvError};

/// The default of how many MiB of new textures one hand-over of a tier switch may add on top of
/// what is resident (`OPENFORCE_SWAP_BUDGET_MIB` overrides it). Both tiers are resident while the
/// old renderer draws through the rebuild, so a switch that would add more than this is done in
/// batches: each batch is a whole-scene hand-over that shares everything already swapped, and the
/// old renderer's textures of the batch are freed when it is replaced.
pub const SWAP_BUDGET_MIB: u64 = 1536;

/// The bytes one hand-over of a tier switch may add (the rule above).
fn swap_budget_bytes() -> u64 {
    std::env::var("OPENFORCE_SWAP_BUDGET_MIB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|mib| *mib > 0)
        .unwrap_or(SWAP_BUDGET_MIB)
        << 20
}

/// What a switch still has to hand over.
pub(super) struct RetierWork {
    /// The textures not swapped yet, in scene order.
    queue: VecDeque<sf_render::TextureChange>,
    /// The ground built at the new tier, until the first batch takes it.
    ground: Option<sf_render::TerrainSurface>,
    /// What the batches handed over so far add up to (`ms` is the worker's).
    report: sf_render::RetierReport,
    /// The batches handed over.
    batches: usize,
    /// A batch was handed over and its upload is not reported yet, since when.
    in_flight: Option<Instant>,
}

impl RetierWork {
    fn new(result: Option<sf_render::RetierResult>) -> Self {
        let mut result = result;
        Self {
            ground: result
                .as_mut()
                .and_then(sf_render::RetierResult::take_ground),
            report: sf_render::RetierReport {
                ms: result.as_ref().map_or(0.0, |r| r.ms),
                ..Default::default()
            },
            queue: result.map(|r| r.changes.into()).unwrap_or_default(),
            batches: 0,
            in_flight: None,
        }
    }
}

/// The job's channel, while it runs.
pub(super) type RetierJobRx = Receiver<sf_render::RetierResult>;

impl Game {
    /// Start, collect and hand over the work of a Texture quality switch (called at the head of
    /// every scene hand-over poll). `true` when this call put a batch into the scene: the scene
    /// about to be handed over is a whole one that the old renderer draws through.
    pub(super) fn drive_retier(&mut self) -> bool {
        if self.retier_due && self.retier_job.is_none() && self.retier_work.is_none() {
            self.retier_due = false;
            self.start_retier();
        }
        if let Some(rx) = &self.retier_job {
            match rx.try_recv() {
                Ok(result) => {
                    self.retier_job = None;
                    self.retier_work = Some(RetierWork::new(Some(result)));
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.retier_job = None;
                    self.retier_work = Some(RetierWork::new(None));
                }
            }
        }
        let Some(work) = self.retier_work.as_mut() else {
            return false;
        };
        if work
            .in_flight
            .is_some_and(|since| since.elapsed().as_secs() > 60)
        {
            // The upload never reported (the scene was replaced): go on with the next batch.
            work.in_flight = None;
        }
        if work.in_flight.is_some() {
            return false;
        }
        // The next batch: everything when it fits the budget, else as many textures as add up to
        // it (at least one).
        let budget = swap_budget_bytes();
        let total: u64 = work.queue.iter().map(|c| c.bytes_after).sum();
        let mut batch = Vec::new();
        let mut bytes = 0u64;
        while let Some(next) = work.queue.front() {
            if total > budget && !batch.is_empty() && bytes + next.bytes_after > budget {
                break;
            }
            bytes += next.bytes_after;
            if let Some(next) = work.queue.pop_front() {
                batch.push(next);
            }
        }
        let applied = self.live.apply_retier(batch);
        if let Some(ground) = work.ground.take() {
            work.report.ground = self.live.apply_retier_ground(ground);
        }
        work.report.textures += applied.textures;
        work.report.bytes_before += applied.bytes_before;
        work.report.bytes_after += applied.bytes_after;
        work.batches += 1;
        work.in_flight = Some(Instant::now());
        eprintln!(
            "texture quality: batch {}: {} texture(s) ({:.0} MiB new), {} left",
            work.batches,
            applied.textures,
            applied.bytes_after as f64 / 1048576.0,
            work.queue.len()
        );
        self.last_retier = Some(work.report.clone());
        // A whole scene next, whatever was handed before: even a Low <-> Medium switch (no file
        // changes) needs the renderer's sampler made again.
        self.handed = None;
        self.scene_changed = Some(0);
        true
    }

    /// The batch handed over is on the GPU ([`LiveApp::scene_uploaded`]): the next may follow; the
    /// last one ends the switch.
    pub(super) fn retier_uploaded(&mut self) {
        let Some(work) = self.retier_work.as_mut() else {
            return;
        };
        if work.in_flight.take().is_none() {
            return;
        }
        if work.queue.is_empty() {
            eprintln!(
                "texture quality: tier switched in play: {} texture(s) changed ({:.0} -> {:.0} MiB) in {} batch(es), ground {}, worker {:.0} ms",
                work.report.textures,
                work.report.bytes_before as f64 / 1048576.0,
                work.report.bytes_after as f64 / 1048576.0,
                work.batches,
                if work.report.ground { "rebuilt" } else { "kept" },
                work.report.ms,
            );
            self.last_retier = Some(work.report.clone());
            self.retier_work = None;
        }
    }

    /// Whether a Texture quality switch is still working (its worker runs or a batch is to hand
    /// over): the scenario probes wait on it.
    pub fn retier_busy(&self) -> bool {
        self.retier_due || self.retier_job.is_some() || self.retier_work.is_some()
    }

    /// Hand the work of a switch to a worker: it resolves the scene's streamed textures again and
    /// builds the ground at the new tier from copies, so the game thread is not held.
    fn start_retier(&mut self) {
        let ground = std::mem::take(&mut self.retier_ground);
        let Some(art) = self.figure_art().cloned() else {
            // No art (a drill): only the sampler changes, in one hand-over.
            self.retier_work = Some(RetierWork::new(None));
            return;
        };
        // The new textures stream in beside the old ones, which stay on the screen: a switch of
        // the HD tier takes seconds, so the HUD says what is going on.
        if ground {
            self.notice(&sf_ui::own_text::tr(
                sf_ui::options_levels::LOADING_TEXTURES,
            ));
        }
        let job = self.live.retier_job(&self.world.grid, ground);
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("texture-retier".into())
            .spawn(move || {
                let _ = tx.send(job.run(&art));
            });
        match spawned {
            Ok(_) => self.retier_job = Some(rx),
            Err(e) => {
                eprintln!(
                    "texture quality: no worker thread ({e}); the switch waits for the next start"
                );
                self.retier_work = Some(RetierWork::new(None));
            }
        }
    }
}

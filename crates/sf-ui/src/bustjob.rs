// SPDX-License-Identifier: GPL-3.0-or-later
//! Rendering busts off the frame (round 44, owner findings 2 and 3).
//!
//! [`Bust::render`] rasterises on the CPU at twice the picture size; doing that on the frame that
//! selects a figure froze the game for a moment, and an animated portrait would pay it every
//! step. A [`BustWorker`] renders on its own thread: the frame submits a job and picks up the
//! finished pictures on a later frame. A queue that is behind keeps only the newest job of each
//! tag, so the pictures never fall further behind than one render.

use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver, Sender};

use sf_render::hud::Surface;

use crate::bust::Bust;

/// One picture to render.
struct Job {
    tag: u64,
    /// Handed back unchanged with the picture (what the picture was made for).
    meta: (u32, u32, u32),
    /// The bust, or how to make it on the worker.
    source: Source,
    size: (u32, u32),
    view: f32,
}

/// Where a job's bust comes from.
enum Source {
    /// Built by the frame that asked (a figure's portrait: its bust is already in hand).
    Ready(Bust),
    /// Built here on the worker (a building's portrait, whose geometry and texture decode used
    /// to stall the window thread: placestutter20).
    Build(Box<dyn FnOnce() -> Option<Bust> + Send>),
}

impl Job {
    /// The job's bust, built here when it was not already.
    fn bust(self) -> Option<Bust> {
        match self.source {
            Source::Ready(bust) => Some(bust),
            Source::Build(build) => build(),
        }
    }
}

/// A finished picture.
pub struct Done {
    pub tag: u64,
    pub meta: (u32, u32, u32),
    pub size: (u32, u32),
    pub pic: Surface,
}

/// The render thread and its two channels.
pub struct BustWorker {
    jobs: Sender<Job>,
    done: Receiver<Done>,
}

impl BustWorker {
    pub fn new() -> BustWorker {
        let (jobs, queue) = channel::<Job>();
        let (finished, done) = channel::<Done>();
        let spawned = std::thread::Builder::new()
            .name("bust-render".into())
            .spawn(move || {
                while let Ok(first) = queue.recv() {
                    // Keep the newest job of each tag.
                    let mut latest: BTreeMap<u64, Job> = BTreeMap::new();
                    latest.insert(first.tag, first);
                    while let Ok(next) = queue.try_recv() {
                        latest.insert(next.tag, next);
                    }
                    for (tag, job) in latest {
                        let size = job.size;
                        let view = job.view;
                        let meta = job.meta;
                        let Some(bust) = job.bust() else {
                            continue;
                        };
                        let Ok(pic) = bust.render(size.0, size.1, view, false) else {
                            continue;
                        };
                        let out = Done {
                            tag,
                            meta,
                            size,
                            pic,
                        };
                        if finished.send(out).is_err() {
                            return;
                        }
                    }
                }
            });
        drop(spawned);
        BustWorker { jobs, done }
    }

    /// Queue a picture of `bust` at `size`, framed by `view`; `meta` comes back with it.
    pub fn submit(&self, tag: u64, meta: (u32, u32, u32), bust: Bust, size: (u32, u32), view: f32) {
        let _ = self.jobs.send(Job {
            tag,
            meta,
            source: Source::Ready(bust),
            size,
            view,
        });
    }

    /// Queue a picture of a bust the worker makes itself: `build` runs on the portrait thread
    /// (a building's portrait reads its meshes and decodes its textures — 83 ms of a frame when
    /// it ran on the window thread, placestutter20).
    pub fn submit_built(
        &self,
        tag: u64,
        meta: (u32, u32, u32),
        build: Box<dyn FnOnce() -> Option<Bust> + Send>,
        size: (u32, u32),
        view: f32,
    ) {
        let _ = self.jobs.send(Job {
            tag,
            meta,
            source: Source::Build(build),
            size,
            view,
        });
    }

    /// The pictures finished since the last call.
    pub fn poll(&self) -> Vec<Done> {
        self.done.try_iter().collect()
    }
}

impl Default for BustWorker {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// A bust the frame hands over as a build runs on the portrait thread, never on the frame's
    /// own thread (placestutter20: a building portrait's geometry and texture decode stalled the
    /// placement frame).
    #[test]
    fn a_lazy_bust_is_built_on_the_portrait_thread() {
        let worker = BustWorker::new();
        let caller = std::thread::current().id();
        let elsewhere = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&elsewhere);
        worker.submit_built(
            7,
            (0, 0, 0),
            Box::new(move || {
                flag.store(std::thread::current().id() != caller, Ordering::SeqCst);
                None
            }),
            (8, 8),
            1.0,
        );
        let started = Instant::now();
        while !elsewhere.load(Ordering::SeqCst) && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(
            elsewhere.load(Ordering::SeqCst),
            "the build never ran off the frame's thread"
        );
        assert!(
            worker.poll().is_empty(),
            "a job that made no bust paints nothing"
        );
    }
}

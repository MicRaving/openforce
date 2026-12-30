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

/// One job's finished picture (audit P2, REPORT 2026-12-12:496): a build or a render that
/// panics (degenerate mod content reaching an indexing path) is caught here, said, and turned
/// into no picture — the thread that runs this lives for the next job instead of unwinding
/// with this one and silently losing every portrait after it.
fn picture(job: Job) -> Option<Done> {
    let tag = job.tag;
    let meta = job.meta;
    let size = job.size;
    let view = job.view;
    let rendered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let bust = job.bust()?;
        bust.render(size.0, size.1, view, false).ok()
    }));
    match rendered {
        Ok(Some(pic)) => Some(Done {
            tag,
            meta,
            size,
            pic,
        }),
        Ok(None) => None,
        Err(_) => {
            eprintln!("bust-render: the job for tag {tag} panicked; that portrait is skipped");
            None
        }
    }
}

/// The render thread and its two channels.
pub struct BustWorker {
    jobs: Sender<Job>,
    done: Receiver<Done>,
    /// The finished channel's sender, kept only when the worker thread could not be spawned:
    /// submits then render on the submitting thread instead of vanishing (audit P2).
    inline: Option<Sender<Done>>,
}

impl BustWorker {
    pub fn new() -> BustWorker {
        let (jobs, queue) = channel::<Job>();
        let (finished, done) = channel::<Done>();
        let inline = finished.clone();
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
                    for (_tag, job) in latest {
                        let Some(out) = picture(job) else {
                            continue;
                        };
                        if finished.send(out).is_err() {
                            return;
                        }
                    }
                }
            });
        let inline = match spawned {
            Ok(worker) => {
                drop(worker);
                None
            }
            Err(error) => {
                eprintln!(
                    "bust-render: the portrait thread did not start ({error}); \
                     portraits render on the submitting thread"
                );
                Some(inline)
            }
        };
        BustWorker { jobs, done, inline }
    }

    /// Queue a picture of `bust` at `size`, framed by `view`; `meta` comes back with it.
    pub fn submit(&self, tag: u64, meta: (u32, u32, u32), bust: Bust, size: (u32, u32), view: f32) {
        self.enqueue(Job {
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
        self.enqueue(Job {
            tag,
            meta,
            source: Source::Build(build),
            size,
            view,
        });
    }

    /// Hand `job` to the worker — or, when no thread could be spawned, make its picture here.
    /// A dead worker is said out loud instead of swallowing the job in silence.
    fn enqueue(&self, job: Job) {
        if let Some(inline) = &self.inline {
            if let Some(out) = picture(job) {
                let _ = inline.send(out);
            }
            return;
        }
        let tag = job.tag;
        if self.jobs.send(job).is_err() {
            eprintln!("bust-render: the portrait worker is gone; the job for tag {tag} is dropped");
        }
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

    /// One job whose build panics (degenerate mod content reaching an indexing path) must not
    /// kill the only worker: the job after it still builds, and the panicking one paints
    /// nothing. Before the fix the panic unwound the thread and every later portrait in the
    /// session silently never appeared.
    #[test]
    #[allow(clippy::panic)] // the job under test panics on purpose
    fn a_panicking_job_does_not_kill_the_portrait_worker() {
        let worker = BustWorker::new();
        worker.submit_built(
            1,
            (0, 0, 0),
            Box::new(|| panic!("degenerate mod content")),
            (8, 8),
            1.0,
        );
        let ran = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&ran);
        worker.submit_built(
            2,
            (0, 0, 0),
            Box::new(move || {
                flag.store(true, Ordering::SeqCst);
                None
            }),
            (8, 8),
            1.0,
        );
        let started = Instant::now();
        while !ran.load(Ordering::SeqCst) && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(
            ran.load(Ordering::SeqCst),
            "the job after the panicking one never ran: the worker died with it"
        );
        assert!(worker.poll().is_empty(), "a panicking job paints nothing");
    }
}

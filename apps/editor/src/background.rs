//! Heavy loads off the UI thread (EDAUD-46). A [`Job`] runs its work on its own thread; the
//! owning state polls it every frame and applies the result, the status bar names the running
//! job with its progress line, and Cancel abandons the result: the thread's read runs to its
//! end, but nothing is applied and the state stays as it was.
//!
//! The work closures send progress lines through a [`Reporter`] while they read (a load that
//! cannot say where it is sends one "reading" line). A job is not a pause button for the work
//! itself — the loader has no cancellation points — so Cancel drops the receiver and lets the
//! thread finish detached.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Instant;

/// The progress side of a running job: the work sends short status lines while it reads.
pub struct Reporter {
    step: mpsc::Sender<String>,
}

impl Reporter {
    /// The work's next progress line (`"reading the maps"`).
    pub fn step(&self, line: impl Into<String>) {
        let _ = self.step.send(line.into());
    }
}

/// What a [`Job::poll`] found (EDAUD-49 review, EDAUD-46): the work still runs, its result
/// arrived, or the thread never started or ended without one — a panic in the work included,
/// which a plain `None` would leave the owner waiting on for ever.
#[derive(Debug)]
pub enum Polled<T> {
    /// The work is still reading; keep the job and draw again next frame.
    Running,
    /// The work's result is here; the owner applies it and drops the job.
    Done(T),
    /// The thread did not start, or it ended without sending a result; the owner clears the
    /// slot and shows the failure in its section.
    Failed(Failure),
}

/// Why a job has no result ([`Polled::Failed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The thread could not start.
    NotStarted,
    /// The work's thread ended without sending a result — a panic in the work included.
    Lost,
}

impl Failure {
    /// The shared half of the owner's message: what happened to the thread. The owner words
    /// what it was reading around it ("the campaign read failed: …").
    pub fn describe(self) -> &'static str {
        match self {
            Failure::NotStarted => "the thread could not start",
            Failure::Lost => "the thread ended without a result (a panic included)",
        }
    }
}

/// One heavy load off the UI thread (EDAUD-46). `Clone` gives a cancelled slot (a clone never
/// applies the original's result), so a state that derives `Clone`/`Debug` can hold a job.
pub struct Job<T> {
    label: &'static str,
    rx: Option<Receiver<T>>,
    lines: Option<Receiver<String>>,
    /// The result of a work closure that ran inline (a thread that could not start).
    ready: Option<T>,
    /// The newest progress line the work sent.
    progress: Option<String>,
    started: Instant,
    /// The thread did not start, or its channel ended before a result arrived.
    failed: Option<Failure>,
}

impl<T> Clone for Job<T> {
    fn clone(&self) -> Self {
        // A clone is a cancelled slot: it has no channel and applies nothing.
        Job {
            label: self.label,
            rx: None,
            lines: None,
            ready: None,
            progress: self.progress.clone(),
            started: self.started,
            failed: self.failed,
        }
    }
}

impl<T> std::fmt::Debug for Job<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Job")
            .field("label", &self.label)
            .field("running", &(self.rx.is_some() || self.ready.is_some()))
            .field("failed", &self.failed)
            .finish()
    }
}

impl<T: Send + 'static> Job<T> {
    /// Start `work` on its own thread. `label` is what the status bar names while it runs
    /// ("Loading the database"). A thread that could not start marks the job failed
    /// ([`Polled::Failed`]); the state shows the load as failed rather than silently dropping
    /// it.
    pub fn start(
        label: &'static str,
        work: impl FnOnce(&Reporter) -> T + Send + 'static,
    ) -> Job<T> {
        let (tx, rx) = mpsc::channel::<T>();
        let (lines, lines_rx) = mpsc::channel::<String>();
        let spawned = std::thread::Builder::new()
            .name(format!("editor-job-{}", label.to_ascii_lowercase()))
            .spawn(move || {
                let result = work(&Reporter { step: lines });
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => Job {
                label,
                rx: Some(rx),
                lines: Some(lines_rx),
                ready: None,
                progress: None,
                started: Instant::now(),
                failed: None,
            },
            Err(_) => Job {
                label,
                rx: None,
                lines: None,
                ready: None,
                progress: None,
                started: Instant::now(),
                failed: Some(Failure::NotStarted),
            },
        }
    }

    /// The poll every owner takes (EDAUD-46 review): [`Polled::Running`] while the work reads,
    /// [`Polled::Done`] with the result once it ended, and [`Polled::Failed`] when the thread
    /// never started or died without a result (a panic included) — so a failed load is never
    /// mistaken for one still running.
    pub fn poll(&mut self) -> Polled<T> {
        if let Some(lines) = &self.lines {
            while let Ok(line) = lines.try_recv() {
                self.progress = Some(line);
            }
        }
        if let Some(ready) = self.ready.take() {
            return Polled::Done(ready);
        }
        // A thread that never started (or died without a result) stays Failed on every later
        // poll: the owner's slot clearing is the only way out.
        if let Some(failure) = self.failed {
            return Polled::Failed(failure);
        }
        match self.rx.as_ref() {
            None => Polled::Running,
            Some(rx) => match rx.try_recv() {
                Ok(result) => {
                    self.rx = None;
                    self.lines = None;
                    Polled::Done(result)
                }
                Err(TryRecvError::Empty) => Polled::Running,
                Err(TryRecvError::Disconnected) => {
                    self.rx = None;
                    self.lines = None;
                    let failure = self.failed.unwrap_or(Failure::Lost);
                    self.failed = Some(failure);
                    Polled::Failed(failure)
                }
            },
        }
    }

    /// Block until the work ends and return its result. The shell's scripted steps use this:
    /// a run's next step needs the load applied, and its waits would race an async one.
    pub fn finish(mut self) -> Option<T> {
        let result = match self.rx.take() {
            Some(rx) => rx.recv().ok(),
            None => self.ready.take(),
        };
        self.lines = None;
        result
    }

    /// The status bar's line: the label, the newest progress, and the seconds so far.
    pub fn line(&self) -> String {
        let seconds = self.started.elapsed().as_secs_f32();
        match &self.progress {
            Some(progress) => format!("{} — {} ({seconds:.1}s)", self.label, progress),
            None => format!("{} ({seconds:.1}s)", self.label),
        }
    }

    /// Abandon the job: the thread's read runs to its end detached, nothing is applied.
    pub fn cancel(&mut self) {
        self.rx = None;
        self.lines = None;
        self.ready = None;
        self.progress = None;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// A job's result arrives through the poll, its progress lines update the line, and a
    /// cancelled job applies nothing.
    #[test]
    fn a_job_polls_its_result_and_a_cancel_drops_it() {
        let mut job = Job::start("Loading the test", |report| {
            report.step("reading");
            7
        });
        let mut applied = None;
        for _ in 0..500 {
            if let Polled::Done(result) = job.poll() {
                applied = Some(result);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(applied, Some(7), "the work's result arrives");

        let mut job = Job::start("Loading the slow", |report| {
            report.step("first");
            std::thread::sleep(std::time::Duration::from_millis(200));
            report.step("second");
            std::thread::sleep(std::time::Duration::from_millis(200));
            1
        });
        assert!(matches!(job.poll(), Polled::Running), "the work reads");
        job.cancel();
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(
            matches!(job.poll(), Polled::Running),
            "a cancelled job applies nothing"
        );
    }

    /// A work closure that panics ends the thread without a result: the poll says `Failed`
    /// with the reason a panic is (EDAUD-46 review), never `Running` for ever.
    #[test]
    fn a_panicking_work_polls_failed_not_running_for_ever() {
        let mut job = Job::start("Loading the panic", |_report| -> u32 {
            panic!("the read blew up");
        });
        let mut polled = None;
        for _ in 0..500 {
            match job.poll() {
                Polled::Running => std::thread::sleep(std::time::Duration::from_millis(10)),
                done => {
                    polled = Some(done);
                    break;
                }
            }
        }
        match polled {
            Some(Polled::Failed(Failure::Lost)) => {}
            other => panic!("a panic must poll Failed(Lost), got {other:?}"),
        }
        // A later poll stays Failed: the slot is dropped, never re-polled into Running.
        assert!(matches!(job.poll(), Polled::Failed(Failure::Lost)));
    }

    /// A job whose thread could not start polls `Failed(NotStarted)` at once, so the owner's
    /// message can say "could not start" and not blame a panic.
    #[test]
    fn a_job_whose_thread_could_not_start_polls_failed_not_started() {
        let mut job: Job<u32> = Job {
            label: "Loading the unstartable",
            rx: None,
            lines: None,
            ready: None,
            progress: None,
            started: Instant::now(),
            failed: Some(Failure::NotStarted),
        };
        assert!(matches!(job.poll(), Polled::Failed(Failure::NotStarted)));
        assert_eq!(Failure::NotStarted.describe(), "the thread could not start");
        assert!(Failure::Lost.describe().contains("panic"));
    }
}

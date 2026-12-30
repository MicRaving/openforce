// SPDX-License-Identifier: GPL-3.0-or-later
//! Crash handling for a normal run (FEATURE-002, `docs/spec/ROBUST-01.md`).
//!
//! The original shows its own error box for a fatal error (`MessageBoxA` with the engine's error
//! text, unless `-nomessagebox`; `Eng_Window_WinMain` 0x005F0C20) and has already written
//! `Log.txt`. A release OpenForce is a GUI program with no console, so a panic, a GPU device loss
//! or a start-up error that only goes to stderr is a silent exit. This module makes each of them
//! leave a trail the player can read and send:
//!
//! * the **panic hook** ([`install_hook`]) writes the message, the place, the thread and a
//!   backtrace into the game log and into `crash-<UTC time>-<pid>.txt` beside it, lets the
//!   previous hook print as before, and then - for a player's run - shows a message box naming
//!   both files;
//! * **GPU errors** (out of memory, device lost, any other uncaptured error: [`device_error`])
//!   do the same, with the fix a player can try, before the process ends with its distinct exit
//!   code (87 / 88 / 101);
//! * a **start-up error** ([`startup_error`]: no install found, a bad option) is shown the same
//!   way, because a GUI program has nowhere else to say it.
//!
//! A harness run (`--scenario`, `--serve`, `--smoke`, anything with `--log-dir`) never opens a
//! dialog: nobody is there to click it. `OPENFORCE_NO_DIALOG=1` is the player's switch (the
//! original's `-nomessagebox`).
//!
//! # The emergency save
//!
//! The running game cannot be reached from inside the hook: the world lives in the shell, which
//! the window loop holds by `&mut` on the panicking thread (mid-frame, mid-tick), and the hook may
//! run on any thread. Reading it there would alias a live `&mut` and could panic again. What can
//! be done safely is to let the panic **unwind out of the window loop**, which ends that borrow,
//! and only then try to save: [`run_guarded`] wraps the loop, and on a panic calls the caller's
//! `save` once (itself guarded against a second panic), names the outcome in the crash file and
//! in the one message box, and re-raises the panic. The save is written under a name that says
//! what it is ([`emergency_save_name`]) and never over an existing save.
//!
//! A **device error** does not unwind: `sf_render::gpu` ends the process from wgpu's own error
//! callback with 87, 88 or 101. The same rule (the game saves before the process ends) is kept by
//! a hand-over: the hook publishes the loss ([`device_loss_waiting`]) and waits a bounded time
//! for the game's frame to write the emergency save ([`device_saved`]) before the process ends.
//! An error raised on the loop's own thread cannot wait (the game is borrowed inside the failed
//! call), so it ends as before.
//!
//! The save a run left behind is offered at the next start ([`ask_yes_no`] over
//! [`crash_save_offer_text`], `shell::saving`): the file is a save like any other, under a name
//! of its own, so the offer never touches a player's save.

use std::any::Any;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

/// The crash file's name for a run: `crash-<UTC time>-<pid>.txt`.
pub fn crash_file_name(secs: u64, pid: u32) -> String {
    format!("crash-{}-{pid}.txt", crate::gamelog::stamp_utc(secs))
}

/// The name an emergency save is written under: `<player>~CRASH-<UTC time>.sav`. The label
/// says what it is, and the time keeps two crashes from ever sharing a file. Used by the save
/// closure of [`run_guarded`] (ROBUST-01-06).
pub fn emergency_save_name(player: &str, secs: u64) -> String {
    let player = crate::saves::clean_player(player);
    let player = if player.is_empty() {
        "Player".to_string()
    } else {
        player
    };
    format!("{player}~CRASH-{}.sav", crate::gamelog::stamp_utc(secs))
}

/// What the report says about a panic.
#[derive(Clone, Debug)]
pub struct PanicReport {
    pub message: String,
    pub location: String,
    pub thread: String,
    pub backtrace: String,
}

/// The text of a crash file.
pub fn crash_text(report: &PanicReport, secs: u64, log: Option<&Path>) -> String {
    format!(
        "OpenForce {} ({}) crash report\n\
         time: {} UTC\n\
         thread: {}\n\
         panic: {}\n\
         at: {}\n\
         game log: {}\n\
         \n\
         backtrace:\n{}\n",
        env!("CARGO_PKG_VERSION"),
        env!("OPENFORCE_GIT"),
        crate::gamelog::stamp_utc(secs),
        report.thread,
        report.message,
        report.location,
        log.map_or_else(|| "(none)".to_string(), |p| p.display().to_string()),
        report.backtrace,
    )
}

/// Write a crash file into `dir` and keep the newest [`crate::gamelog::KEEP_CRASHES`].
pub fn write_crash_file(dir: &Path, secs: u64, pid: u32, text: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(crash_file_name(secs, pid));
    // Two panics in one second of one process share a file: the second is appended (a later one
    // joins the run's file through `record_panic`).
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    std::io::Write::write_all(&mut file, text.as_bytes())?;
    file.sync_all()?;
    crate::gamelog::rotate(dir, "crash-", ".txt", crate::gamelog::KEEP_CRASHES);
    Ok(path)
}

/// The words of the message box for a panic. `saved` is the emergency save's outcome when one
/// was tried.
pub fn panic_dialog_text(
    report: &PanicReport,
    crash: Option<&Path>,
    log: Option<&Path>,
    saved: Option<&Result<PathBuf, String>>,
) -> String {
    let mut text = format!(
        "OpenForce has stopped because of an internal error.\n\n{}\n",
        report.message.lines().next().unwrap_or("")
    );
    text.push_str(&files_paragraph(crash, log));
    match saved {
        Some(Ok(path)) => text.push_str(&format!(
            "\nYour game was saved as:\n{}\n(your other saves were not touched)\n",
            path.display()
        )),
        Some(Err(why)) => text.push_str(&format!(
            "\nYour game could not be saved automatically ({why}). Your other saves were not \
             touched.\n"
        )),
        None => text.push_str("\nYour saves were not touched.\n"),
    }
    text
}

/// "The error report is in: ..." with whichever of the two files exist.
fn files_paragraph(crash: Option<&Path>, log: Option<&Path>) -> String {
    let mut text = String::new();
    if let Some(crash) = crash {
        text.push_str(&format!(
            "\nThe error report was saved to:\n{}\n",
            crash.display()
        ));
    }
    if let Some(log) = log {
        text.push_str(&format!("\nThe game log is:\n{}\n", log.display()));
    }
    if crash.is_some() || log.is_some() {
        text.push_str("\nPlease send these files when you report the problem.\n");
    }
    text
}

/// What went wrong with the graphics device, in a player's words, and what to try. `saved` is the
/// emergency save's outcome when the game answered the loss (ROBUST-01-06).
pub fn device_dialog_text(
    error: &str,
    code: i32,
    crash: Option<&Path>,
    log: Option<&Path>,
    saved: Option<&Result<PathBuf, String>>,
) -> String {
    let what = match code {
        sf_render::gpu::EXIT_GPU_OUT_OF_MEMORY => {
            "The graphics card ran out of memory.\n\nClose other programs that use the graphics \
             card, lower the resolution or the graphics options (Options > Graphics), and start \
             the game again."
        }
        sf_render::gpu::EXIT_GPU_DEVICE_LOST => {
            "The graphics device was lost (the driver was reset or the card was removed).\n\n\
             Start the game again. If it keeps happening, update the graphics driver."
        }
        _ => {
            "The graphics driver reported an error the game cannot continue from.\n\nStart the \
             game again. If it keeps happening, update the graphics driver and send the files \
             below."
        }
    };
    let mut text = format!("OpenForce has stopped.\n\n{what}\n\n({error})\n");
    text.push_str(&files_paragraph(crash, log));
    match saved {
        Some(Ok(path)) => text.push_str(&format!(
            "\nYour game was saved as:\n{}\n(your other saves were not touched)\n",
            path.display()
        )),
        Some(Err(why)) => text.push_str(&format!(
            "\nYour game could not be saved automatically ({why}). Your other saves were not \
             touched.\n"
        )),
        None => text.push_str("\nYour saves were not touched.\n"),
    }
    text
}

/// The words of the message box for a run that could not start.
pub fn startup_dialog_text(error: &str, log: Option<&Path>) -> String {
    let mut text = format!("OpenForce could not start.\n\n{error}\n");
    if let Some(log) = log {
        text.push_str(&format!("\nThe game log is:\n{}\n", log.display()));
    }
    text
}

// ----- the dialog -------------------------------------------------------------------------------

/// Where a dialog's text goes: the OS message box, or (a test) a function that records it.
static PRESENTER: Mutex<Option<Presenter>> = Mutex::new(None);

/// A dialog's sink: its title and text.
type Presenter = fn(&str, &str);

/// Whether a message box may open: a player's run, and `OPENFORCE_NO_DIALOG` not set to `1`.
pub fn dialogs_allowed() -> bool {
    crate::gamelog::is_player_run()
        && std::env::var_os("OPENFORCE_NO_DIALOG").is_none_or(|v| v != "1")
}

/// Show `text` to the player in a message box (blocking until it is closed). Elsewhere than
/// Windows there is no box: the text goes to stderr, which the log keeps.
fn present(title: &str, text: &str) {
    let presenter = *PRESENTER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(presenter) = presenter {
        presenter(title, text);
        return;
    }
    show_box(title, text);
}

#[cfg(windows)]
fn show_box(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MB_TOPMOST,
    };
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let (title, text) = (wide(title), wide(text));
    // SAFETY: both strings are NUL-terminated and live across the call; no owner window.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST,
        );
    }
}

#[cfg(not(windows))]
fn show_box(title: &str, text: &str) {
    eprintln!("{title}: {text}");
}

/// Only the first fatal dialog of a run opens: a second panic while the first box is up (another
/// thread, the save itself) is in the file but does not stack boxes.
static DIALOG_SHOWN: AtomicBool = AtomicBool::new(false);

fn show_once(title: &str, text: &str) {
    if dialogs_allowed() && !DIALOG_SHOWN.swap(true, Ordering::SeqCst) {
        present(title, text);
    }
}

// ----- the offer of an emergency save -----------------------------------------------------------

/// A dialog's answer: yes or no (the start's offer of an emergency save).
type Asker = fn(&str, &str) -> bool;

/// The question the start may ask (ROBUST-01-06): a test records it and answers; `None` means the
/// real message box.
static ASKER: Mutex<Option<Asker>> = Mutex::new(None);

/// Ask the player a yes/no question; `false` when no dialog may open (a harness run, or
/// `OPENFORCE_NO_DIALOG=1`), so an unattended run never blocks and never loads by itself.
pub fn ask_yes_no(title: &str, text: &str) -> bool {
    if !dialogs_allowed() {
        return false;
    }
    let asker = *ASKER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(asker) = asker {
        return asker(title, text);
    }
    show_box_yes_no(title, text)
}

#[cfg(windows)]
fn show_box_yes_no(title: &str, text: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_ICONWARNING, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO,
    };
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let (title, text) = (wide(title), wide(text));
    // SAFETY: both strings are NUL-terminated and live across the call; no owner window.
    let answer = unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST,
        )
    };
    answer == IDYES
}

#[cfg(not(windows))]
fn show_box_yes_no(title: &str, text: &str) -> bool {
    eprintln!("{title}: {text}");
    false
}

/// A test's asker for [`ask_yes_no`]; `None` restores the real message box.
#[cfg(test)]
pub fn test_asker(asker: Option<fn(&str, &str) -> bool>) {
    *ASKER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = asker;
}

/// The words of the start's question about a save a crashed run left behind: what the file is, and
/// that loading it is the player's choice.
pub fn crash_save_offer_text(path: &Path) -> String {
    format!(
        "OpenForce did not finish its last game normally.\n\n\
         The game was saved as:\n{}\n\n\
         Do you want to load it now? (No keeps the file: it is in the save list under its own \
         name.)",
        path.display()
    )
}

// ----- the hook ---------------------------------------------------------------------------------

/// The crash file of this run, once one was written (the emergency save's outcome is appended).
static LAST_CRASH: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The thread inside [`run_guarded`]: its panic is reported by the guard once the save was
/// tried, so the hook leaves the dialog to it.
static GUARDED: Mutex<Option<ThreadId>> = Mutex::new(None);

fn report_of(info: &std::panic::PanicHookInfo<'_>) -> PanicReport {
    let message = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "(a panic with no text)".to_string()
    };
    PanicReport {
        message,
        location: info
            .location()
            .map_or_else(|| "unknown".to_string(), ToString::to_string),
        thread: std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string(),
        backtrace: std::backtrace::Backtrace::force_capture().to_string(),
    }
}

/// Record a panic: the game log (if open) and a crash file beside it. Returns the crash file.
fn record_panic(report: &PanicReport) -> Option<PathBuf> {
    let secs = crate::gamelog::now_secs();
    crate::gamelog::write_line(&format!(
        "FATAL: panic on thread '{}': {} at {}",
        report.thread, report.message, report.location
    ));
    let dir = crate::gamelog::log_dir()?;
    let log = crate::gamelog::log_path();
    let text = crash_text(report, secs, log.as_deref());
    // One crash file per run: a later panic is appended to the run's file even when the clock has
    // passed a second since the first (the name carries the time of the first).
    let earlier = LAST_CRASH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .filter(|p| p.parent() == Some(dir.as_path()) && p.is_file());
    let path = match earlier {
        Some(p) => {
            let mut file = std::fs::OpenOptions::new().append(true).open(&p).ok()?;
            std::io::Write::write_all(&mut file, text.as_bytes()).ok()?;
            file.sync_all().ok()?;
            p
        }
        None => write_crash_file(&dir, secs, std::process::id(), &text).ok()?,
    };
    crate::gamelog::write_line(&format!("FATAL: crash report: {}", path.display()));
    *LAST_CRASH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(path.clone());
    Some(path)
}

/// Install the panic hook of a normal run. The previous hook (the standard one, or the ledger's)
/// still runs after the report is written. Idempotent in effect: call once at start.
pub fn install_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let report = report_of(info);
        let crash = record_panic(&report);
        previous(info);
        let guarded_here = GUARDED
            .lock()
            .map(|g| *g == Some(std::thread::current().id()))
            .unwrap_or(false);
        if !guarded_here {
            let log = crate::gamelog::log_path();
            show_once(
                "OpenForce - error",
                &panic_dialog_text(&report, crash.as_deref(), log.as_deref(), None),
            );
        }
    }));
}

/// Run `run` over `state`; when it panics, try `save` over the same state (after the unwind has
/// ended `run`'s borrows), record the outcome, show the one dialog and let the panic go on.
///
/// `save` returns the written file or the reason it failed; a panic inside it counts as a
/// failure. The panic hook sees the guarded thread and leaves the dialog to this function.
///
/// The game calls it around its window loop (`shell::options::guard_live`); a panic then ends the
/// run with the player's game saved (ROBUST-01-06).
pub fn run_guarded<S, T>(
    state: &mut S,
    run: impl FnOnce(&mut S) -> T,
    save: impl FnOnce(&mut S) -> Result<PathBuf, String>,
) -> T {
    let me = std::thread::current().id();
    *GUARDED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(me);
    let result = catch_unwind(AssertUnwindSafe(|| run(&mut *state)));
    *GUARDED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    match result {
        Ok(value) => value,
        Err(payload) => {
            let saved = match catch_unwind(AssertUnwindSafe(|| save(&mut *state))) {
                Ok(outcome) => outcome,
                Err(_) => Err("the save itself failed with an internal error".to_string()),
            };
            finish_guarded_panic(payload.as_ref(), &saved);
            resume_unwind(payload)
        }
    }
}

/// After a guarded panic: the emergency save's outcome into the log and the crash file, then the
/// dialog.
fn finish_guarded_panic(payload: &(dyn Any + Send), saved: &Result<PathBuf, String>) {
    let line = match saved {
        Ok(path) => format!("emergency save written: {}", path.display()),
        Err(why) => format!("emergency save failed: {why}"),
    };
    crate::gamelog::write_line(&format!("FATAL: {line}"));
    let crash = LAST_CRASH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(path) = &crash {
        if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(path) {
            let _ = std::io::Write::write_all(&mut file, format!("\n{line}\n").as_bytes());
        }
    }
    let message = payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(a panic with no text)".to_string());
    let report = PanicReport {
        message,
        location: String::new(),
        thread: String::new(),
        backtrace: String::new(),
    };
    let log = crate::gamelog::log_path();
    show_once(
        "OpenForce - error",
        &panic_dialog_text(&report, crash.as_deref(), log.as_deref(), Some(saved)),
    );
}

// ----- device errors and start-up errors --------------------------------------------------------

/// How long a GPU error's hook waits for the running game's emergency save before the process
/// ends anyway. The loop answers within a frame; a stuck loop costs this wait and no more.
pub const DEVICE_SAVE_WAIT: Duration = Duration::from_secs(5);

/// The thread that holds the shell (set once at start). A device error raised on this thread
/// cannot wait for a save: the game is borrowed inside the call that failed.
static MAIN_THREAD: Mutex<Option<ThreadId>> = Mutex::new(None);

/// A device error waiting for the game's answer, as its exit code.
static DEVICE_LOSS: Mutex<Option<i32>> = Mutex::new(None);

/// The answer the game gave, once it has one.
static DEVICE_SAVED: Mutex<Option<Result<PathBuf, String>>> = Mutex::new(None);

/// Wakes the hook's wait when the game answers.
static DEVICE_ANSWERED: Condvar = Condvar::new();

/// Only the first device error of a run asks for a save.
static DEVICE_ASKED: AtomicBool = AtomicBool::new(false);

/// Tell the crash handling which thread runs the game loop (call once, at start).
pub fn set_main_thread() {
    *MAIN_THREAD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::thread::current().id());
}

/// The exit code of a device loss the running game has not answered yet (ROBUST-01-04): the app's
/// frame asks here, writes its emergency save and then ends the process with this code.
pub fn device_loss_waiting() -> Option<i32> {
    *DEVICE_LOSS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The game's answer to [`device_loss_waiting`]: the emergency save's file, or why it failed.
pub fn device_saved(outcome: Result<PathBuf, String>) {
    *DEVICE_SAVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(outcome);
    *DEVICE_LOSS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    DEVICE_ANSWERED.notify_all();
}

/// Publish a device loss as the hook does, without the hook (a test's).
#[cfg(test)]
pub fn test_request_device_loss(code: i32) {
    *DEVICE_LOSS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(code);
}

/// Ask the running game for its emergency save and wait (at most [`DEVICE_SAVE_WAIT`]) for the
/// answer. `None` when none can be expected: no loop thread is known, the error came from that
/// thread itself (the game is borrowed inside the failed call), or this run already asked.
fn ask_the_game_for_a_save(code: i32) -> Option<Result<PathBuf, String>> {
    if DEVICE_ASKED.swap(true, Ordering::SeqCst) {
        return None;
    }
    let main = *MAIN_THREAD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if main == Some(std::thread::current().id()) {
        return None;
    }
    let deadline = Instant::now() + DEVICE_SAVE_WAIT;
    let mut saved = DEVICE_SAVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *saved = None;
    *DEVICE_LOSS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(code);
    loop {
        if saved.is_some() {
            break;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let (guard, timeout) = DEVICE_ANSWERED
            .wait_timeout(saved, left)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        saved = guard;
        if saved.is_some() || timeout.timed_out() {
            break;
        }
    }
    let outcome = saved.clone();
    if outcome.is_none() {
        // Nobody answered: the process ends as it did before, without a save.
        *DEVICE_LOSS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
    outcome
}

/// The GPU error hook (`sf_render::gpu::set_device_error_hook`): called just before the process
/// ends with `code`. Writes the log line and a crash file, asks the running game for its emergency
/// save (ROBUST-01-06), and tells the player.
///
/// Returns `true` when the end is **deferred** (ROBUST-01-10): the error was raised on the loop's
/// own thread, inside the call that failed, where the game cannot be saved. The loss is published
/// and the next frame saves and ends the process ([`end_after_device_loss`]); a watchdog ends it
/// after [`DEVICE_SAVE_WAIT`] if no frame comes. `false` ends the process now (the caller's exit).
pub fn device_error(text: &str, code: i32) -> bool {
    crate::gamelog::write_line(&format!("FATAL: {text} (exit code {code})"));
    if defer_on_loop_thread(text, code) {
        return true;
    }
    let saved = ask_the_game_for_a_save(code);
    finish_device_error(text, code, saved.as_ref());
    DEVICE_FINISHED.store(true, Ordering::SeqCst);
    false
}

/// What an unhandled native fault says: `native fault 0xC0000005 at 0x7FF6...` (G1-NEW-2).
/// The filter itself formats by hand into a stack buffer (`fault_line_bytes`); this
/// named form stays for tests and the spec's wording.
#[cfg(any(windows, test))]
#[allow(dead_code)]
pub fn native_fault_line(code: u32, address: usize) -> String {
    format!("FATAL: native fault 0x{code:08X} at 0x{address:X}")
}

/// The last native fault's code and address (auditshell76, REPORT.md:431): the
/// unhandled-exception filter stores them lock-free and writes them with a stack
/// buffer through `WriteFile` - no allocation, no locking, no logging helpers on the
/// faulting thread, where a stack overflow or a held lock would re-fault or hang
/// instead of letting the process die with the fault's exit code.
#[cfg(windows)]
static FAULT_CODE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cfg(windows)]
static FAULT_ADDRESS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The `native-fault.txt` path snapshot for the filter: fixed cells a normal-context
/// writer refreshes (`note_fault_file`) and the filter reads lock-free. The path is
/// `dir.join("native-fault.txt")` for the harness dir, else the log dir at install.
#[cfg(windows)]
const FAULT_PATH_CELLS: usize = 512;
#[cfg(windows)]
static FAULT_PATH: std::sync::OnceLock<Box<[std::sync::atomic::AtomicU16]>> =
    std::sync::OnceLock::new();
#[cfg(windows)]
static FAULT_PATH_LEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(windows)]
fn fault_path_cells() -> &'static [std::sync::atomic::AtomicU16] {
    FAULT_PATH.get_or_init(|| {
        (0..FAULT_PATH_CELLS)
            .map(|_| std::sync::atomic::AtomicU16::new(0))
            .collect::<Vec<_>>()
            .into_boxed_slice()
    })
}

/// Refresh the filter's `native-fault.txt` path from `dir` (a normal-context call:
/// installing the trace, or naming the harness folder).
#[cfg(windows)]
fn note_fault_file(dir: &Path) {
    use std::os::windows::ffi::OsStrExt;
    let cells = fault_path_cells();
    let wide: Vec<u16> = dir
        .join("native-fault.txt")
        .as_os_str()
        .encode_wide()
        .collect();
    let n = wide.len().min(cells.len());
    for (i, c) in wide.iter().take(n).enumerate() {
        if let Some(cell) = cells.get(i) {
            cell.store(*c, Ordering::Relaxed);
        }
    }
    FAULT_PATH_LEN.store(n, Ordering::Release);
}

/// The fault line in `out` (the same bytes [`native_fault_line`] prints, plus the
/// newline), formatted by hand into the caller's stack buffer: no allocation.
#[cfg(any(windows, test))]
fn fault_line_bytes(code: u32, address: usize, out: &mut [u8]) -> usize {
    fn put(out: &mut [u8], mut pos: usize, bytes: &[u8]) -> usize {
        for &b in bytes {
            if let Some(slot) = out.get_mut(pos) {
                *slot = b;
            }
            pos += 1;
        }
        pos
    }
    fn hex(out: &mut [u8], mut pos: usize, mut v: u64, min_digits: usize) -> usize {
        let mut digits = [0u8; 16];
        let mut n = 0usize;
        loop {
            let d = (v & 0xF) as u8;
            if let Some(slot) = digits.get_mut(n) {
                *slot = if d < 10 { b'0' + d } else { b'A' + d - 10 };
            }
            n += 1;
            v >>= 4;
            if v == 0 && n >= min_digits {
                break;
            }
        }
        while n > 0 {
            n -= 1;
            if let Some(d) = digits.get(n) {
                if let Some(slot) = out.get_mut(pos) {
                    *slot = *d;
                }
            }
            pos += 1;
        }
        pos
    }
    let mut pos = put(out, 0, b"FATAL: native fault 0x");
    pos = hex(out, pos, u64::from(code), 8);
    pos = put(out, pos, b" at 0x");
    pos = hex(out, pos, address as u64, 1);
    put(out, pos, b"\n")
}

/// Capture a native fault for the record and write its line to stderr and to
/// `native-fault.txt` (when a folder was noted): lock-free stores, a stack buffer,
/// and plain `WriteFile` - safe on a faulting thread with an exhausted stack or a
/// held log lock (auditshell76, REPORT.md:431). The game-log copy the old filter
/// wrote through `gamelog::write_line` is gone with the helpers; stderr and the
/// fault file carry the same bytes.
#[cfg(windows)]
fn capture_native_fault(code: u32, address: usize) {
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL,
    };
    // `WriteFile` is behind windows-sys' `Win32_System_IO` feature, which this crate
    // does not enable; declare the kernel32 entry directly (no new dependency).
    #[link(name = "kernel32")]
    extern "system" {
        fn WriteFile(
            handle: *mut std::ffi::c_void,
            buffer: *const u8,
            to_write: u32,
            written: *mut u32,
            overlapped: *mut std::ffi::c_void,
        ) -> i32;
    }
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};
    FAULT_CODE.store(code, Ordering::Relaxed);
    FAULT_ADDRESS.store(address, Ordering::Relaxed);
    let mut buf = [0u8; 64];
    let n = fault_line_bytes(code, address, &mut buf).min(buf.len());
    let Some(line) = buf.get(..n) else {
        return;
    };
    let line_len = u32::try_from(line.len()).unwrap_or(u32::MAX);
    // SAFETY: plain Win32 calls on handles the system gave us, with our stack buffer.
    unsafe {
        let err = GetStdHandle(STD_ERROR_HANDLE);
        if !err.is_null() && err != INVALID_HANDLE_VALUE {
            let mut written = 0u32;
            let _ = WriteFile(
                err,
                line.as_ptr(),
                line_len,
                &mut written,
                std::ptr::null_mut(),
            );
        }
        if let Some(cells) = FAULT_PATH.get() {
            let len = FAULT_PATH_LEN
                .load(Ordering::Acquire)
                .min(cells.len())
                .min(FAULT_PATH_CELLS);
            if len > 0 {
                let mut path = [0u16; FAULT_PATH_CELLS + 1];
                for (i, slot) in path.iter_mut().take(len).enumerate() {
                    if let Some(cell) = cells.get(i) {
                        *slot = cell.load(Ordering::Relaxed);
                    }
                }
                let file = CreateFileW(
                    path.as_ptr(),
                    GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    CREATE_ALWAYS,
                    FILE_ATTRIBUTE_NORMAL,
                    std::ptr::null_mut(),
                );
                if !file.is_null() && file != INVALID_HANDLE_VALUE {
                    let mut written = 0u32;
                    let _ = WriteFile(
                        file,
                        line.as_ptr(),
                        line_len,
                        &mut written,
                        std::ptr::null_mut(),
                    );
                    let _ = CloseHandle(file);
                }
            }
        }
    }
}

/// A native fault (an access violation in a driver, a stack overflow outside Rust's guard) ends
/// the process with no panic and no message: the filter captures its code and address
/// lock-free and writes the line to stderr and `native-fault.txt` (G1-NEW-2), then the
/// system's own handling (and exit code) follows.
#[cfg(windows)]
pub fn install_native_fault_trace() {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SetUnhandledExceptionFilter, EXCEPTION_POINTERS,
    };
    if let Some(dir) = crate::gamelog::log_dir() {
        note_fault_file(&dir);
    }
    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes a valid pointer pair for the duration of the call.
        let record = unsafe { info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) };
        if let Some(record) = record {
            capture_native_fault(
                record.ExceptionCode as u32,
                record.ExceptionAddress as usize,
            );
        }
        0 // EXCEPTION_CONTINUE_SEARCH: the system's own handling (and exit code) follows
    }
    // SAFETY: `filter` is an `extern "system"` function with the filter's signature.
    unsafe {
        SetUnhandledExceptionFilter(Some(filter));
    }
}

/// No native fault filter off Windows.
#[cfg(not(windows))]
pub fn install_native_fault_trace() {}

/// A device error waiting to be finished by the loop's next frame: its text and exit code.
static DEVICE_DEFERRED: Mutex<Option<(String, i32)>> = Mutex::new(None);

/// Set once the hook (on another thread) has written the crash file and the dialog.
static DEVICE_FINISHED: AtomicBool = AtomicBool::new(false);

/// The folder a harness run's crash files go to (its run folder); a player's go beside the log.
static HARNESS_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// A harness run (`--serve`, `--scenario`) names its run folder, so a device error leaves its crash
/// file there although there is no game log (ROBUST-01-10).
pub fn set_harness_dir(dir: &Path) {
    *HARNESS_DIR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(dir.to_path_buf());
    // The fault filter reads its fault-file path lock-free (auditshell76).
    #[cfg(windows)]
    note_fault_file(dir);
}

/// An error raised on the loop's own thread: publish it for the next frame, start the watchdog,
/// and keep deferring any further error until the process ends.
fn defer_on_loop_thread(text: &str, code: i32) -> bool {
    let main = *MAIN_THREAD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if main != Some(std::thread::current().id()) {
        return false;
    }
    if DEVICE_ASKED.swap(true, Ordering::SeqCst) {
        // A second error behind the first: the end is already on its way.
        return DEVICE_DEFERRED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some();
    }
    *DEVICE_SAVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    *DEVICE_DEFERRED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((text.to_string(), code));
    *DEVICE_LOSS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(code);
    std::thread::spawn(|| {
        std::thread::sleep(DEVICE_SAVE_WAIT);
        // No frame came (a stuck loop): end without a save, as the first design did.
        if let Some(code) = finish_deferred() {
            std::process::exit(code);
        }
    });
    true
}

/// Finish a deferred device error (crash file, dialog) with the save the game made, if any.
/// `None` when nothing is deferred or another caller already finished it.
pub fn finish_deferred() -> Option<i32> {
    let (text, code) = DEVICE_DEFERRED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()?;
    let saved = DEVICE_SAVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    finish_device_error(&text, code, saved.as_ref());
    Some(code)
}

/// The frame's end of a device loss, after it wrote the emergency save ([`device_saved`]): finish
/// the deferred error, or - when the hook's own thread is finishing it - give that thread a moment
/// to write its crash file, then end the process with the error's code.
pub fn end_after_device_loss(code: i32) -> ! {
    if let Some(done) = finish_deferred() {
        std::process::exit(done);
    }
    let until = Instant::now() + Duration::from_secs(3);
    while !DEVICE_FINISHED.load(Ordering::SeqCst) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::process::exit(code)
}

/// The crash file and the dialog of a device error, with the emergency save's outcome.
fn finish_device_error(text: &str, code: i32, saved: Option<&Result<PathBuf, String>>) {
    let log = crate::gamelog::log_path();
    let dir = crate::gamelog::log_dir().or_else(|| {
        HARNESS_DIR
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    });
    let crash = dir.and_then(|dir| {
        let secs = crate::gamelog::now_secs();
        let saved_line = match saved {
            Some(Ok(path)) => format!("emergency save written: {}\n", path.display()),
            Some(Err(why)) => format!("emergency save failed: {why}\n"),
            None => "no emergency save\n".to_string(),
        };
        let body = format!(
            "OpenForce {} ({}) graphics device error\ntime: {} UTC\nexit code: {code}\n{saved_line}\
             {text}\ngame log: {}\n",
            env!("CARGO_PKG_VERSION"),
            env!("OPENFORCE_GIT"),
            crate::gamelog::stamp_utc(secs),
            log.as_ref()
                .map_or_else(|| "(none)".to_string(), |p| p.display().to_string()),
        );
        write_crash_file(&dir, secs, std::process::id(), &body).ok()
    });
    show_once(
        "OpenForce - graphics error",
        &device_dialog_text(text, code, crash.as_deref(), log.as_deref(), saved),
    );
}

/// A run that could not start (no install, a refused option): the log line and, for a player,
/// the dialog - a GUI program has no console to say it on.
pub fn startup_error(error: &str) {
    crate::gamelog::write_line(&format!("FATAL: {error}"));
    let log = crate::gamelog::log_path();
    show_once(
        "OpenForce - cannot start",
        &startup_dialog_text(error, log.as_deref()),
    );
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
pub(crate) mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of-crash-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn report() -> PanicReport {
        PanicReport {
            message: "index out of range\nsecond line".to_string(),
            location: "apps/openforce/src/play.rs:10:5".to_string(),
            thread: "main".to_string(),
            backtrace: "   0: openforce::play::tick".to_string(),
        }
    }

    #[test]
    fn the_crash_file_holds_the_message_the_place_the_thread_and_the_backtrace() {
        let dir = temp("file");
        let log = dir.join("openforce-x.log");
        let text = crash_text(&report(), 1_795_083_330, Some(&log));
        let path = write_crash_file(&dir, 1_795_083_330, 77, &text).unwrap();
        assert_eq!(
            path.file_name().unwrap().to_string_lossy(),
            "crash-20261119-101530-77.txt"
        );
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("panic: index out of range"), "{written}");
        assert!(
            written.contains("at: apps/openforce/src/play.rs:10:5"),
            "{written}"
        );
        assert!(written.contains("thread: main"), "{written}");
        assert!(
            written.contains("backtrace:\n   0: openforce::play::tick"),
            "{written}"
        );
        assert!(written.contains("time: 20261119-101530 UTC"), "{written}");
        assert!(written.contains(&log.display().to_string()), "{written}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_newest_crash_files_stay() {
        let dir = temp("rotate");
        for i in 0..13u64 {
            write_crash_file(&dir, i * 3600, 1, "x").unwrap();
        }
        let n = std::fs::read_dir(&dir).unwrap().flatten().count();
        assert_eq!(n, crate::gamelog::KEEP_CRASHES);
        assert!(!dir.join(crash_file_name(0, 1)).exists());
        assert!(dir.join(crash_file_name(12 * 3600, 1)).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_emergency_save_has_a_name_that_says_what_it_is() {
        assert_eq!(
            emergency_save_name("Ana", 1_795_083_330),
            "Ana~CRASH-20261119-101530.sav"
        );
        // A player name with characters a file cannot hold, and none at all.
        assert_eq!(
            emergency_save_name("A/b:c", 0),
            "Abc~CRASH-19700101-000000.sav"
        );
        assert_eq!(
            emergency_save_name("", 0),
            "Player~CRASH-19700101-000000.sav"
        );
    }

    #[test]
    fn the_dialog_names_the_files_and_what_happened_to_the_game() {
        let crash = PathBuf::from("C:/logs/crash-1.txt");
        let log = PathBuf::from("C:/logs/openforce-1.log");
        let none = panic_dialog_text(&report(), Some(&crash), Some(&log), None);
        assert!(none.contains("internal error"), "{none}");
        assert!(
            none.contains("index out of range") && !none.contains("second line"),
            "{none}"
        );
        assert!(none.contains("C:/logs/crash-1.txt") && none.contains("C:/logs/openforce-1.log"));
        assert!(none.contains("saves were not touched"), "{none}");
        let ok = Ok(PathBuf::from("C:/saves/Ana~CRASH-1.sav"));
        let saved = panic_dialog_text(&report(), Some(&crash), Some(&log), Some(&ok));
        assert!(
            saved.contains("Your game was saved as:\nC:/saves/Ana~CRASH-1.sav"),
            "{saved}"
        );
        let failed = Err("no running game".to_string());
        let lost = panic_dialog_text(&report(), Some(&crash), None, Some(&failed));
        assert!(
            lost.contains("could not be saved automatically (no running game)"),
            "{lost}"
        );
    }

    #[test]
    fn a_gpu_dialog_names_the_fix_for_each_kind_of_loss() {
        let log = PathBuf::from("L.log");
        let oom = device_dialog_text("environment: GPU out of memory", 87, None, Some(&log), None);
        assert!(
            oom.contains("ran out of memory") && oom.contains("lower the resolution"),
            "{oom}"
        );
        assert!(oom.contains("saves were not touched"), "{oom}");
        let lost = device_dialog_text("environment: GPU device lost", 88, None, Some(&log), None);
        assert!(lost.contains("device was lost") && lost.contains("update the graphics driver"));
        let other = device_dialog_text("wgpu error: x", 101, None, Some(&log), None);
        assert!(
            other.contains("driver reported an error") && other.contains("L.log"),
            "{other}"
        );
        // The game's own save before the process ended is named instead (ROBUST-01-06).
        let saved = Ok(PathBuf::from("C:/saves/Ana~CRASH-1.sav"));
        let with = device_dialog_text("wgpu error: x", 101, None, None, Some(&saved));
        assert!(
            with.contains("Your game was saved as:\nC:/saves/Ana~CRASH-1.sav"),
            "{with}"
        );
        let failed = Err("there is no running game to save".to_string());
        let without = device_dialog_text("wgpu error: x", 101, None, None, Some(&failed));
        assert!(
            without.contains("could not be saved automatically (there is no running game"),
            "{without}"
        );
    }

    #[test]
    fn a_native_fault_names_its_code_and_address() {
        assert_eq!(
            native_fault_line(0xC000_0005, 0x7FF6_1234),
            "FATAL: native fault 0xC0000005 at 0x7FF61234"
        );
    }

    /// auditshell76 (REPORT.md:431): the filter's stack-buffer line is the
    /// `native_fault_line` bytes plus the newline, for small and full-width values.
    #[test]
    fn the_stack_buffer_fault_line_matches_the_named_line() {
        for (code, address) in [
            (0xC000_0005u32, 0x7FF6_1234usize),
            (0, 0),
            (0xFFFF_FFFF, usize::MAX),
            (0x8000_0003, 0x10),
        ] {
            let mut buf = [0u8; 64];
            let n = fault_line_bytes(code, address, &mut buf);
            let mut want = native_fault_line(code, address).into_bytes();
            want.push(b'\n');
            assert_eq!(
                buf.get(..n),
                Some(want.as_slice()),
                "{code:#X} at {address:#X}"
            );
        }
    }

    /// auditshell76 (REPORT.md:431): capturing a fault stores its code and address
    /// lock-free (the filter's whole state), readable afterwards.
    #[cfg(windows)]
    #[test]
    fn a_captured_fault_keeps_its_code_and_address() {
        capture_native_fault(0xC000_0005, 0x1234);
        assert_eq!(FAULT_CODE.load(Ordering::Relaxed), 0xC000_0005);
        assert_eq!(FAULT_ADDRESS.load(Ordering::Relaxed), 0x1234);
    }

    /// auditshell76 (REPORT.md:431): the unhandled-exception filter must not allocate,
    /// lock or do helper file IO. The child (this test re-run under an env flag) holds
    /// the harness-dir lock across a deliberate access violation: a filter that locks
    /// or goes through the log helpers cannot write `native-fault.txt` then (and a
    /// locking one hangs), while a lock-free capture plus a stack-buffer `WriteFile`
    /// still leaves the file and lets the process die with the fault's exit code.
    #[cfg(windows)]
    #[test]
    fn a_native_fault_under_a_held_lock_still_terminates_with_its_code() {
        if std::env::var_os("AUDITSHELL76_FAULT_CHILD").is_some() {
            let dir = PathBuf::from(
                std::env::var_os("AUDITSHELL76_FAULT_DIR").expect("the parent names the folder"),
            );
            set_harness_dir(&dir);
            install_native_fault_trace();
            // Hold the lock the old filter needed, then fault on this thread.
            let _held = HARNESS_DIR
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // SAFETY: deliberate fault injection in the child process only.
            unsafe {
                std::ptr::null_mut::<u8>().write_volatile(1);
            }
            return;
        }
        let dir = temp("fault76");
        let exe = std::env::current_exe().expect("the test binary's path");
        let mut child = std::process::Command::new(exe)
            .arg("a_native_fault_under_a_held_lock_still_terminates_with_its_code")
            .arg("--nocapture")
            .env("AUDITSHELL76_FAULT_CHILD", "1")
            .env("AUDITSHELL76_FAULT_DIR", &dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn the fault child");
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            match child.try_wait().expect("the fault child's status") {
                Some(status) => break Some(status),
                None if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                None => break None,
            }
        };
        let Some(status) = status else {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the fault child hung instead of terminating with the fault code");
        };
        assert_eq!(
            status.code(),
            Some(0xC000_0005u32 as i32),
            "the process must die with the access violation's exit code"
        );
        let fault = std::fs::read_to_string(dir.join("native-fault.txt"))
            .expect("the filter left native-fault.txt although the harness lock was held");
        assert!(fault.contains("native fault 0xC0000005"), "{fault}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The device tests share the process-wide hand-over statics; the shell's device-loss test
    /// (`shell::saving`) takes the same lock (`device_test_lock`).
    pub(crate) static DEVICE_TEST: Mutex<()> = Mutex::new(());

    /// The lock every test that raises or answers a device loss holds (flake48: the shell's
    /// answer could clear a request this module's tests were waiting on).
    pub(crate) fn device_test_lock() -> std::sync::MutexGuard<'static, ()> {
        DEVICE_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// G4-NEW-1 (ROBUST-01-10): a loss raised on the loop's own thread - the way wgpu reports it,
    /// from inside a submit - is deferred (the hook returns `true`, so `sf_render::gpu` does not
    /// exit), the next frame's answer carries the emergency save, and the end writes the crash
    /// file into a harness run's folder (no game log there) naming that save, with the code 88.
    #[test]
    fn a_device_loss_on_the_loop_thread_is_deferred_saved_and_recorded() {
        let _serial = DEVICE_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _log = crate::gamelog::TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        set_main_thread();
        DEVICE_ASKED.store(false, Ordering::SeqCst);
        let dir = temp("loss");
        set_harness_dir(&dir);
        let text = "environment: GPU device lost (Unknown): Unexpected error variant";
        assert!(
            device_error(text, 88),
            "the loop thread's error defers the end"
        );
        assert_eq!(
            device_loss_waiting(),
            Some(88),
            "the frame finds the request"
        );
        assert!(
            device_error("wgpu error: second", 101),
            "an error behind the first keeps deferring"
        );
        // The frame: the emergency save, then the end.
        device_saved(Ok(PathBuf::from("Ana~CRASH-1.sav")));
        assert_eq!(
            finish_deferred(),
            Some(88),
            "the first error's code ends the run"
        );
        assert_eq!(finish_deferred(), None, "finished once");
        let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(files.len(), 1, "one crash file in the run folder");
        let body = std::fs::read_to_string(files[0].path()).unwrap();
        assert!(body.contains("exit code: 88"), "{body}");
        assert!(
            body.contains("emergency save written: Ana~CRASH-1.sav"),
            "{body}"
        );
        assert!(body.contains("GPU device lost"), "{body}");
        *HARNESS_DIR.lock().unwrap() = None;
        DEVICE_ASKED.store(false, Ordering::SeqCst);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The hand-over a device error makes (ROBUST-01-04/06): the hook, on its own thread, asks the
    /// loop's thread for the emergency save and waits for the answer; an error raised on the loop's
    /// own thread does not wait, and a second error asks no second time.
    #[test]
    fn a_device_error_asks_the_loop_thread_for_its_save_and_waits() {
        let _serial = DEVICE_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        set_main_thread();
        DEVICE_ASKED.store(false, Ordering::SeqCst);
        let asking =
            std::thread::spawn(|| ask_the_game_for_a_save(sf_render::gpu::EXIT_GPU_DEVICE_LOST));
        // Wait for the request the way the frame would find it.
        let mut waited = 0;
        while device_loss_waiting().is_none() && waited < 2_000 {
            std::thread::sleep(Duration::from_millis(1));
            waited += 1;
        }
        assert_eq!(
            device_loss_waiting(),
            Some(sf_render::gpu::EXIT_GPU_DEVICE_LOST),
            "the frame reads the loss and its exit code"
        );
        assert!(
            ask_the_game_for_a_save(101).is_none(),
            "one ask per run: the second error does not stack waits"
        );
        device_saved(Ok(PathBuf::from("Ana~CRASH-1.sav")));
        assert_eq!(device_loss_waiting(), None, "the request is answered");
        let answer = asking.join().unwrap();
        assert_eq!(
            answer,
            Some(Ok(PathBuf::from("Ana~CRASH-1.sav"))),
            "the hook got the game's save"
        );

        // The loop's own thread cannot wait for a save: the game is borrowed inside the failed
        // call, and the process ends as it did before.
        DEVICE_ASKED.store(false, Ordering::SeqCst);
        assert_eq!(ask_the_game_for_a_save(88), None);
        assert_eq!(device_loss_waiting(), None, "nothing is left waiting");
    }

    /// The start's question (ROBUST-01-06) names the file and is answerable; a run that may not
    /// open a dialog never blocks and never says yes.
    #[test]
    fn the_offer_of_an_emergency_save_names_the_file() {
        let text = crash_save_offer_text(Path::new("C:/saves/Ana~CRASH-1.sav"));
        assert!(
            text.contains("did not finish its last game normally"),
            "{text}"
        );
        assert!(text.contains("C:/saves/Ana~CRASH-1.sav"), "{text}");
        assert!(text.contains("Do you want to load it now?"), "{text}");
        let _g = crate::gamelog::TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = temp("offer");
        let (file, path) = crate::gamelog::create(&dir, 5, 5, &["head".to_string()]).unwrap();
        crate::gamelog::test_open(file, &path, &dir);
        *ASKER.lock().unwrap() = Some(|_, _| true);
        std::env::remove_var("OPENFORCE_NO_DIALOG");
        assert!(
            !ask_yes_no("t", "x"),
            "a harness run (not a player's) opens no dialog and never answers yes"
        );
        let (file, _) = crate::gamelog::create(&dir, 5, 5, &["head".to_string()]).unwrap();
        crate::gamelog::test_open_player(file, &path, &dir);
        assert!(ask_yes_no("t", "x"), "the test's asker answered yes");
        *ASKER.lock().unwrap() = None;
        crate::gamelog::test_close();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_start_up_error_is_shown_with_the_log_path() {
        let text = startup_dialog_text("no game install found", Some(Path::new("L.log")));
        assert!(text.starts_with("OpenForce could not start."), "{text}");
        assert!(text.contains("no game install found") && text.contains("L.log"));
    }

    /// The guard: a panic in the loop unwinds out of it, the save runs on the same state after
    /// the borrow ended and sees what the loop had done, its outcome reaches the crash file, and
    /// the panic goes on. A save that panics too is a failed save, not a second crash.
    #[test]
    fn a_guarded_panic_tries_the_save_once_on_the_state_the_loop_left_and_goes_on() {
        let _g = crate::gamelog::TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = temp("guard");
        let (file, path) = crate::gamelog::create(&dir, 1, 1, &["head".to_string()]).unwrap();
        crate::gamelog::test_open(file, &path, &dir);
        let crash_path = write_crash_file(&dir, 2, 1, "report\n").unwrap();
        *LAST_CRASH.lock().unwrap() = Some(crash_path.clone());
        std::panic::set_hook(Box::new(|_| {}));

        let mut ticks = 0u32;
        let mut saved_at = None;
        let caught = catch_unwind(AssertUnwindSafe(|| {
            run_guarded(
                &mut ticks,
                |t| {
                    *t += 41;
                    *t += 1;
                    panic!("the loop broke");
                },
                |t| {
                    saved_at = Some(*t);
                    Ok(PathBuf::from("Ana~CRASH-x.sav"))
                },
            )
        }));
        let payload = caught.unwrap_err();
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"the loop broke"));
        assert_eq!(saved_at, Some(42), "the save saw the loop's state");
        assert!(GUARDED.lock().unwrap().is_none());
        let crash = std::fs::read_to_string(&crash_path).unwrap();
        assert!(
            crash.contains("emergency save written: Ana~CRASH-x.sav"),
            "{crash}"
        );
        let log = std::fs::read_to_string(&path).unwrap();
        assert!(
            log.contains("FATAL: emergency save written: Ana~CRASH-x.sav"),
            "{log}"
        );

        // A save that panics is a failed save, and the original panic still comes out.
        let mut n = 0u8;
        let caught = catch_unwind(AssertUnwindSafe(|| {
            run_guarded(
                &mut n,
                |_| panic!("first"),
                |_| -> Result<PathBuf, String> { panic!("second") },
            )
        }));
        assert_eq!(caught.unwrap_err().downcast_ref::<&str>(), Some(&"first"));
        let crash = std::fs::read_to_string(&crash_path).unwrap();
        assert!(
            crash.contains("emergency save failed: the save itself failed"),
            "{crash}"
        );

        // No panic: the value comes back and the save is never called.
        let mut m = 1u8;
        let out = run_guarded(&mut m, |v| *v + 1, |_| panic!("not called"));
        assert_eq!(out, 2);
        let _ = std::panic::take_hook();
        crate::gamelog::test_close();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The hook, end to end: a panic writes the log line and the crash file (named in the log),
    /// then asks for the one dialog, whose text names both files; a second panic adds to the file
    /// but opens no second dialog.
    #[test]
    fn the_hook_writes_the_files_and_shows_one_dialog() {
        let _g = crate::gamelog::TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
        fn record(_title: &str, text: &str) {
            SHOWN.lock().unwrap().push(text.to_string());
        }
        let dir = temp("hook");
        let (file, path) = crate::gamelog::create(&dir, 3, 3, &["head".to_string()]).unwrap();
        crate::gamelog::test_open_player(file, &path, &dir);
        *PRESENTER.lock().unwrap() = Some(record);
        DIALOG_SHOWN.store(false, Ordering::SeqCst);
        std::env::remove_var("OPENFORCE_NO_DIALOG");
        let before = std::panic::take_hook();
        std::panic::set_hook(before);
        install_hook();
        let _ = catch_unwind(|| panic!("the player's crash"));
        let _ = catch_unwind(|| panic!("a second one"));
        let _ = std::panic::take_hook();
        *PRESENTER.lock().unwrap() = None;
        let log = std::fs::read_to_string(&path).unwrap();
        assert!(log.contains("FATAL: panic on thread"), "{log}");
        assert!(log.contains("the player's crash"), "{log}");
        assert!(log.contains("FATAL: crash report: "), "{log}");
        let crashes: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("crash-")
            })
            .collect();
        assert_eq!(crashes.len(), 1, "{crashes:?}");
        let crash = std::fs::read_to_string(&crashes[0]).unwrap();
        assert!(crash.contains("panic: the player's crash"), "{crash}");
        assert!(
            crash.contains("panic: a second one"),
            "the second panic is appended: {crash}"
        );
        assert!(crash.contains("backtrace:"), "{crash}");
        let shown = SHOWN.lock().unwrap().clone();
        assert_eq!(shown.len(), 1, "one dialog only: {shown:?}");
        assert!(shown[0].contains("the player's crash"), "{}", shown[0]);
        assert!(
            shown[0].contains(&crashes[0].display().to_string()),
            "{}",
            shown[0]
        );
        assert!(
            shown[0].contains(&path.display().to_string()),
            "{}",
            shown[0]
        );
        crate::gamelog::test_close();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

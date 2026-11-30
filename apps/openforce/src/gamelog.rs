// SPDX-License-Identifier: GPL-3.0-or-later
//! The game's own log file (FEATURE-001, `docs/spec/ROBUST-01.md`).
//!
//! The original writes `Log.txt` into its data folder on every run (`-nologfile` turns it off,
//! `-logfile` names another; `Eng_Window_WinMain` 0x005F0C20) and shows a message box for a fatal
//! error (`-nomessagebox` suppresses it). OpenForce did neither: its notes, Lua fault blocks and
//! GPU errors went to the console it was started from, and a double-click had a console window
//! that closed with the game.
//!
//! This module gives a normal run
//!
//! * **one log file per run**, `openforce-<UTC date>-<time>-<pid>.log`, in
//!   [`sf_install::logs_dir`] (`<exe>\logs`, the openforce folder the copy runs from, as the
//!   original writes into its own folder; the per-user `%LOCALAPPDATA%\OpenForce\logs` only when
//!   that folder cannot be written, or the folder `--log-dir` / `OPENFORCE_LOG_DIR` names); the
//!   newest [`KEEP_LOGS`] stay;
//! * a **tee** of everything the game prints: the process's stdout and stderr handles are
//!   re-pointed at a pipe whose reader writes each chunk to the log (every line stamped with the
//!   seconds since the start) and on to the handle the game was given, so a terminal, a harness
//!   pipe or a redirect still receives exactly what it received before;
//! * on Windows a release exe is a **GUI-subsystem program**: no console window opens on a
//!   double-click. Started from a terminal it attaches to that terminal's console
//!   ([`attach_console`]); `--console` opens a console window when there is none.
//!
//! Lines that report an error are written through to the disk at once ([`is_error_line`]), so a
//! crash right after loses nothing. The panic hook, the GPU error hook and the start-up error
//! write into the same file through [`write_line`] (`crate::crash`).
//!
//! Only a **normal run** logs by default ([`mode_for`]): the windowed game started with no
//! command or `run`. `--version`, `--help`, `--smoke`, the capture and scenario paths, `--serve`
//! and the tooling commands leave the player's folder alone (a test suite must not push the
//! player's real logs out); `--log-dir` or `OPENFORCE_LOG_DIR` turns the log on for any of them.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How many run logs stay in the folder (the newest, this run's included).
pub const KEEP_LOGS: usize = 10;
/// How many crash files stay.
pub const KEEP_CRASHES: usize = 10;
/// The log files' name start and end.
const LOG_PREFIX: &str = "openforce-";
const LOG_EXT: &str = ".log";

/// Whether and where this run writes the game log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// No game log (`--version`, `--help`, tooling, scenario and smoke runs).
    Off,
    /// A normal run of the game: the player's log folder, crash dialogs allowed.
    Player,
    /// A run that was told where to log (`--log-dir`, `OPENFORCE_LOG_DIR`): that folder, and no
    /// dialogs (a harness is not watching a message box).
    Forced(PathBuf),
}

/// The run's mode from its raw command line and the environment's log folder. Pure.
pub fn mode_for(argv: &[String], env_log_dir: Option<&Path>) -> Mode {
    let mut command: Option<&str> = None;
    let mut forced: Option<PathBuf> = None;
    let mut tooling = false;
    let mut i = 0usize;
    while let Some(token) = argv.get(i) {
        i = i.saturating_add(1);
        let Some(rest) = token.strip_prefix("--") else {
            if command.is_none() {
                command = Some(token);
            }
            continue;
        };
        let (name, inline) = match rest.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (rest, None),
        };
        let takes_value = crate::args::VALUE_OPTIONS.contains(&name);
        let value = match inline {
            Some(v) => Some(v),
            None if takes_value => {
                let v = argv.get(i).cloned();
                i = i.saturating_add(1);
                v
            }
            None => None,
        };
        if name == "log-dir" {
            forced = value.filter(|v| !v.is_empty()).map(PathBuf::from);
        }
        // What makes a run a harness or a tool: it says so on the command line.
        if matches!(
            name,
            "version"
                | "help"
                | "smoke"
                | "headless"
                | "scenario"
                | "serve"
                | "frames"
                | "steps"
                | "max-frames"
                | "out"
                | "metadata"
        ) {
            tooling = true;
        }
    }
    if let Some(dir) = forced {
        return Mode::Forced(dir);
    }
    if let Some(dir) = env_log_dir.filter(|d| !d.as_os_str().is_empty()) {
        return Mode::Forced(dir.to_path_buf());
    }
    if tooling || !matches!(command, None | Some("run")) {
        return Mode::Off;
    }
    Mode::Player
}

// ----- file names and rotation ------------------------------------------------------------------

/// `YYYYMMDD-HHMMSS` (UTC) of a time given as seconds since the Unix epoch. Names sort in time
/// order, which is what the rotation relies on.
pub fn stamp_utc(secs: u64) -> String {
    let days = secs / 86_400;
    let rem = secs % 86_400;
    // Civil date from the day count (days since 1970-01-01), the era-based algorithm.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}

/// The seconds since the Unix epoch now (0 when the clock is before it).
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The file name of a run's log.
pub fn log_file_name(secs: u64, pid: u32) -> String {
    format!("{LOG_PREFIX}{}-{pid}{LOG_EXT}", stamp_utc(secs))
}

/// Delete the oldest files in `dir` named `<prefix>*<ext>` until at most `keep` remain. The names
/// carry the time, so the sorted order is the age order. Returns the files removed. A folder
/// that cannot be read leaves everything alone.
pub fn rotate(dir: &Path, prefix: &str, ext: &str, keep: usize) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with(prefix) && n.ends_with(ext))
        .collect();
    names.sort();
    let surplus = names.len().saturating_sub(keep);
    let mut removed = Vec::new();
    for name in names.into_iter().take(surplus) {
        let path = dir.join(&name);
        if std::fs::remove_file(&path).is_ok() {
            removed.push(path);
        }
    }
    removed
}

// ----- line stamping and the error test ---------------------------------------------------------

/// Whether a line reports an error (it is written through to the disk at once). Deliberately
/// wide: a false positive costs one `fsync`.
pub fn is_error_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    [
        "error",
        "panic",
        "fatal",
        "fault",
        "failed",
        "device lost",
        "out of memory",
    ]
    .iter()
    .any(|word| lower.contains(word))
}

/// Puts `[+S.mmms] ` at the start of every line of a byte stream that arrives in arbitrary
/// chunks.
#[derive(Debug)]
pub struct Stamper {
    at_line_start: bool,
}

impl Default for Stamper {
    fn default() -> Self {
        Self {
            at_line_start: true,
        }
    }
}

impl Stamper {
    /// `chunk` with the stamp (`elapsed`) in front of every line that starts in it.
    pub fn feed(&mut self, chunk: &[u8], elapsed: Duration) -> Vec<u8> {
        let stamp = format!("[+{:>8.3}s] ", elapsed.as_secs_f64());
        let mut out = Vec::with_capacity(chunk.len() + 16);
        for piece in chunk.split_inclusive(|b| *b == b'\n') {
            if self.at_line_start {
                out.extend_from_slice(stamp.as_bytes());
            }
            out.extend_from_slice(piece);
            self.at_line_start = piece.last() == Some(&b'\n');
        }
        out
    }
}

// ----- the log file -----------------------------------------------------------------------------

/// The open log: the file, where it is, and when the run began.
struct Sink {
    file: File,
    path: PathBuf,
    dir: PathBuf,
    began: Instant,
    stamper: Stamper,
    /// Whether this run may show a dialog (a normal player run).
    player: bool,
}

#[cfg(not(test))]
static SINK: Mutex<Option<Sink>> = Mutex::new(None);

// In the tests the log slot is **per thread**: every test runs on its own thread and the panic
// hook runs on the panicking thread, so a test's log (and the hook's dialog, which needs a
// player's log open) cannot be replaced, closed or written by a test running beside it.
#[cfg(test)]
thread_local! {
    static SINK: std::cell::RefCell<Option<Sink>> = const { std::cell::RefCell::new(None) };
}

#[cfg(not(test))]
fn sink<T>(f: impl FnOnce(&mut Option<Sink>) -> T) -> T {
    let mut guard = SINK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(&mut guard)
}

#[cfg(test)]
fn sink<T>(f: impl FnOnce(&mut Option<Sink>) -> T) -> T {
    SINK.with(|slot| f(&mut slot.borrow_mut()))
}

/// Write `bytes` (already text) to the log, stamped; written through to the disk when it holds
/// an error line.
fn write_bytes(bytes: &[u8]) {
    sink(|slot| {
        let Some(s) = slot.as_mut() else {
            return;
        };
        let stamped = s.stamper.feed(bytes, s.began.elapsed());
        let _ = s.file.write_all(&stamped);
        if is_error_line(&String::from_utf8_lossy(bytes)) {
            let _ = s.file.sync_data();
        }
    });
}

/// One line of the game's own into the log (not to the console): the panic hook's, the device
/// error hook's and the start-up error's.
pub fn write_line(text: &str) {
    let mut line = text.to_string();
    if !line.ends_with('\n') {
        line.push('\n');
    }
    write_bytes(line.as_bytes());
}

/// The tests share one process and one panic hook (the log slot is per thread, above): the tests
/// that install or take the hook take this lock.
///
#[cfg(test)]
pub static TEST_SERIAL: Mutex<()> = Mutex::new(());

/// Open `file` as the run's log without starting the tees (a test's).
#[cfg(test)]
pub fn test_open(file: File, path: &Path, dir: &Path) {
    test_open_as(file, path, dir, false);
}

/// The same, as a player's run (dialogs allowed).
#[cfg(test)]
pub fn test_open_player(file: File, path: &Path, dir: &Path) {
    test_open_as(file, path, dir, true);
}

#[cfg(test)]
fn test_open_as(file: File, path: &Path, dir: &Path, player: bool) {
    sink(|slot| {
        *slot = Some(Sink {
            file,
            path: path.to_path_buf(),
            dir: dir.to_path_buf(),
            began: Instant::now(),
            stamper: Stamper::default(),
            player,
        });
    });
}

/// Close the test's log.
#[cfg(test)]
pub fn test_close() {
    sink(|slot| *slot = None);
}

/// Whether a log is open.
#[cfg(test)]
pub fn is_open() -> bool {
    sink(|slot| slot.is_some())
}

/// The path of this run's log, when one is open.
pub fn log_path() -> Option<PathBuf> {
    sink(|slot| slot.as_ref().map(|s| s.path.clone()))
}

/// The folder of this run's log (crash files go beside it), when one is open.
pub fn log_dir() -> Option<PathBuf> {
    sink(|slot| slot.as_ref().map(|s| s.dir.clone()))
}

/// A player's run whose log folder could not be written: there is no log, but the dialogs of a
/// fatal error still open (a GUI program has no other way to say it).
static PLAYER_WITHOUT_LOG: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether this run is a player's (dialogs may open).
pub fn is_player_run() -> bool {
    sink(|slot| slot.as_ref().is_some_and(|s| s.player))
        || PLAYER_WITHOUT_LOG.load(std::sync::atomic::Ordering::Relaxed)
}

/// Make the file for a run: the folder, the rotation (so that with this one the newest
/// [`KEEP_LOGS`] remain), the file and its header.
pub fn create(
    dir: &Path,
    secs: u64,
    pid: u32,
    header: &[String],
) -> std::io::Result<(File, PathBuf)> {
    std::fs::create_dir_all(dir)?;
    rotate(dir, LOG_PREFIX, LOG_EXT, KEEP_LOGS.saturating_sub(1));
    let path = dir.join(log_file_name(secs, pid));
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    for line in header {
        writeln!(file, "{line}")?;
    }
    Ok((file, path))
}

/// The header lines of a log: what ran, where from, with what.
fn header(secs: u64, argv: &[String]) -> Vec<String> {
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "(unknown)".to_string());
    vec![
        format!(
            "OpenForce {} ({})",
            env!("CARGO_PKG_VERSION"),
            env!("OPENFORCE_GIT")
        ),
        format!("started: {} UTC", stamp_utc(secs)),
        format!(
            "system: {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
        format!("exe: {exe}"),
        format!("arguments: {argv:?}"),
        "-----".to_string(),
    ]
}

// ----- starting and finishing -------------------------------------------------------------------

/// Open the log for `mode` and start copying the process's output into it. Returns `None` (the
/// game runs on, with no log) when the mode is off or the folder cannot be written. Says whether a
/// log was opened.
pub fn start(mode: &Mode, argv: &[String]) -> bool {
    let (dir, player) = match mode {
        Mode::Off => return false,
        Mode::Player => (sf_install::logs_dir(sf_install::exe_dir().as_deref()), true),
        Mode::Forced(dir) => (dir.clone(), false),
    };
    let secs = now_secs();
    let (file, path) = match create(&dir, secs, std::process::id(), &header(secs, argv)) {
        Ok(made) => made,
        Err(e) => {
            eprintln!(
                "openforce: no game log (cannot write {}: {e})",
                dir.display()
            );
            if player {
                PLAYER_WITHOUT_LOG.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            return false;
        }
    };
    sink(|slot| {
        *slot = Some(Sink {
            file,
            path,
            dir,
            began: Instant::now(),
            stamper: Stamper::default(),
            player,
        });
    });
    os::start_tees();
    true
}

/// Give the process's output back to what it was and let the readers write their last bytes.
/// Waits at most two seconds. The log stays open (the hooks may still write).
pub fn finish() {
    os::finish_tees(Duration::from_secs(2));
    sink(|slot| {
        if let Some(s) = slot.as_mut() {
            let _ = s.file.sync_data();
        }
    });
}

/// Copy a stream into the log and on to where it went before. Returns when the stream ends.
/// `forward` receives the raw bytes; the log gets them stamped.
pub fn pump(mut from: impl Read, mut forward: impl FnMut(&[u8])) {
    let mut buf = vec![0u8; 8192];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        let Some(chunk) = buf.get(..n) else {
            return;
        };
        write_bytes(chunk);
        forward(chunk);
    }
}

/// One running copy of a stream: the thread's end signal, so [`finish`] can wait for it.
struct Tee {
    done: Receiver<()>,
    restore: Box<dyn FnOnce() + Send>,
}

/// Run `pump` on a thread that signals when the stream ended.
fn spawn_pump(
    from: impl Read + Send + 'static,
    forward: impl FnMut(&[u8]) + Send + 'static,
    restore: Box<dyn FnOnce() + Send>,
) -> Option<Tee> {
    let (tx, done): (Sender<()>, Receiver<()>) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("game-log".to_string())
        .spawn(move || {
            pump(from, forward);
            let _ = tx.send(());
        })
        .ok()?;
    Some(Tee { done, restore })
}

static TEES: Mutex<Vec<Tee>> = Mutex::new(Vec::new());

fn tees<T>(f: impl FnOnce(&mut Vec<Tee>) -> T) -> T {
    let mut guard = TEES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(&mut guard)
}

/// Text from a byte stream that may end in the middle of a character: the valid part, and the
/// bytes to carry to the next chunk.
#[cfg(any(windows, test))]
pub fn split_utf8(bytes: &[u8]) -> (String, Vec<u8>) {
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_string(), Vec::new()),
        Err(e) => {
            let good = e.valid_up_to();
            let head = bytes.get(..good).unwrap_or(&[]);
            let tail = bytes.get(good..).unwrap_or(&[]);
            if e.error_len().is_none() {
                // An incomplete character at the end: carry it.
                (String::from_utf8_lossy(head).into_owned(), tail.to_vec())
            } else {
                // Bytes that are not UTF-8: show them replaced, carry nothing.
                (String::from_utf8_lossy(bytes).into_owned(), Vec::new())
            }
        }
    }
}

// ----- the platform: the console and the output handles -----------------------------------------

/// Windows: attach to the console the exe was started from, or open one for `--console`.
/// Elsewhere (and when the output already goes somewhere) nothing to do.
pub fn attach_console(argv: &[String]) {
    os::attach_console(argv.iter().any(|a| a == "--console"));
}

#[cfg(windows)]
mod os {
    use super::{spawn_pump, split_utf8, tees, Tee};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Console::{
        AllocConsole, AttachConsole, GetConsoleMode, GetStdHandle, SetStdHandle, WriteConsoleW,
        ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
    };

    /// Where a stream's bytes go on.
    type Forward = Box<dyn FnMut(&[u8]) + Send>;

    fn valid(h: HANDLE) -> bool {
        !h.is_null() && h != INVALID_HANDLE_VALUE
    }

    pub fn attach_console(new_window: bool) {
        // SAFETY: plain Win32 calls with no pointers of ours beyond the NUL-terminated name.
        unsafe {
            let out = GetStdHandle(STD_OUTPUT_HANDLE);
            let err = GetStdHandle(STD_ERROR_HANDLE);
            // Output that already goes somewhere (a pipe, a file, a console) is left alone.
            if valid(out) && valid(err) {
                return;
            }
            let attached =
                AttachConsole(ATTACH_PARENT_PROCESS) != 0 || (new_window && AllocConsole() != 0);
            if !attached {
                return;
            }
            let name: Vec<u16> = "CONOUT$\0".encode_utf16().collect();
            let console = CreateFileW(
                name.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            );
            if !valid(console) {
                return;
            }
            if !valid(out) {
                SetStdHandle(STD_OUTPUT_HANDLE, console);
            }
            if !valid(err) {
                SetStdHandle(STD_ERROR_HANDLE, console);
            }
        }
    }

    /// Where a stream's bytes go on: a console is written as text, anything else as bytes.
    fn forwarder(orig: HANDLE) -> Forward {
        if !valid(orig) {
            return Box::new(|_| {});
        }
        // `HANDLE` is a raw pointer (not `Send`): carry its address.
        let address = orig as usize;
        let mut mode = 0u32;
        // SAFETY: `orig` is a handle the process was given; the mode out-pointer is ours.
        let is_console = unsafe { GetConsoleMode(orig, &mut mode) } != 0;
        if is_console {
            let mut carry: Vec<u8> = Vec::new();
            Box::new(move |bytes: &[u8]| {
                carry.extend_from_slice(bytes);
                let (text, rest) = split_utf8(&carry);
                carry = rest;
                let wide: Vec<u16> = text.encode_utf16().collect();
                let mut written = 0u32;
                // SAFETY: the buffer and its length are ours; the handle outlives the thread.
                unsafe {
                    WriteConsoleW(
                        address as HANDLE,
                        wide.as_ptr().cast(),
                        u32::try_from(wide.len()).unwrap_or(u32::MAX),
                        &mut written,
                        std::ptr::null(),
                    );
                }
            })
        } else {
            // SAFETY: the handle is the process's own; `ManuallyDrop` keeps it from being closed.
            let file = std::mem::ManuallyDrop::new(unsafe {
                std::fs::File::from_raw_handle(address as HANDLE)
            });
            Box::new(move |bytes: &[u8]| {
                use std::io::Write;
                let mut f: &std::fs::File = &file;
                let _ = f.write_all(bytes);
            })
        }
    }

    /// Re-point one standard handle at a pipe the log's thread reads.
    fn tee(id: u32) -> Option<Tee> {
        let (reader, writer) = std::io::pipe().ok()?;
        // SAFETY: reading the process's own standard handle.
        let orig = unsafe { GetStdHandle(id) };
        let forward = forwarder(orig);
        let handle = writer.as_raw_handle();
        // SAFETY: `handle` is the pipe's write end, kept alive until `restore` runs.
        if unsafe { SetStdHandle(id, handle) } == 0 {
            return None;
        }
        let address = orig as usize;
        let restore = Box::new(move || {
            // SAFETY: gives the original handle back, then closes the pipe's write end so the
            // reader sees the end of the stream.
            unsafe {
                SetStdHandle(id, address as HANDLE);
            }
            drop(writer);
        });
        spawn_pump(reader, forward, restore)
    }

    pub fn start_tees() {
        for id in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            if let Some(t) = tee(id) {
                tees(|v| v.push(t));
            }
        }
    }

    pub fn finish_tees(wait: Duration) {
        let list: Vec<Tee> = tees(std::mem::take);
        let deadline = std::time::Instant::now() + wait;
        for t in list {
            (t.restore)();
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let _ = t.done.recv_timeout(left);
        }
    }
}

#[cfg(unix)]
mod os {
    use super::{spawn_pump, tees, Tee};
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::time::Duration;

    pub fn attach_console(_new_window: bool) {}

    /// Re-point one standard descriptor at a pipe the log's thread reads.
    fn tee(fd: i32) -> Option<Tee> {
        let (reader, writer) = std::io::pipe().ok()?;
        // SAFETY: duplicating and re-pointing the process's own descriptors; `forward_fd` is a
        // fresh descriptor this code owns, `saved` a second one kept to give the stream back.
        let (forward_fd, saved) = unsafe { (libc::dup(fd), libc::dup(fd)) };
        if forward_fd < 0 || saved < 0 {
            return None;
        }
        // SAFETY: as above; `writer` stays open until `restore` runs.
        if unsafe { libc::dup2(writer.as_raw_fd(), fd) } < 0 {
            return None;
        }
        // SAFETY: `forward_fd` is open, owned by nobody else.
        let mut forward_file = unsafe { std::fs::File::from_raw_fd(forward_fd) };
        let restore = Box::new(move || {
            // SAFETY: gives the original descriptor back and closes the saved copy.
            unsafe {
                libc::dup2(saved, fd);
                libc::close(saved);
            }
            drop(writer);
        });
        spawn_pump(
            reader,
            move |bytes: &[u8]| {
                let _ = forward_file.write_all(bytes);
            },
            restore,
        )
    }

    pub fn start_tees() {
        for fd in [1, 2] {
            if let Some(t) = tee(fd) {
                tees(|v| v.push(t));
            }
        }
    }

    pub fn finish_tees(wait: Duration) {
        let list: Vec<Tee> = tees(std::mem::take);
        let deadline = std::time::Instant::now() + wait;
        for t in list {
            (t.restore)();
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let _ = t.done.recv_timeout(left);
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod os {
    use std::time::Duration;
    pub fn attach_console(_new_window: bool) {}
    pub fn start_tees() {}
    pub fn finish_tees(_wait: Duration) {}
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of-gamelog-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn the_stamp_is_the_utc_date_and_time() {
        assert_eq!(stamp_utc(0), "19700101-000000");
        // 2026-11-19 10:15:30 UTC.
        assert_eq!(stamp_utc(1_795_083_330), "20261119-101530");
        // A leap day and the turn of a year.
        assert_eq!(stamp_utc(951_782_400), "20000229-000000");
        assert_eq!(stamp_utc(1_704_067_199), "20231231-235959");
        assert_eq!(log_file_name(0, 42), "openforce-19700101-000000-42.log");
    }

    /// FEATURE-001: the oldest logs go, the newest N stay, and only log files are touched.
    #[test]
    fn rotation_keeps_the_newest_and_nothing_else() {
        let dir = temp("rotate");
        for secs in 0..13u64 {
            std::fs::write(dir.join(log_file_name(secs * 86_400, 7)), "x").unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "keep").unwrap();
        std::fs::write(dir.join("crash-20260101-000000.txt"), "keep").unwrap();
        let removed = rotate(&dir, LOG_PREFIX, LOG_EXT, 9);
        assert_eq!(removed.len(), 4, "{removed:?}");
        let left: Vec<String> = {
            let mut v: Vec<String> = std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().into_string().unwrap())
                .collect();
            v.sort();
            v
        };
        assert_eq!(left.iter().filter(|n| n.ends_with(".log")).count(), 9);
        // The oldest four are the ones that went.
        assert!(!left.contains(&log_file_name(0, 7)));
        assert!(!left.contains(&log_file_name(3 * 86_400, 7)));
        assert!(left.contains(&log_file_name(4 * 86_400, 7)));
        assert!(left.contains(&log_file_name(12 * 86_400, 7)));
        assert!(left.contains(&"notes.txt".to_string()));
        assert!(left.contains(&"crash-20260101-000000.txt".to_string()));
        // A folder that is not there is not an error.
        assert!(rotate(&dir.join("absent"), LOG_PREFIX, LOG_EXT, 1).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Creating a run's log keeps the newest `KEEP_LOGS` including the new one, and writes the
    /// header.
    #[test]
    fn a_new_log_leaves_ten_files_with_its_header() {
        let dir = temp("create");
        for secs in 0..12u64 {
            std::fs::write(dir.join(log_file_name(secs * 60, 1)), "old").unwrap();
        }
        let (file, path) = create(
            &dir,
            100_000,
            9,
            &["OpenForce test".to_string(), "-----".to_string()],
        )
        .unwrap();
        drop(file);
        let logs: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".log"))
            .collect();
        assert_eq!(logs.len(), KEEP_LOGS);
        assert!(path.is_file());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("OpenForce test\n-----"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_stamper_marks_each_line_once_across_chunks() {
        let mut s = Stamper::default();
        let t = Duration::from_millis(1_500);
        let a = s.feed(b"one\ntw", t);
        let b = s.feed(b"o\nthree\n", Duration::from_secs(3));
        let text = String::from_utf8([a, b].concat()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(lines[0].starts_with("[+   1.500s] one"), "{text}");
        // The second line began in the first chunk: it carries that chunk's stamp, once.
        assert!(lines[1].starts_with("[+   1.500s] two"), "{text}");
        assert!(lines[2].starts_with("[+   3.000s] three"), "{text}");
    }

    #[test]
    fn error_lines_are_the_ones_that_say_so() {
        assert!(is_error_line("lua error: script/p7/n1.lua:3: boom"));
        assert!(is_error_line("environment: GPU device lost (Unknown): x"));
        assert!(is_error_line(
            "spellforce: the end-of-session save failed: no"
        ));
        assert!(!is_error_line(
            "spellforce: install: C:/SpellForce (found Steam)"
        ));
    }

    #[test]
    fn a_character_split_between_chunks_is_carried() {
        // "ü" is two bytes; the chunk ends after the first.
        let (text, carry) = split_utf8(&[b'a', 0xC3]);
        assert_eq!(text, "a");
        assert_eq!(carry, vec![0xC3]);
        let (text, carry) = split_utf8(&[0xC3, 0xBC, b'b']);
        assert_eq!(text, "üb");
        assert!(carry.is_empty());
        // Bytes that are no UTF-8 are shown replaced, not carried forever.
        let (text, carry) = split_utf8(&[0xFF, b'c']);
        assert!(text.ends_with('c') && carry.is_empty(), "{text:?}");
    }

    #[test]
    fn only_a_normal_run_logs_by_default() {
        let none = None;
        assert_eq!(mode_for(&[], none), Mode::Player);
        assert_eq!(mode_for(&argv(&["run"]), none), Mode::Player);
        assert_eq!(
            mode_for(
                &argv(&["--install", "D:/x", "--no-intro", "--console"]),
                none
            ),
            Mode::Player
        );
        for off in [
            argv(&["--version"]),
            argv(&["--help"]),
            argv(&["--smoke"]),
            argv(&["--headless", "--steps", "3"]),
            argv(&["--scenario", "intro"]),
            argv(&["--serve", "127.0.0.1:0"]),
            argv(&["sheet", "render"]),
            argv(&["play", "--map", "a.map"]),
            argv(&["--frames", "5"]),
        ] {
            assert_eq!(mode_for(&off, none), Mode::Off, "{off:?}");
        }
        // A named folder turns it on for any of them, and no dialog then.
        assert_eq!(
            mode_for(&argv(&["--scenario", "x", "--log-dir", "L"]), none),
            Mode::Forced(PathBuf::from("L"))
        );
        assert_eq!(
            mode_for(&argv(&["--serve=a", "--log-dir=M"]), none),
            Mode::Forced(PathBuf::from("M"))
        );
        let env = PathBuf::from("E");
        assert_eq!(
            mode_for(&argv(&["--smoke"]), Some(&env)),
            Mode::Forced(env.clone())
        );
        assert_eq!(mode_for(&[], Some(&env)), Mode::Forced(env));
        // The value of a value option is not mistaken for the command.
        assert_eq!(mode_for(&argv(&["--title", "sheet"]), none), Mode::Player);
    }

    /// The tee's reader: everything the game prints reaches the log (stamped) and the original
    /// destination (raw), in order, and an error line is on disk when the pump returns.
    #[test]
    fn a_pumped_stream_reaches_the_log_and_the_old_destination() {
        let _g = TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = temp("pump");
        let (file, path) = create(&dir, 5, 5, &["head".to_string()]).unwrap();
        test_open(file, &path, &dir);
        let text = "spellforce: install: C:/Game (found Steam)\nlua error: p1/n2.lua:9: boom\n";
        let mut forwarded: Vec<u8> = Vec::new();
        pump(std::io::Cursor::new(text.as_bytes().to_vec()), |chunk| {
            forwarded.extend_from_slice(chunk)
        });
        write_line("a line of the game's own");
        assert_eq!(forwarded, text.as_bytes());
        assert!(is_open() && !is_player_run());
        assert_eq!(log_path().as_deref(), Some(path.as_path()));
        test_close();
        let logged = std::fs::read_to_string(&path).unwrap();
        assert!(logged.starts_with("head\n"), "{logged}");
        assert!(
            logged.contains("] spellforce: install: C:/Game (found Steam)\n"),
            "{logged}"
        );
        assert!(
            logged.contains("] lua error: p1/n2.lua:9: boom\n"),
            "{logged}"
        );
        assert!(logged.contains("] a line of the game's own\n"), "{logged}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

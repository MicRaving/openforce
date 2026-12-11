// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor's log file: `editor.log` in the same folder the game writes its logs to.
//!
//! A release editor on Windows is a GUI program (`windows_subsystem = "windows"` in `main.rs`):
//! a double-click opens no console, so everything the editor prints - and every panic - would go
//! nowhere. This module gives one run one log file:
//!
//! * **the folder** is the game's own rule, shared in `sf-install` ([`sf_install::logs_dir`]):
//!   `OPENFORCE_LOG_DIR` when set (a lane's or a test's own folder), else `<exe dir>\logs`, and the
//!   per-user `OpenForce\logs` folder only when the exe's folder cannot be written;
//! * **the file** is `editor.log`; the previous run's log is rotated to
//!   `editor-<UTC stamp>-<pid>.log` when a run starts and the newest [`KEEP_LOGS`] runs stay (the
//!   game keeps the newest ten of its timestamped logs the same way);
//! * **the tee** copies everything the process writes to stdout and stderr into the log (each
//!   line stamped with the seconds since the start) and on to where it went before, so a
//!   terminal, a scenario runner or a redirect still receives exactly what it received before;
//! * **the panic hook** writes the panic's thread, place and message into the log before the
//!   default hook prints it (which is teed too, so it is in the log twice at worst - never
//!   absent).
//!
//! Only the editor's normal start logs ([`start`] from `main`); the unit tests open a file in a
//! temporary folder with the same [`open`] the run uses, without any tee.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The log file of the current run.
pub const LOG_NAME: &str = "editor.log";
/// How many runs' logs stay in the folder (this run's included).
pub const KEEP_LOGS: usize = 10;
/// The start of a rotated log's name (`editor-<stamp>-<pid>.log`).
const ROTATED_PREFIX: &str = "editor-";
const LOG_EXT: &str = ".log";

/// The folder this run's log goes to: the game's log folder rule.
pub fn logs_dir() -> PathBuf {
    sf_install::logs_dir(sf_install::exe_dir().as_deref())
}

// ----- the stamp and the line stamper ------------------------------------------------------------

/// `YYYYMMDD-HHMMSS` (UTC) of seconds since the Unix epoch. Names sort in time order, which is
/// what the rotation relies on.
pub fn stamp_utc(secs: u64) -> String {
    let days = secs / 86_400;
    let rem = secs % 86_400;
    // The civil date from a day count (days since 1970-01-01), the era-based algorithm.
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
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Puts `[+S.mmms] ` at the start of every line of a byte stream that arrives in arbitrary
/// chunks.
#[derive(Debug, Default)]
pub struct Stamper {
    at_line_start: bool,
}

impl Stamper {
    fn new() -> Self {
        Self {
            at_line_start: true,
        }
    }

    /// `chunk` with the stamp (`elapsed`) in front of every line that starts in it.
    pub fn feed(&mut self, chunk: &[u8], elapsed: Duration) -> Vec<u8> {
        let stamp = format!("[+{:>8.3}s] ", elapsed.as_secs_f64());
        let mut out = Vec::with_capacity(chunk.len() + stamp.len());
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

// ----- the log file ------------------------------------------------------------------------------

/// The open log: the file and when the run began.
struct Sink {
    file: File,
    began: Instant,
    stamper: Stamper,
}

#[cfg(not(test))]
static SINK: Mutex<Option<Sink>> = Mutex::new(None);

// In the tests the log slot is per thread: the editor's tests run side by side and a test's log
// must not be replaced or written by another.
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

/// Write `bytes` (text) to the log, stamped; written through to the disk when it reports an
/// error, so a crash right after keeps the line.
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

/// Whether a line reports an error (it is written through to the disk at once).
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

/// One line of the editor's own into the log (not to the console): the panic hook's line.
pub fn write_line(text: &str) {
    let mut line = text.to_string();
    if !line.ends_with('\n') {
        line.push('\n');
    }
    write_bytes(line.as_bytes());
}

/// Remove the oldest rotated logs of `dir` until at most `keep` remain (this run's
/// `editor.log` is not one of them: its name has no `editor-` prefix). Returns the files
/// removed; an unreadable folder leaves everything alone.
fn prune(dir: &Path, keep: usize) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with(ROTATED_PREFIX) && n.ends_with(LOG_EXT))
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

/// Move the previous run's `editor.log` aside under its own write time and keep the newest
/// [`KEEP_LOGS`] runs in all. Returns the rotated files removed.
pub fn rotate(dir: &Path, now_secs: u64, pid: u32) -> Vec<PathBuf> {
    let current = dir.join(LOG_NAME);
    if let Ok(meta) = std::fs::metadata(&current) {
        if meta.len() > 0 {
            let written = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(now_secs, |d| d.as_secs());
            let name = format!("{ROTATED_PREFIX}{}-{pid}{LOG_EXT}", stamp_utc(written));
            let _ = std::fs::rename(&current, dir.join(name));
        }
    }
    prune(dir, KEEP_LOGS.saturating_sub(1))
}

/// The header lines of a log: what ran, where from, with what.
fn header(secs: u64, argv: &[String]) -> Vec<String> {
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "(unknown)".to_string());
    vec![
        format!("OpenForce Editor {}", env!("CARGO_PKG_VERSION")),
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

/// Start the run's log in `dir`: rotate the previous one, create `editor.log`, write its header.
/// The sink stays open until the process ends (a test closes it with [`test_close`]).
pub fn open(dir: &Path, argv: &[String]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let secs = now_secs();
    rotate(dir, secs, std::process::id());
    let path = dir.join(LOG_NAME);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&path)?;
    for line in header(secs, argv) {
        writeln!(file, "{line}")?;
    }
    sink(|slot| {
        *slot = Some(Sink {
            file,
            began: Instant::now(),
            stamper: Stamper::new(),
        });
    });
    Ok(path)
}

// ----- starting and finishing -------------------------------------------------------------------

/// Open the run's log and tee the process's output into it. Returns the log's path, or `None`
/// (the editor runs on) when the folder cannot be written.
pub fn start() -> Option<PathBuf> {
    let dir = logs_dir();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let path = match open(&dir, &argv) {
        Ok(path) => path,
        Err(e) => {
            eprintln!(
                "editor: no log (cannot write {}: {e})",
                dir.join(LOG_NAME).display()
            );
            return None;
        }
    };
    install_panic_hook();
    os::start_tees();
    Some(path)
}

/// Give the process's output back to what it was and let the readers write their last bytes
/// (at most two seconds). The log stays open: a late line still lands in it.
pub fn finish() {
    os::finish_tees(Duration::from_secs(2));
    sink(|slot| {
        if let Some(s) = slot.as_mut() {
            let _ = s.file.flush();
        }
    });
}

/// Write every panic into the log before the default hook prints it (which the tee also logs).
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("<unnamed>");
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "Box<dyn Any>".to_string());
        let place = info
            .location()
            .map(|l| format!(" at {l}"))
            .unwrap_or_default();
        write_line(&format!("panic in thread '{name}'{place}: {payload}"));
        previous(info);
    }));
}

// ----- the tee -----------------------------------------------------------------------------------

/// Copy a stream into the log and on to where it went before. Returns when the stream ends.
pub fn pump(mut from: impl std::io::Read, mut forward: impl FnMut(&[u8])) {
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
    done: std::sync::mpsc::Receiver<()>,
    restore: Box<dyn FnOnce() + Send>,
}

/// Run [`pump`] on a thread that signals when the stream ended.
fn spawn_pump(
    from: impl std::io::Read + Send + 'static,
    forward: impl FnMut(&[u8]) + Send + 'static,
    restore: Box<dyn FnOnce() + Send>,
) -> Option<Tee> {
    let (tx, done) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("editor-log".to_string())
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
/// bytes to carry to the next chunk. Only the Windows console forwarder needs it, and the tests.
#[cfg(any(windows, test))]
fn split_utf8(bytes: &[u8]) -> (String, Vec<u8>) {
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

#[cfg(windows)]
mod os {
    use super::{spawn_pump, split_utf8, tees, Tee};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetStdHandle, WriteConsoleW, STD_ERROR_HANDLE,
        STD_OUTPUT_HANDLE,
    };

    /// Where a stream's bytes go on.
    type Forward = Box<dyn FnMut(&[u8]) + Send>;

    fn valid(h: HANDLE) -> bool {
        !h.is_null() && h != INVALID_HANDLE_VALUE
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
    pub fn start_tees() {}
    pub fn finish_tees(_wait: Duration) {}
}

#[cfg(test)]
/// Close the test's log.
pub fn test_close() {
    sink(|slot| *slot = None);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of-editorlog-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_stamp_is_the_utc_date_and_time() {
        assert_eq!(stamp_utc(0), "19700101-000000");
        // 2026-11-19 10:15:30 UTC.
        assert_eq!(stamp_utc(1_795_083_330), "20261119-101530");
        assert_eq!(stamp_utc(951_782_400), "20000229-000000");
    }

    #[test]
    fn the_stamper_marks_each_line_once_across_chunks() {
        let mut s = Stamper::new();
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
        assert!(is_error_line("editor: failed to open the map"));
        assert!(is_error_line(
            "panic in thread 'main' at src/main.rs:1:1: boom"
        ));
        assert!(!is_error_line("editor: project saved"));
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

    /// The log file is written in the folder `OPENFORCE_LOG_DIR` names, with the header and every
    /// line written afterwards.
    #[test]
    fn the_log_is_written_to_the_named_folder() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = temp("named");
        let previous = std::env::var_os(sf_install::LOG_DIR_ENV);
        std::env::set_var(sf_install::LOG_DIR_ENV, &dir);
        assert_eq!(logs_dir(), dir);
        let path = open(&dir, &["--capture".to_string()]).unwrap();
        assert_eq!(path, dir.join(LOG_NAME));
        write_line("editor: a line of the run's own");
        test_close();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("OpenForce Editor "), "{text}");
        assert!(text.contains("arguments: [\"--capture\"]"), "{text}");
        assert!(
            text.contains("] editor: a line of the run's own\n"),
            "{text}"
        );
        match previous {
            Some(value) => std::env::set_var(sf_install::LOG_DIR_ENV, value),
            None => std::env::remove_var(sf_install::LOG_DIR_ENV),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A new run rotates the old `editor.log` and keeps the newest ten runs in all.
    #[test]
    fn a_new_run_rotates_the_old_log_and_keeps_ten() {
        let dir = temp("rotate");
        for secs in 0..12u64 {
            std::fs::write(
                dir.join(format!("editor-{}-1.log", stamp_utc(secs * 60))),
                "old",
            )
            .unwrap();
        }
        std::fs::write(dir.join(LOG_NAME), "the last run").unwrap();
        std::fs::write(dir.join("notes.txt"), "keep").unwrap();
        let removed = rotate(&dir, 100_000, 7);
        assert_eq!(removed.len(), 4, "{removed:?}");
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left.iter().filter(|n| n.ends_with(".log")).count(),
            KEEP_LOGS - 1
        );
        assert!(!left.contains(&format!("editor-{}-1.log", stamp_utc(0))));
        assert!(left.contains(&format!("editor-{}-1.log", stamp_utc(11 * 60))));
        assert!(left.contains(&"notes.txt".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A release editor on Windows is a GUI program: the attribute is in `main.rs`.
    #[test]
    fn the_release_editor_has_no_console_window() {
        let source = include_str!("main.rs");
        assert!(
            source.contains(
                "#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = \"windows\")]"
            ),
            "main.rs must keep the GUI-subsystem attribute"
        );
    }
}

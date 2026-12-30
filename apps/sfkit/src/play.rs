// SPDX-License-Identifier: GPL-3.0-or-later
//! `play.*`: the live playtest front (PLAYTEST-002/016, `docs/TESTING.md`, "Live playtest driver").
//!
//! The game is its own process: `play.start` spawns `openforce run --serve 127.0.0.1:0` with a
//! session folder of its own under `target/playtest/<id>`, hands it the run's settings (`hello`),
//! and writes `session.json` there (pid, address, folders). Every other command reconnects by id,
//! sends **one** request to the game's loopback driver and returns its reply, so sessions survive
//! between `sfkit` calls (and between CLI, control-channel and MCP calls), and several run side by
//! side, each in its own process, window (hidden by default), save folder and port.
//!
//! The request vocabulary is the game's (`apps/openforce/src/scenario/remote.rs`): the steps are
//! scenario lines (`click button ...`, `wait_until ...`, `setup ...`, `capture`, `quicksave`), the
//! reads are probe paths (`map.platform`, `quests.book`, `errors`, `cheats`...).
//!
//! A session writes outside the calling command's working directory by design: it is a separate
//! program with a run folder of its own, under the checkout's `target/playtest`
//! (`SFKIT_PLAYTEST_ROOT` overrides it).

use crate::commands::{safe_component, Context};
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The largest reply a call reads (a whole `script.gates` is a few hundred KB).
const MAX_REPLY: u64 = 64 << 20;
/// How long `play.start` waits for the game to print its address.
const LISTEN_WAIT: Duration = Duration::from_secs(120);
/// The default time one request may take (a `wait_until ... within 300s` fits).
const DEFAULT_TIMEOUT_S: u64 = 600;

fn schema(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(message.into())
}

fn io(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Io).context(message.into())
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

// ----- where sessions live -----------------------------------------------------------------------

/// The checkout this `sfkit` belongs to: `OPENFORCE_RUST_ROOT`, else the nearest parent of the
/// executable (then of the working directory) that holds a workspace `Cargo.toml` and `xtask/`.
fn rust_root(ctx: &Context) -> Option<PathBuf> {
    if let Some(root) = crate::commands::env_path("OPENFORCE_RUST_ROOT") {
        return Some(root);
    }
    let exe = std::env::current_exe().ok();
    let starts = exe.iter().chain(std::iter::once(&ctx.cwd));
    for start in starts {
        for dir in start.ancestors() {
            if dir.join("Cargo.toml").is_file() && dir.join("xtask").is_dir() {
                return Some(dir.to_path_buf());
            }
        }
    }
    None
}

/// The folder every session folder lives in.
pub fn playtest_root(ctx: &Context) -> R<PathBuf> {
    if let Some(root) = crate::commands::env_path("SFKIT_PLAYTEST_ROOT") {
        return Ok(root);
    }
    rust_root(ctx)
        .map(|r| r.join("target").join("playtest"))
        .ok_or_else(|| {
            schema(
                "no Rust checkout found for target/playtest: set OPENFORCE_RUST_ROOT or \
                 SFKIT_PLAYTEST_ROOT",
            )
        })
}

fn session_dir(ctx: &Context, id: &str) -> R<PathBuf> {
    Ok(playtest_root(ctx)?.join(safe_component(id)))
}

/// What `session.json` holds.
struct Record {
    id: String,
    dir: PathBuf,
    pid: u32,
    addr: String,
    run_dir: PathBuf,
    save_dir: PathBuf,
    exe: String,
    stopped: bool,
    raw: Value,
}

fn load(ctx: &Context, params: &Value) -> R<Record> {
    let id = params
        .get("session")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| schema("`session` (a session id from play.start) is required"))?;
    let dir = session_dir(ctx, id)?;
    let file = dir.join("session.json");
    let text = std::fs::read_to_string(&file).map_err(|e| {
        schema(format!(
            "no session '{id}' ({}: {e}); play.list names the sessions",
            file.display()
        ))
    })?;
    let raw: Value = serde_json::from_str(&text)
        .map_err(|e| io(format!("{} is not JSON: {e}", file.display())))?;
    let text_of = |k: &str| {
        raw.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    Ok(Record {
        id: safe_component(id),
        pid: raw
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok())
            .unwrap_or(0),
        addr: text_of("addr"),
        run_dir: PathBuf::from(text_of("run_dir")),
        save_dir: PathBuf::from(text_of("save_dir")),
        exe: text_of("exe"),
        stopped: raw.get("stopped").and_then(Value::as_bool).unwrap_or(false),
        dir,
        raw,
    })
}

fn save_record(record: &Record) -> R<()> {
    let text = serde_json::to_string_pretty(&record.raw)
        .map_err(|e| Error::new(ErrorKind::Internal).context(e.to_string()))?;
    std::fs::write(record.dir.join("session.json"), text)
        .map_err(|e| io(format!("write session.json: {e}")))
}

/// Say why sfkit itself is ending a session's process (G1-NEW-2: a kill that left no word anywhere
/// read as a mysterious silent end): `stopped`, `stop_reason`, `stopped_by` and whether the process
/// was still running go into `session.json`, and one line into the game's `stderr.txt`.
fn note_stop(record: &mut Record, reason: &str) {
    let was_running = alive(record.pid);
    if let Some(map) = record.raw.as_object_mut() {
        map.insert("stopped".into(), json!(true));
        map.insert("stopped_by".into(), json!("sfkit"));
        map.insert("stop_reason".into(), json!(reason));
        map.insert("was_running".into(), json!(was_running));
        map.insert("stopped_unix_ms".into(), json!(unix_ms() as u64));
    }
    record.stopped = true;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(record.dir.join("stderr.txt"))
    {
        let _ = writeln!(
            file,
            "play: sfkit stops pid {} ({}): {reason}",
            record.pid,
            if was_running {
                "still running"
            } else {
                "already gone"
            }
        );
    }
    let _ = save_record(record);
}

/// Say why sfkit leaves a pid alone (the record outlived its game, and the pid now belongs to
/// another program): the reason goes into `session.json` and one line into `stderr.txt`, and the
/// record is marked stopped so it is not retried.
fn note_refused(record: &mut Record, reason: &str) {
    if let Some(map) = record.raw.as_object_mut() {
        map.insert("stopped".into(), json!(true));
        map.insert("stopped_by".into(), json!("sfkit"));
        map.insert("stop_reason".into(), json!(reason));
        map.insert("was_running".into(), json!(true));
        map.insert("stopped_unix_ms".into(), json!(unix_ms() as u64));
    }
    record.stopped = true;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(record.dir.join("stderr.txt"))
    {
        let _ = writeln!(
            file,
            "play: sfkit leaves pid {} alone: {reason}",
            record.pid
        );
    }
    let _ = save_record(record);
}

fn alive(pid: u32) -> bool {
    pid != 0 && sf_testkit::slots::pid_alive(u64::from(pid))
}

/// Stop one process by its pid (never by image name: other lanes run `openforce.exe` too).
fn kill_pid(pid: u32) {
    #[cfg(windows)]
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/F"])
        .output();
    #[cfg(not(windows))]
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .output();
}

/// How far before a record's `started_unix_ms` the process it names may have been created: the
/// record is written once the game listens (a start waits at most [`LISTEN_WAIT`] for that), so
/// the process is always a little older than the record, never much.
const START_SLACK_MS: u64 = 10 * 60 * 1000;

/// The executable and creation time (unix milliseconds) of a running pid, when the platform can
/// name them. Windows and Linux can; elsewhere (or for a pid that is gone) it is `None`, and
/// `play.stop` then leaves the process alone rather than guess.
#[cfg(windows)]
fn identity_of(pid: u32) -> Option<(PathBuf, u64)> {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    /// 100 ns intervals between 1601-01-01 (the FILETIME epoch) and 1970-01-01.
    const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut core::ffi::c_void;
        fn QueryFullProcessImageNameW(
            handle: *mut core::ffi::c_void,
            flags: u32,
            buffer: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn GetProcessTimes(
            handle: *mut core::ffi::c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
    }
    // SAFETY: plain Win32 calls on a handle opened here and closed here; the buffers are owned
    // by this function and their lengths are passed with them.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buffer = vec![0u16; 32_768];
        let mut len = buffer.len() as u32;
        let named = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut len) != 0;
        let mut creation = FileTime { low: 0, high: 0 };
        let mut exit = FileTime { low: 0, high: 0 };
        let mut kernel = FileTime { low: 0, high: 0 };
        let mut user = FileTime { low: 0, high: 0 };
        let timed = GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) != 0;
        let _ = CloseHandle(handle);
        if !named || !timed {
            return None;
        }
        let written = buffer.get(..len as usize).unwrap_or(&[]);
        let exe = PathBuf::from(String::from_utf16_lossy(written));
        let since_1601 = (u64::from(creation.high) << 32) | u64::from(creation.low);
        Some((exe, since_1601.saturating_sub(EPOCH_DIFF_100NS) / 10_000))
    }
}

#[cfg(target_os = "linux")]
fn identity_of(pid: u32) -> Option<(PathBuf, u64)> {
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    // `stat` field 22 is the start time in clock ticks after boot; `/proc/stat`'s `btime` is
    // that boot in seconds. The kernel's USER_HZ is 100 on every Linux this runs on.
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let ticks: u64 = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()?;
    let boot: u64 = std::fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    Some((exe, boot.saturating_mul(1000) + ticks.saturating_mul(10)))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn identity_of(_pid: u32) -> Option<(PathBuf, u64)> {
    None
}

/// Whether two spellings name the same executable: the record's is what `play.start` was given
/// (absolute, or relative to that command's folder), the running one is the full image path.
fn same_exe(recorded: &Path, running: &Path) -> bool {
    if recorded.as_os_str().is_empty() {
        return false;
    }
    if let (Ok(a), Ok(b)) = (recorded.canonicalize(), running.canonicalize()) {
        return a == b;
    }
    // A path that no longer resolves: the file name still has to be the game's.
    match (recorded.file_name(), running.file_name()) {
        (Some(a), Some(b)) => a == b || (cfg!(windows) && a.eq_ignore_ascii_case(b)),
        _ => false,
    }
}

/// Whether the pid a record names is still the process that record started: the same executable,
/// created around the recorded start. A pid the system reused for another program answers no.
fn is_recorded_process(record: &Record) -> bool {
    let started = record.raw.get("started_unix_ms").and_then(Value::as_u64);
    let Some((exe, created)) = identity_of(record.pid) else {
        return false;
    };
    let Some(started) = started else {
        return false;
    };
    same_exe(Path::new(&record.exe), &exe)
        && created <= started.saturating_add(5_000)
        && created.saturating_add(START_SLACK_MS) >= started
}

// ----- the wire ----------------------------------------------------------------------------------

/// Send one request line to the game's driver and read its one reply line.
fn exchange(addr: &str, request: &Value, timeout: Duration) -> R<Value> {
    let sock: SocketAddr = addr
        .parse()
        .map_err(|e| schema(format!("session address '{addr}': {e}")))?;
    if !sock.ip().is_loopback() {
        return Err(schema(format!(
            "session address '{addr}' is not a loopback address"
        )));
    }
    let stream = TcpStream::connect_timeout(&sock, Duration::from_secs(5)).map_err(|e| {
        io(format!(
            "connect to the game at {addr}: {e} (is the session running?)"
        ))
    })?;
    let _ = stream.set_nodelay(true);
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|()| stream.set_write_timeout(Some(Duration::from_secs(10))))
        .map_err(|e| io(e.to_string()))?;
    let mut text = request.to_string();
    text.push('\n');
    (&stream)
        .write_all(text.as_bytes())
        .and_then(|()| (&stream).flush())
        .map_err(|e| io(format!("send to the game: {e}")))?;
    let mut line = String::new();
    BufReader::new((&stream).take(MAX_REPLY))
        .read_line(&mut line)
        .map_err(|e| {
            io(format!(
                "no reply from the game within {} s: {e} (a long wait_until may need a larger \
                 `timeout_s`)",
                timeout.as_secs()
            ))
        })?;
    if line.trim().is_empty() {
        return Err(io(
            "the game closed the connection without a reply (it may have ended; see run/ in the \
             session folder: errors.jsonl, panic.txt)",
        ));
    }
    serde_json::from_str(line.trim()).map_err(|e| io(format!("the game's reply is not JSON: {e}")))
}

fn timeout_of(params: &Value) -> Duration {
    Duration::from_secs(
        params
            .get("timeout_s")
            .and_then(Value::as_u64)
            .filter(|s| *s > 0)
            .unwrap_or(DEFAULT_TIMEOUT_S)
            .min(24 * 3600),
    )
}

// ----- play.start --------------------------------------------------------------------------------

const CAMPAIGNS: [&str; 3] = ["OrderOfDawn", "BreathOfWinter", "ShadowOfThePhoenix"];

fn int_pair(params: &Value, key: &str) -> R<Option<(i64, i64)>> {
    let Some(v) = params.get(key) else {
        return Ok(None);
    };
    let pair = v.as_array().filter(|a| a.len() == 2).and_then(|a| {
        Some((
            a.first().and_then(Value::as_i64)?,
            a.get(1).and_then(Value::as_i64)?,
        ))
    });
    pair.map(Some)
        .ok_or_else(|| schema(format!("`{key}` must be two integers, [a, b]")))
}

fn plain(text: &str, what: &str) -> R<()> {
    if text.chars().any(char::is_control) {
        return Err(schema(format!("`{what}` may not hold control characters")));
    }
    Ok(())
}

/// The `set` lines the game's `hello` takes (the run's settings, a scenario header).
pub fn hello_lines(params: &Value) -> R<Vec<String>> {
    let (w, h) = int_pair(params, "window")?.unwrap_or((1280, 720));
    if !(320..=7680).contains(&w) || !(200..=4320).contains(&h) {
        return Err(schema("`window` is [width, height], 320x200 to 7680x4320"));
    }
    let mut out = vec![format!("set window {w} {h}")];
    let hd = params.get("hd").and_then(Value::as_bool).unwrap_or(false);
    let onoff = if hd { "on" } else { "off" };
    out.push(format!("set hdtextures {onoff}"));
    out.push(format!("set hdmodels {onoff}"));
    if let Some(speed) = params.get("speed").and_then(Value::as_f64) {
        if !(0.1..=50.0).contains(&speed) {
            return Err(schema("`speed` is 0.1 to 50 (ticks per frame)"));
        }
        out.push(format!("set speed {speed}"));
    }
    if params
        .get("autostart")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        out.push("set autostart on".into());
    }
    if let Some(map) = params.get("map").and_then(Value::as_str) {
        plain(map, "map")?;
        out.push(format!("set map {map}"));
    }
    if let Some((x, y)) = int_pair(params, "hero")? {
        if !(0..=65535).contains(&x) || !(0..=65535).contains(&y) {
            return Err(schema("`hero` is a map cell [x, y]"));
        }
        out.push(format!("set hero {x},{y}"));
    }
    if let Some(extra) = params.get("settings").and_then(Value::as_array) {
        for line in extra {
            let line = line
                .as_str()
                .ok_or_else(|| schema("`settings` must hold strings"))?;
            plain(line, "settings")?;
            if !line.starts_with("set ") {
                return Err(schema(format!(
                    "`settings` holds `set ...` lines only, got `{line}`"
                )));
            }
            out.push(line.to_string());
        }
    }
    Ok(out)
}

/// The steps that bring the game to what `play.start` was asked for.
pub fn start_steps(params: &Value, save_stem: Option<&str>) -> Vec<String> {
    if let Some(stem) = save_stem {
        return vec![
            format!("load {stem}"),
            "wait_until phase == InGame within 300s".into(),
        ];
    }
    if let Some(campaign) = params.get("campaign").and_then(Value::as_str) {
        return vec![
            "wait_until phase == MainMenu within 180s".into(),
            format!("click button StartCampaign({campaign})"),
        ];
    }
    vec!["wait_until phase == InGame within 300s".into()]
}

fn exe_path(params: &Value) -> R<PathBuf> {
    if let Some(p) = params.get("exe").and_then(Value::as_str) {
        return Ok(PathBuf::from(p));
    }
    if let Some(p) = crate::commands::env_path("OPENFORCE_EXE") {
        return Ok(p);
    }
    let beside = std::env::current_exe().ok().and_then(|e| {
        e.parent()
            .map(|d| d.join(format!("openforce{}", std::env::consts::EXE_SUFFIX)))
    });
    match beside {
        Some(p) if p.is_file() => Ok(p),
        _ => Err(schema(
            "no openforce executable beside sfkit: build it (`cargo build -p openforce`) or pass \
             `exe` / set OPENFORCE_EXE",
        )),
    }
}

fn new_id(ctx: &Context, params: &Value) -> R<String> {
    if let Some(id) = params.get("id").and_then(Value::as_str) {
        if id.trim().is_empty() {
            return Err(schema("`id` may not be empty"));
        }
        return Ok(safe_component(id));
    }
    // A short id from the clock; a collision with a live session is refused below.
    let mut id = format!("p{}", unix_ms() % 100_000_000_000);
    let root = playtest_root(ctx)?;
    while root.join(&id).join("session.json").is_file() {
        id.push('x');
    }
    Ok(id)
}

fn start(ctx: &Context, params: &Value) -> R<Value> {
    let campaign = params.get("campaign").and_then(Value::as_str);
    let map = params.get("map").and_then(Value::as_str);
    let save = params.get("save").and_then(Value::as_str);
    let autostart = params
        .get("autostart")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if campaign.is_none() && map.is_none() && save.is_none() && !autostart {
        return Err(schema(
            "play.start needs `campaign` (OrderOfDawn, BreathOfWinter, ShadowOfThePhoenix), `map`, \
             `save` or `autostart` (the Greyfell quick start)",
        ));
    }
    if let Some(c) = campaign {
        if !CAMPAIGNS.contains(&c) {
            return Err(schema(format!(
                "`campaign` is one of {}",
                CAMPAIGNS.join(", ")
            )));
        }
    }
    let hello = hello_lines(params)?;
    let exe = exe_path(params)?;
    if !exe.is_file() {
        return Err(schema(format!("no game executable at {}", exe.display())));
    }
    let id = new_id(ctx, params)?;
    let dir = session_dir(ctx, &id)?;
    if let Ok(old) = load(ctx, &json!({"session": id})) {
        if alive(old.pid) && !old.stopped {
            return Err(schema(format!(
                "session '{id}' is running (pid {}); play.stop it or pick another id",
                old.pid
            )));
        }
    }
    let save_dir = dir.join("save");
    std::fs::create_dir_all(&save_dir).map_err(|e| io(format!("{}: {e}", save_dir.display())))?;
    // A save to start from is copied into the session's own save folder, then loaded by name.
    let mut save_stem = None;
    if let Some(src) = save {
        let src = Path::new(src);
        let name = src
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| schema("`save` names a .sav file"))?;
        let stem = src
            .file_stem()
            .and_then(|n| n.to_str())
            .ok_or_else(|| schema("`save` names a .sav file"))?;
        if !src.is_file() || !name.to_ascii_lowercase().ends_with(".sav") {
            return Err(schema(format!(
                "`save` {} is not a .sav file",
                src.display()
            )));
        }
        if stem.contains(char::is_whitespace) {
            return Err(schema(
                "the save's name may not hold spaces (the `load NAME` step takes one word); \
                 rename the copy",
            ));
        }
        std::fs::copy(src, save_dir.join(name)).map_err(|e| io(format!("copy the save: {e}")))?;
        save_stem = Some(stem.to_string());
    }
    // The game: stdout and stderr go to files (a pipe nobody reads would stall or break it).
    let out_path = dir.join("stdout.txt");
    let err_path = dir.join("stderr.txt");
    let out_file =
        std::fs::File::create(&out_path).map_err(|e| io(format!("{}: {e}", out_path.display())))?;
    let err_file =
        std::fs::File::create(&err_path).map_err(|e| io(format!("{}: {e}", err_path.display())))?;
    let mut command = std::process::Command::new(&exe);
    command
        .current_dir(&dir)
        .args([
            "run",
            "--serve",
            "127.0.0.1:0",
            "--run-dir",
            "run",
            "--save-dir",
        ])
        .arg(&save_dir)
        .arg("--no-audio")
        .stdin(std::process::Stdio::null())
        .stdout(out_file)
        .stderr(err_file);
    if let Some(root) = rust_root(ctx) {
        command.env("OPENFORCE_RUST_ROOT", root);
    }
    for (key, env) in [
        ("install", "SPELLFORCE_INSTALL"),
        ("corpus", "SPELLFORCE_CORPUS"),
    ] {
        if let Some(v) = params.get(key).and_then(Value::as_str) {
            command.env(env, v);
        }
    }
    if params
        .get("hidden")
        .and_then(Value::as_bool)
        .unwrap_or(true)
    {
        command.env("OPENFORCE_HIDDEN", "1");
    } else {
        command.env_remove("OPENFORCE_HIDDEN");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window, and its own process group: the game outlives this call.
        command.creation_flags(0x0800_0000 | 0x0000_0200);
        keep_std_handles_private();
    }
    let mut child = command
        .spawn()
        .map_err(|e| io(format!("start {}: {e}", exe.display())))?;
    let pid = child.id();
    // Wait for `{"event":"serve.listening","addr":...}`.
    let began = Instant::now();
    let addr = loop {
        if let Some(addr) = listening_addr(&out_path) {
            break addr;
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(io(format!(
                "the game ended before it listened ({status}); stderr: {}",
                tail(&err_path)
            )));
        }
        if began.elapsed() > LISTEN_WAIT {
            kill_pid(pid);
            return Err(io(format!(
                "the game did not print its address within {} s; stderr: {}",
                LISTEN_WAIT.as_secs(),
                tail(&err_path)
            )));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let run_dir = dir.join("run");
    let mut record = Record {
        id: id.clone(),
        dir: dir.clone(),
        pid,
        addr: addr.clone(),
        run_dir: run_dir.clone(),
        save_dir: save_dir.clone(),
        exe: exe.display().to_string(),
        stopped: false,
        raw: json!({
            "session": id, "pid": pid, "addr": addr, "exe": exe.display().to_string(),
            "dir": dir.display().to_string(), "run_dir": run_dir.display().to_string(),
            "save_dir": save_dir.display().to_string(), "started_unix_ms": unix_ms() as u64,
            "hello": hello, "stopped": false,
        }),
    };
    save_record(&record)?;
    let timeout = timeout_of(params);
    let result = (|| -> R<Value> {
        let reply = exchange(
            &addr,
            &json!({"id": 0, "op": "hello", "settings": hello}),
            timeout,
        )?;
        if reply.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(schema(format!("the game refused the settings: {reply}")));
        }
        let lines = start_steps(params, save_stem.as_deref());
        let reply = exchange(
            &addr,
            &json!({"id": 1, "op": "steps", "lines": lines}),
            timeout,
        )?;
        Ok(reply)
    })();
    match result {
        Ok(reply) => Ok(json!({
            "session": id, "addr": addr, "pid": pid,
            "run_dir": run_dir.display().to_string(),
            "save_dir": save_dir.display().to_string(),
            "session_file": dir.join("session.json").display().to_string(),
            "ready": reply.get("ok").and_then(Value::as_bool) == Some(true),
            "start": reply,
        })),
        Err(e) => {
            note_stop(&mut record, &format!("the start did not finish: {e}"));
            kill_pid(pid);
            Err(e)
        }
    }
}

/// Windows hands a child every inheritable handle of its parent, whatever its own stdio is set to:
/// the game would then hold the pipe this `sfkit` writes its answer to, and whoever reads that
/// pipe (a shell capturing the output, an MCP client) would wait for an end of file until the
/// game exits. The parent's three standard handles are made non-inheritable first; the files the
/// game's own stdio is redirected to are passed explicitly and are not affected.
#[cfg(windows)]
fn keep_std_handles_private() {
    extern "system" {
        fn GetStdHandle(which: u32) -> *mut core::ffi::c_void;
        fn SetHandleInformation(handle: *mut core::ffi::c_void, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 1;
    // STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE (-10, -11, -12 as u32).
    for which in [0xFFFF_FFF6u32, 0xFFFF_FFF5, 0xFFFF_FFF4] {
        // SAFETY: plain Win32 calls on this process's own standard handles; an invalid or null
        // handle makes the call fail harmlessly.
        unsafe {
            let handle = GetStdHandle(which);
            if !handle.is_null() && handle as isize != -1 {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

/// The address in the game's first stdout line, once it is there.
fn listening_addr(stdout: &Path) -> Option<String> {
    let text = std::fs::read_to_string(stdout).ok()?;
    text.lines().find_map(|l| {
        let v: Value = serde_json::from_str(l).ok()?;
        (v.get("event")?.as_str()? == "serve.listening")
            .then(|| v.get("addr")?.as_str().map(str::to_string))?
    })
}

/// The last lines of a file, for an error message.
fn tail(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let from = lines.len().saturating_sub(6);
    lines.get(from..).unwrap_or(&[]).join(" | ")
}

// ----- the other commands --------------------------------------------------------------------------

fn running(record: &Record) -> R<()> {
    if record.stopped || !alive(record.pid) {
        return Err(schema(format!(
            "session '{}' is not running (pid {}); its files are in {}",
            record.id,
            record.pid,
            record.dir.display()
        )));
    }
    Ok(())
}

/// `play.step {session, line | lines[]}`.
fn step(ctx: &Context, params: &Value) -> R<Value> {
    let record = load(ctx, params)?;
    running(&record)?;
    let request = if let Some(lines) = params.get("lines").and_then(Value::as_array) {
        json!({"id": 1, "op": "steps", "lines": lines})
    } else if let Some(line) = params.get("line").and_then(Value::as_str) {
        json!({"id": 1, "op": "step", "line": line})
    } else {
        return Err(schema("play.step needs `line` or `lines`"));
    };
    exchange(&record.addr, &request, timeout_of(params))
}

/// `play.read {session, path | paths[] | snapshot}`.
fn read(ctx: &Context, params: &Value) -> R<Value> {
    let record = load(ctx, params)?;
    running(&record)?;
    let request = if params
        .get("snapshot")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        json!({"id": 1, "op": "snapshot"})
    } else if let Some(paths) = params.get("paths").and_then(Value::as_array) {
        json!({"id": 1, "op": "read", "paths": paths})
    } else if let Some(path) = params.get("path").and_then(Value::as_str) {
        json!({"id": 1, "op": "read", "paths": [path]})
    } else {
        return Err(schema("play.read needs `path`, `paths` or `snapshot`"));
    };
    exchange(&record.addr, &request, timeout_of(params))
}

/// `play.capture {session, name?}`: the reply's `png` is the picture's absolute path.
fn capture(ctx: &Context, params: &Value) -> R<Value> {
    let record = load(ctx, params)?;
    running(&record)?;
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("capture");
    exchange(
        &record.addr,
        &json!({"id": 1, "op": "capture", "name": name}),
        timeout_of(params),
    )
}

/// `play.report {session}`: the log, the ledgers and the replay's path.
fn report(ctx: &Context, params: &Value) -> R<Value> {
    let record = load(ctx, params)?;
    running(&record)?;
    exchange(
        &record.addr,
        &json!({"id": 1, "op": "report"}),
        timeout_of(params),
    )
}

/// `play.stop {session}`: `quit` (which writes the report and the replay), then wait for the
/// process; one that does not leave in 30 s is stopped by its pid - but only while that pid is
/// still the process this session started, since a stale record's pid may have been reused.
fn stop(ctx: &Context, params: &Value) -> R<Value> {
    let mut record = load(ctx, params)?;
    let mut report = Value::Null;
    let running = alive(record.pid) && !record.stopped;
    // Checked before the pid is talked to or killed: a record that outlived its game names a pid
    // the system may have given to an unrelated process.
    let ours = running && is_recorded_process(&record);
    if ours {
        if let Ok(reply) = exchange(
            &record.addr,
            &json!({"id": 1, "op": "quit"}),
            Duration::from_secs(60),
        ) {
            report = reply;
        }
    }
    let mut killed = false;
    let mut refused = Value::Null;
    if ours {
        let began = Instant::now();
        while alive(record.pid) && began.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(200));
        }
        if alive(record.pid) {
            note_stop(
                &mut record,
                "play.stop: the game did not leave within 30 s of quit",
            );
            kill_pid(record.pid);
            killed = true;
        }
    } else if running {
        let message = format!(
            "pid {} is not the game this session started (the pid now belongs to another \
             process); nothing was killed",
            record.pid
        );
        note_refused(&mut record, &message);
        refused = json!(message);
    }
    if let Some(map) = record.raw.as_object_mut() {
        map.insert("stopped".into(), json!(true));
    }
    record.stopped = true;
    save_record(&record)?;
    Ok(json!({
        "session": record.id, "stopped": true, "killed": killed, "refused": refused,
        "run_dir": record.run_dir.display().to_string(),
        "save_dir": record.save_dir.display().to_string(),
        "replay": report.get("replay").cloned().unwrap_or(Value::Null),
        "report": report,
    }))
}

/// `play.list`: every session folder with a `session.json`.
fn list(ctx: &Context, _params: &Value) -> R<Value> {
    let root = playtest_root(ctx)?;
    let mut rows = Vec::new();
    if let Ok(read) = std::fs::read_dir(&root) {
        for entry in read.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let Ok(record) = load(ctx, &json!({"session": name})) else {
                continue;
            };
            rows.push(json!({
                "session": record.id, "pid": record.pid,
                "alive": alive(record.pid) && !record.stopped,
                "addr": record.addr, "exe": record.exe,
                "run_dir": record.run_dir.display().to_string(),
                "save_dir": record.save_dir.display().to_string(),
                "started_unix_ms": record.raw.get("started_unix_ms").cloned(),
                "stop_reason": record.raw.get("stop_reason").cloned(),
            }));
        }
    }
    rows.sort_by_key(|r| r["started_unix_ms"].as_u64().unwrap_or(0));
    Ok(json!({"root": root.display().to_string(), "sessions": rows}))
}

pub fn run_start(ctx: &Context, params: &Value) -> R<Value> {
    start(ctx, params)
}
pub fn run_step(ctx: &Context, params: &Value) -> R<Value> {
    step(ctx, params)
}
pub fn run_read(ctx: &Context, params: &Value) -> R<Value> {
    read(ctx, params)
}
pub fn run_capture(ctx: &Context, params: &Value) -> R<Value> {
    capture(ctx, params)
}
pub fn run_report(ctx: &Context, params: &Value) -> R<Value> {
    report(ctx, params)
}
pub fn run_stop(ctx: &Context, params: &Value) -> R<Value> {
    stop(ctx, params)
}
pub fn run_list(ctx: &Context, params: &Value) -> R<Value> {
    list(ctx, params)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use std::net::TcpListener;

    /// The tests that point the session root take it one at a time: the environment is the
    /// process's, and a test binary runs its tests side by side.
    static ROOT: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A process of the test's own that lives until it is killed: the "unrelated program" a
    /// reused pid points at.
    fn dummy_child() -> std::process::Child {
        #[cfg(windows)]
        let child = std::process::Command::new("cmd")
            .args(["/C", "ping -n 300 127.0.0.1 >nul"])
            .spawn();
        #[cfg(not(windows))]
        let child = std::process::Command::new("sleep").arg("300").spawn();
        child.expect("a dummy process")
    }

    /// A stale session record whose pid now belongs to another process is not force-killed: the
    /// record's executable is not the running one, so `play.stop` leaves it alone and says so.
    /// Before the check it waited 30 s over the failed quit handshake and then killed it.
    #[test]
    fn a_reused_pid_is_left_alone() {
        let _root = ROOT.lock().unwrap();
        let root = std::env::temp_dir().join(format!("sfkit-play-reuse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::env::set_var("SFKIT_PLAYTEST_ROOT", &root);
        let ctx = Context::new(&root);
        let mut child = dummy_child();
        let dir = root.join("reuse");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("session.json"),
            json!({
                "session": "reuse", "pid": child.id(), "addr": "127.0.0.1:1",
                "exe": "C:/games/elsewhere/openforce.exe",
                "dir": dir.display().to_string(),
                "run_dir": dir.join("run").display().to_string(),
                "save_dir": dir.join("save").display().to_string(),
                "started_unix_ms": unix_ms() as u64, "stopped": false,
            })
            .to_string(),
        )
        .unwrap();
        let reply = stop(&ctx, &json!({"session": "reuse"})).unwrap();
        assert_eq!(reply["killed"], json!(false), "{reply}");
        assert!(reply["refused"].is_string(), "{reply}");
        assert!(alive(child.id()), "the unrelated process survives");

        // The right executable, but a process created long before the record says it started:
        // the pid was reused, and it is refused too.
        let (exe, created) = identity_of(child.id()).expect("the platform names a running process");
        std::fs::write(
            dir.join("session.json"),
            json!({
                "session": "reuse", "pid": child.id(), "addr": "127.0.0.1:1",
                "exe": exe.display().to_string(),
                "dir": dir.display().to_string(),
                "run_dir": dir.join("run").display().to_string(),
                "save_dir": dir.join("save").display().to_string(),
                "started_unix_ms": created + 3_600_000, "stopped": false,
            })
            .to_string(),
        )
        .unwrap();
        let reply = stop(&ctx, &json!({"session": "reuse"})).unwrap();
        assert_eq!(reply["killed"], json!(false), "{reply}");
        assert!(alive(child.id()), "the unrelated process survives");
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// G1-NEW-2: a session sfkit ends itself says why, in `session.json` and in the game's
    /// `stderr.txt`, so the end is never silent.
    #[test]
    fn a_stop_by_sfkit_leaves_its_reason() {
        let dir = std::env::temp_dir().join(format!("of-play-stop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("stderr.txt"), "spellforce: state -> InGame\n").unwrap();
        let mut record = Record {
            id: "tut1".into(),
            dir: dir.clone(),
            pid: 0,
            addr: String::new(),
            run_dir: dir.join("run"),
            save_dir: dir.join("save"),
            exe: String::new(),
            stopped: false,
            raw: json!({"session": "tut1", "stopped": false}),
        };
        note_stop(&mut record, "the start did not finish: timed out");
        assert!(record.stopped);
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("session.json")).unwrap())
                .unwrap();
        assert_eq!(saved["stopped"], json!(true));
        assert_eq!(saved["stopped_by"], json!("sfkit"));
        assert_eq!(
            saved["stop_reason"],
            json!("the start did not finish: timed out")
        );
        assert_eq!(saved["was_running"], json!(false));
        let stderr = std::fs::read_to_string(dir.join("stderr.txt")).unwrap();
        assert!(
            stderr.starts_with("spellforce: state -> InGame\n"),
            "{stderr}"
        );
        assert!(
            stderr.contains("play: sfkit stops pid 0 (already gone): the start did not finish"),
            "{stderr}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_hello_lines_follow_the_parameters() {
        let lines = hello_lines(&json!({"window": [960, 540], "speed": 4, "autostart": true,
            "map": "map/campaign/000_Greyfell.map", "hero": [131, 131],
            "settings": ["set hour 12"]}))
        .unwrap();
        assert_eq!(
            lines,
            vec![
                "set window 960 540",
                "set hdtextures off",
                "set hdmodels off",
                "set speed 4",
                "set autostart on",
                "set map map/campaign/000_Greyfell.map",
                "set hero 131,131",
                "set hour 12"
            ]
        );
        let hd = hello_lines(&json!({"hd": true})).unwrap();
        assert!(hd.contains(&"set hdtextures on".to_string()));
        assert_eq!(hd[0], "set window 1280 720");
    }

    #[test]
    fn a_bad_parameter_is_refused_not_ignored() {
        assert!(hello_lines(&json!({"window": [10, 10]})).is_err());
        assert!(hello_lines(&json!({"window": "big"})).is_err());
        assert!(hello_lines(&json!({"speed": 0})).is_err());
        assert!(hello_lines(&json!({"settings": ["click button X"]})).is_err());
        assert!(hello_lines(&json!({"map": "a\nb"})).is_err());
        assert!(hello_lines(&json!({"hero": [-1, 4]})).is_err());
    }

    #[test]
    fn the_start_steps_depend_on_what_was_asked() {
        let c = start_steps(&json!({"campaign": "OrderOfDawn"}), None);
        assert_eq!(c[1], "click button StartCampaign(OrderOfDawn)");
        assert_eq!(
            start_steps(&json!({}), Some("Hero~1")),
            vec!["load Hero~1", "wait_until phase == InGame within 300s"]
        );
        assert_eq!(start_steps(&json!({"autostart": true}), None).len(), 1);
    }

    #[test]
    fn a_start_with_nothing_to_start_is_refused() {
        let ctx = Context::new(std::env::temp_dir());
        assert!(start(&ctx, &json!({})).is_err());
        assert!(start(&ctx, &json!({"campaign": "Nope"})).is_err());
    }

    #[test]
    fn a_session_that_does_not_exist_is_a_refusal() {
        let _root = ROOT.lock().unwrap();
        let root = std::env::temp_dir().join(format!("sfkit-play-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        // The root is the caller's: a scratch folder through the override the tests share.
        let ctx = Context::new(&root);
        std::env::set_var("SFKIT_PLAYTEST_ROOT", &root);
        let err = step(&ctx, &json!({"session": "ghost", "line": "wait 1s"})).unwrap_err();
        assert!(format!("{err:?}").contains("no session"), "{err:?}");
        assert_eq!(list(&ctx, &json!({})).unwrap()["sessions"], json!([]));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The exchange sends one line and reads one line back; a non-loopback address is refused.
    #[test]
    fn an_exchange_is_one_line_each_way() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(line.trim()).unwrap();
            let reply = json!({"id": request["id"], "ok": true, "echo": request["op"]});
            (&stream)
                .write_all(format!("{reply}\n").as_bytes())
                .unwrap();
        });
        let reply = exchange(
            &addr,
            &json!({"id": 5, "op": "report"}),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(reply["echo"], "report");
        assert_eq!(reply["id"], 5);
        server.join().unwrap();
        assert!(exchange("8.8.8.8:80", &json!({}), Duration::from_secs(1)).is_err());
        assert!(exchange("not an address", &json!({}), Duration::from_secs(1)).is_err());
    }

    #[test]
    fn the_listening_line_is_found_among_other_output() {
        let path = std::env::temp_dir().join(format!("sfkit-listen-{}.txt", std::process::id()));
        std::fs::write(
            &path,
            "[lock] waiting\n{\"event\":\"serve.listening\",\"addr\":\"127.0.0.1:5\"}\n",
        )
        .unwrap();
        assert_eq!(listening_addr(&path).as_deref(), Some("127.0.0.1:5"));
        std::fs::write(&path, "nothing yet\n").unwrap();
        assert_eq!(listening_addr(&path), None);
        let _ = std::fs::remove_file(&path);
    }
}

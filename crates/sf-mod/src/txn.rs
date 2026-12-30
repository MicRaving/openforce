// SPDX-License-Identifier: GPL-3.0-or-later
//! The mods-folder transaction: the lock, the write-ahead journal, and recovery
//! (MODREPO-01-85..-89, -118, -119). **Ours** (`docs/spec/MOD-REPO.md` section 4.2): the
//! original game has no transaction journal.
//!
//! # The lock (MODREPO-01-85)
//!
//! `.repo/lock` is created with create-new and holds `pid=<decimal u32>\n`. A lock whose
//! process is gone is stale: it is renamed to a unique temporary name, deleted, and the
//! lock is created anew. A lock that is unreadable or malformed is stale after one
//! re-read. A lock held by a live process is respected ([`LockError::Held`]). Release
//! deletes only the caller's own lock.
//!
//! # The journal (MODREPO-01-86, -87)
//!
//! `.repo/journal.json` (`openforce.modtxn.v1`) records the plan, the steps taken, and the
//! exact pre-transaction bytes of `mods.json` and `.repo/state.json` as lower-case hex
//! (a JSON string cannot hold arbitrary bytes; hex can, and both files are bounded, so the
//! journal is too: at most [`MAX_JOURNAL_BYTES`] of steps plus the two backups). Every
//! journal update is atomic (temp, fsync, rename — [`write_bytes_atomic`]).
//!
//! [`apply`] runs the step order of MODREPO-01-87 under the lock: recover first, write the
//! journal, move replaced packages to `.repo/rollback/<id>/<old sha>.ofpak`, stage each
//! verified cache blob to `mods/.<id>.ofpak.installing` (size and SHA-256 checked), rename
//! it into place, check the new list with `LoadPlan::from_list` **before** writing
//! `mods.json` (MODREPO-01-119), write `state.json` with `serial + 1`, mark the journal
//! committed, delete it, release the lock. Folder mods are never written, moved or
//! removed; only `mods/<id>.ofpak` files, `mods.json`, and paths under `.repo/` are ever
//! touched (MODREPO-01-87, -88).
//!
//! # Recovery (MODREPO-01-88)
//!
//! [`recover`] runs under the lock in every program that can change the mods folder (the
//! game at boot before `ModSet::resolve`, the setup, sfkit, the editor — the call sites
//! are the callers' lanes). An uncommitted journal is undone in reverse: installed files
//! are removed, rollback slots move back, leftover `.installing` files are deleted, and
//! `mods.json`/`state.json` are restored byte-identically from the backups. A committed
//! journal is deleted without undo. A step that cannot be undone keeps the journal and
//! reports the notes, for `sfkit mods.repo recover`.
//!
//! # Crash injection
//!
//! [`apply_with_fault`] stops at a [`FaultPoint`] exactly as a crash there would: files
//! and journal as they stand, the lock file left behind (its process is "dead", so the
//! next acquirer takes it over as stale). It exists so a test can crash at every step
//! (plan section 13). Production code calls [`apply`].

use crate::loadorder::{LoadList, LoadPlan};
use crate::manifest::is_plain_id;
use crate::repo_state::{
    hex_decode, hex_encode, is_sha256_hex, json_depth_ok, read_bounded, repo_dir, unix_now,
    RepoState, MAX_JSON_DEPTH, STATE_NAME,
};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The journal file's name inside `.repo/`.
pub const JOURNAL_NAME: &str = "journal.json";
/// The lock file's name inside `.repo/`.
pub const LOCK_NAME: &str = "lock";
/// The journal's format string (MODREPO-01-86).
pub const JOURNAL_FORMAT: &str = "openforce.modtxn.v1";
/// The most operations one transaction plan may carry (the engine's own bound).
pub const MAX_TXN_OPS: usize = crate::MAX_MODS;
/// The most steps one journal may record (about four per operation, plus slack).
pub const MAX_JOURNAL_STEPS: usize = 4096;
/// The step bytes of a journal (16 MiB, MODREPO-01-86) before the two backups.
pub const JOURNAL_STEP_BUDGET: u64 = 16 * 1024 * 1024;
/// The largest journal file accepted: the step budget plus both backups at their own
/// bounds, hex-encoded (`mods.json` at [`crate::loadorder::LOAD_LIST_MAX_BYTES`],
/// `state.json` at [`crate::repo_state::STATE_MAX_BYTES`]).
pub const MAX_JOURNAL_BYTES: u64 = JOURNAL_STEP_BUDGET
    + 2 * (crate::loadorder::LOAD_LIST_MAX_BYTES + crate::repo_state::STATE_MAX_BYTES);

/// Write `bytes` to `path` atomically: a unique temp sibling, fsync, rename over the
/// destination, and a best-effort directory sync afterwards (on platforms that offer it).
/// The parent directory is created. On error the temp file is removed best-effort and the
/// destination keeps its old bytes.
pub fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let mut tmp: Option<PathBuf> = None;
    for _ in 0..16 {
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_name}.tmp-{}-{n}", std::process::id()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                let outcome = file.write_all(bytes).and_then(|()| file.sync_all());
                drop(file);
                match outcome {
                    Ok(()) => {
                        tmp = Some(candidate);
                        break;
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&candidate);
                        return Err(format!("cannot write {}: {e}", path.display()));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot write {}: {e}", path.display())),
        }
    }
    let tmp =
        tmp.ok_or_else(|| format!("cannot write {}: temp file name exhausted", path.display()))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {e}", path.display()));
    }
    // Best effort: not every platform lets a directory be opened and synced.
    if let Ok(dir) = std::fs::File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// Whether `pid` names a live process (a zero pid is dead). The same check the slot files
/// use (`sf-testkit`), stated here because the lock cannot depend on a test crate.
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(windows)]
    {
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const STILL_ACTIVE: u32 = 259;
        extern "system" {
            fn OpenProcess(
                desired_access: u32,
                inherit_handle: i32,
                process_id: u32,
            ) -> *mut core::ffi::c_void;
            fn GetExitCodeProcess(handle: *mut core::ffi::c_void, code: *mut u32) -> i32;
            fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
            fn GetLastError() -> u32;
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            // A dead pid fails with ERROR_INVALID_PARAMETER (87); a live but protected
            // process fails with access denied, which still means alive.
            return unsafe { GetLastError() != 87 };
        }
        // A process that ended can still be opened while its parent holds a handle: its
        // exit code is then no longer STILL_ACTIVE.
        let mut code: u32 = 0;
        let running = unsafe { GetExitCodeProcess(handle, &mut code) } != 0 && code == STILL_ACTIVE;
        unsafe {
            CloseHandle(handle);
        }
        running
    }
    #[cfg(not(windows))]
    {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        unsafe { kill(pid as i32, 0) == 0 }
    }
}

/// Why the lock could not be taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockError {
    /// A live process holds it (or won the race for it). The caller reports that it
    /// should try again in a moment, having changed nothing (MODREPO-01-85).
    Held { pid: u32, path: PathBuf },
    /// The lock file or its folder could not be handled.
    Io(String),
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockError::Held { pid, path } => write!(
                f,
                "{} is held by process {pid} — try again in a moment",
                path.display()
            ),
            LockError::Io(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for LockError {}

/// The held `.repo/lock`. Dropping it (or [`LockGuard::release`]) deletes the lock file,
/// but only while the file still names this process — a lock another process took over is
/// not ours to delete (MODREPO-01-85).
#[derive(Debug)]
pub struct LockGuard {
    path: PathBuf,
    pid: u32,
    /// False after a simulated crash ([`apply_with_fault`]): the file stays behind.
    armed: bool,
}

impl LockGuard {
    /// Take `.repo/lock` under `root` (MODREPO-01-85), taking over a stale lock (dead
    /// pid, or unreadable/malformed after one re-read) and refusing a live holder's.
    pub fn acquire(root: &Path) -> Result<LockGuard, LockError> {
        let dir = repo_dir(root);
        std::fs::create_dir_all(&dir)
            .map_err(|e| LockError::Io(format!("cannot create {}: {e}", dir.display())))?;
        let path = dir.join(LOCK_NAME);
        let own = std::process::id();
        for _ in 0..4 {
            match create_lock_file(&path, own) {
                Ok(()) => {
                    return Ok(LockGuard {
                        path,
                        pid: own,
                        armed: true,
                    })
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => {
                    return Err(LockError::Io(format!(
                        "cannot create {}: {e}",
                        path.display()
                    )))
                }
            }
            match read_lock(&path) {
                LockState::Pid(pid) if pid_alive(pid) => {
                    return Err(LockError::Held { pid, path });
                }
                LockState::Pid(_) => {
                    // Stale: rename it aside to a unique name, delete it, and retry.
                    if remove_aside(&path).is_err() {
                        continue;
                    }
                }
                LockState::Malformed | LockState::Unreadable => {
                    // Stale after one re-read (MODREPO-01-85).
                    match read_lock(&path) {
                        LockState::Pid(pid) if pid_alive(pid) => {
                            return Err(LockError::Held { pid, path });
                        }
                        LockState::Missing => continue,
                        _ => {
                            if remove_aside(&path).is_err() {
                                continue;
                            }
                        }
                    }
                }
                LockState::Missing => continue,
            }
        }
        // Lost the race repeatedly: report whoever holds it now, or a plain io error.
        Err(match read_lock(&path) {
            LockState::Pid(pid) => LockError::Held { pid, path },
            _ => LockError::Io(format!("cannot take {}", path.display())),
        })
    }

    /// The process id this guard took the lock for.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The lock file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Release the lock now (dropping the guard does the same).
    pub fn release(mut self) {
        self.drop_lock();
        self.armed = false;
    }

    fn drop_lock(&self) {
        if !self.armed {
            return;
        }
        if let LockState::Pid(pid) = read_lock(&self.path) {
            if pid == self.pid {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    /// Leave the lock file behind, as a crash of this process would. For
    /// [`apply_with_fault`] only.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        self.drop_lock();
    }
}

fn create_lock_file(path: &Path, pid: u32) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(format!("pid={pid}\n").as_bytes())?;
    file.sync_all()
}

enum LockState {
    Pid(u32),
    Malformed,
    Missing,
    Unreadable,
}

fn read_lock(path: &Path) -> LockState {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return LockState::Missing,
        Err(_) => return LockState::Unreadable,
    };
    if meta.len() > 64 {
        return LockState::Malformed;
    }
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return LockState::Missing,
        Err(_) => return LockState::Unreadable,
    };
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text.trim(),
        Err(_) => return LockState::Malformed,
    };
    let Some(digits) = text.strip_prefix("pid=") else {
        return LockState::Malformed;
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return LockState::Malformed;
    }
    match digits.parse::<u32>() {
        Ok(0) | Err(_) => LockState::Malformed,
        Ok(pid) => LockState::Pid(pid),
    }
}

fn remove_aside(path: &Path) -> std::io::Result<()> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let aside = parent.join(format!("lock.stale-{}-{n}", std::process::id()));
    std::fs::rename(path, &aside)?;
    std::fs::remove_file(&aside)
}

/// One operation of a transaction plan (MODREPO-01-86), in plan order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TxnOp {
    /// Install, update or remove.
    pub op: TxnOpKind,
    /// The plain mod id (never dot-starting, MODREPO-01-77).
    pub id: String,
    /// The package being replaced or removed (update/remove).
    pub from_sha256: Option<String>,
    /// The package being installed (install/update): its cache blob is
    /// `.repo/cache/<to_sha256>.ofpak` and its SHA-256 is re-checked at staging.
    pub to_sha256: Option<String>,
}

/// The closed operation list (MODREPO-01-07).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TxnOpKind {
    Install,
    Update,
    #[default]
    Remove,
}

impl TxnOpKind {
    /// The document's word for the operation.
    pub fn as_str(self) -> &'static str {
        match self {
            TxnOpKind::Install => "install",
            TxnOpKind::Update => "update",
            TxnOpKind::Remove => "remove",
        }
    }

    /// Read the document's word; `None` outside the closed list.
    pub fn parse(text: &str) -> Option<TxnOpKind> {
        match text {
            "install" => Some(TxnOpKind::Install),
            "update" => Some(TxnOpKind::Update),
            "remove" => Some(TxnOpKind::Remove),
            _ => None,
        }
    }
}

impl TxnOp {
    fn validate(&self) -> Result<(), String> {
        if !is_plain_id(&self.id) || self.id.starts_with('.') {
            return Err(format!(
                "op for {:?}: the id is not a plain mod id",
                self.id
            ));
        }
        let sha_ok = |sha: &Option<String>| sha.as_deref().is_some_and(is_sha256_hex);
        let sha_bad = |sha: &Option<String>| sha.as_ref().is_some_and(|s| !is_sha256_hex(s));
        match self.op {
            TxnOpKind::Install => {
                if self.from_sha256.is_some() || !sha_ok(&self.to_sha256) {
                    return Err(format!(
                        "install of \"{}\": it needs a to_sha256 and no from_sha256",
                        self.id
                    ));
                }
            }
            TxnOpKind::Update => {
                if !sha_ok(&self.from_sha256)
                    || !sha_ok(&self.to_sha256)
                    || sha_bad(&self.from_sha256)
                    || sha_bad(&self.to_sha256)
                {
                    return Err(format!(
                        "update of \"{}\": it needs both 64-hex hashes",
                        self.id
                    ));
                }
                if self.from_sha256 == self.to_sha256 {
                    return Err(format!(
                        "update of \"{}\": the hashes are the same",
                        self.id
                    ));
                }
            }
            TxnOpKind::Remove => {
                if !sha_ok(&self.from_sha256) || self.to_sha256.is_some() {
                    return Err(format!(
                        "remove of \"{}\": it needs a from_sha256 and no to_sha256",
                        self.id
                    ));
                }
            }
        }
        Ok(())
    }

    fn to_json(&self) -> serde_json::Value {
        let mut object = serde_json::Map::new();
        object.insert(
            "op".to_string(),
            serde_json::Value::String(self.op.as_str().to_string()),
        );
        object.insert("id".to_string(), serde_json::Value::String(self.id.clone()));
        if let Some(sha) = &self.from_sha256 {
            object.insert(
                "from_sha256".to_string(),
                serde_json::Value::String(sha.clone()),
            );
        }
        if let Some(sha) = &self.to_sha256 {
            object.insert(
                "to_sha256".to_string(),
                serde_json::Value::String(sha.clone()),
            );
        }
        serde_json::Value::Object(object)
    }

    fn parse(value: &serde_json::Value, index: usize) -> Result<TxnOp, String> {
        let bad = |why: &str| format!("plan[{index}]: {why}");
        let object = value
            .as_object()
            .ok_or_else(|| bad(&format!("must be an object, got {value}")))?;
        let word = object
            .get("op")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| bad("has no \"op\" string"))?;
        let op = TxnOpKind::parse(word)
            .ok_or_else(|| bad(&format!("\"op\" {word:?} is outside install|update|remove")))?;
        let opt = |key: &str| -> Result<Option<String>, String> {
            match object.get(key) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::String(s)) => Ok(Some(s.clone())),
                Some(other) => Err(bad(&format!("\"{key}\" must be a string, got {other}"))),
            }
        };
        let parsed = TxnOp {
            op,
            id: object
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string(),
            from_sha256: opt("from_sha256")?,
            to_sha256: opt("to_sha256")?,
        };
        parsed.validate().map_err(|e| bad(&e))?;
        Ok(parsed)
    }
}

/// One step a transaction recorded (MODREPO-01-86). `path` is relative to the mount root
/// with `/` separators; `backup` names where the step's bytes came from or went to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalStep {
    /// 1-based, in the order the steps happened.
    pub seq: u64,
    pub kind: StepKind,
    /// The mod the step touched (`""` for the list/state/commit steps).
    pub id: String,
    /// The root-relative path the step acted on.
    pub path: String,
    /// For `moved_old`: the rollback slot. For `staged`: the cache blob it copied. For
    /// `installed`: the staging path. Otherwise `None`.
    pub backup: Option<String>,
}

/// The closed step-kind list (MODREPO-01-86).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    MovedOld,
    Staged,
    Installed,
    WroteModsJson,
    WroteState,
    Committed,
}

impl StepKind {
    /// The document's word for the step.
    pub fn as_str(self) -> &'static str {
        match self {
            StepKind::MovedOld => "moved_old",
            StepKind::Staged => "staged",
            StepKind::Installed => "installed",
            StepKind::WroteModsJson => "wrote_mods_json",
            StepKind::WroteState => "wrote_state",
            StepKind::Committed => "committed",
        }
    }

    /// Read the document's word; `None` outside the closed list.
    pub fn parse(text: &str) -> Option<StepKind> {
        match text {
            "moved_old" => Some(StepKind::MovedOld),
            "staged" => Some(StepKind::Staged),
            "installed" => Some(StepKind::Installed),
            "wrote_mods_json" => Some(StepKind::WroteModsJson),
            "wrote_state" => Some(StepKind::WroteState),
            "committed" => Some(StepKind::Committed),
            _ => None,
        }
    }
}

/// The write-ahead journal (MODREPO-01-86). The two backups are the exact bytes of
/// `mods.json` and `.repo/state.json` before the transaction, hex-encoded (or `None`
/// when the file was absent).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Journal {
    /// Unix seconds when the transaction began.
    pub created: u64,
    /// The operations, in order.
    pub plan: Vec<TxnOp>,
    /// The steps taken so far, in order.
    pub steps: Vec<JournalStep>,
    /// True only once every step succeeded (MODREPO-01-87 step 6).
    pub committed: bool,
    /// Hex of `mods.json` before the transaction (`None`: it was absent).
    pub mods_json_backup: Option<String>,
    /// Hex of `.repo/state.json` before the transaction (`None`: it was absent).
    pub state_backup: Option<String>,
}

impl Journal {
    /// `journal.json`'s path under a mount root.
    pub fn path_for(root: &Path) -> PathBuf {
        repo_dir(root).join(JOURNAL_NAME)
    }

    /// Read the journal under `root`: `Ok(None)` when there is none, `Err` for a bad
    /// document (the journal stays in place for `sfkit mods.repo recover`).
    pub fn load(root: &Path) -> Result<Option<Journal>, String> {
        let path = Self::path_for(root);
        match read_bounded(&path, MAX_JOURNAL_BYTES)? {
            None => Ok(None),
            Some(bytes) => Self::parse(&bytes)
                .map_err(|e| format!("{}: {e}", path.display()))
                .map(Some),
        }
    }

    /// Parse a journal image (bounded; MODREPO-01-86, -159).
    pub fn parse(bytes: &[u8]) -> Result<Journal, String> {
        if bytes.len() as u64 > MAX_JOURNAL_BYTES {
            return Err(format!(
                "the journal is {} bytes; the maximum is {MAX_JOURNAL_BYTES}",
                bytes.len()
            ));
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        if !json_depth_ok(&value, MAX_JSON_DEPTH) {
            return Err("the journal nests deeper than 32 (MODREPO-01-44)".to_string());
        }
        let object = value
            .as_object()
            .ok_or_else(|| "the journal must be a single JSON object".to_string())?;
        let format = object
            .get("format")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "the journal has no \"format\" string".to_string())?;
        if format != JOURNAL_FORMAT {
            return Err(format!(
                "the journal format is {format:?}; this build reads {JOURNAL_FORMAT:?} \
                 (MODREPO-01-03)"
            ));
        }
        let created = object
            .get("created")
            .and_then(serde_json::Value::as_u64)
            .filter(|c| *c >= 1)
            .ok_or_else(|| "the journal \"created\" is not a bounded unix time".to_string())?;
        let plan_values = object
            .get("plan")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| "the journal has no \"plan\" array".to_string())?;
        if plan_values.len() > MAX_TXN_OPS {
            return Err(format!(
                "the journal plan has {} operations; the maximum is {MAX_TXN_OPS}",
                plan_values.len()
            ));
        }
        let mut plan: Vec<TxnOp> = Vec::with_capacity(plan_values.len());
        for (index, entry) in plan_values.iter().enumerate() {
            plan.push(TxnOp::parse(entry, index)?);
        }
        let step_values = object
            .get("steps")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| "the journal has no \"steps\" array".to_string())?;
        if step_values.len() > MAX_JOURNAL_STEPS {
            return Err(format!(
                "the journal has {} steps; the maximum is {MAX_JOURNAL_STEPS}",
                step_values.len()
            ));
        }
        let mut steps: Vec<JournalStep> = Vec::with_capacity(step_values.len());
        for (index, entry) in step_values.iter().enumerate() {
            steps.push(parse_step(entry, index)?);
        }
        let committed = match object.get("committed") {
            None | Some(serde_json::Value::Null) => false,
            Some(serde_json::Value::Bool(b)) => *b,
            Some(other) => {
                return Err(format!(
                    "the journal \"committed\" must be a boolean, got {other}"
                ))
            }
        };
        let backup = |key: &str, limit: u64| -> Result<Option<String>, String> {
            match object.get(key) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::String(hex)) => {
                    let raw = hex_decode(hex).map_err(|e| format!("the journal \"{key}\": {e}"))?;
                    if raw.len() as u64 > limit {
                        return Err(format!(
                            "the journal \"{key}\" holds {} bytes; the maximum is {limit}",
                            raw.len()
                        ));
                    }
                    Ok(Some(hex.clone()))
                }
                Some(other) => Err(format!(
                    "the journal \"{key}\" must be a hex string or null, got {other}"
                )),
            }
        };
        Ok(Journal {
            created,
            plan,
            steps,
            committed,
            mods_json_backup: backup("mods_json_backup", crate::loadorder::LOAD_LIST_MAX_BYTES)?,
            state_backup: backup("state_backup", crate::repo_state::STATE_MAX_BYTES)?,
        })
    }

    /// The journal as `journal.json` text.
    pub fn to_json(&self) -> String {
        let steps: Vec<serde_json::Value> = self
            .steps
            .iter()
            .map(|s| {
                serde_json::json!({
                    "seq": s.seq,
                    "kind": s.kind.as_str(),
                    "id": s.id,
                    "path": s.path,
                    "backup": s.backup,
                })
            })
            .collect();
        let plan: Vec<serde_json::Value> = self.plan.iter().map(TxnOp::to_json).collect();
        let mut text = serde_json::to_string_pretty(&serde_json::json!({
            "format": JOURNAL_FORMAT,
            "created": self.created,
            "plan": plan,
            "steps": steps,
            "committed": self.committed,
            "mods_json_backup": self.mods_json_backup,
            "state_backup": self.state_backup,
        }))
        .unwrap_or_else(|_| "{}".to_string());
        text.push('\n');
        text
    }

    fn push_step(&mut self, kind: StepKind, id: &str, path: String, backup: Option<String>) {
        let seq = self.steps.len() as u64 + 1;
        self.steps.push(JournalStep {
            seq,
            kind,
            id: id.to_string(),
            path,
            backup,
        });
    }

    fn write(&self, root: &Path) -> Result<(), String> {
        let text = self.to_json();
        if text.len() as u64 > MAX_JOURNAL_BYTES {
            return Err(format!(
                "the journal would be {} bytes; the maximum is {MAX_JOURNAL_BYTES}",
                text.len()
            ));
        }
        write_bytes_atomic(&Self::path_for(root), text.as_bytes())
    }
}

fn parse_step(value: &serde_json::Value, index: usize) -> Result<JournalStep, String> {
    let bad = |why: &str| format!("steps[{index}]: {why}");
    let object = value
        .as_object()
        .ok_or_else(|| bad(&format!("must be an object, got {value}")))?;
    let seq = object
        .get("seq")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| bad("has no whole-number \"seq\""))?;
    if seq != index as u64 + 1 {
        return Err(bad(&format!(
            "\"seq\" is {seq}; the steps must be numbered 1, 2, 3, ... in order"
        )));
    }
    let kind_word = object
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| bad("has no \"kind\" string"))?;
    let kind = StepKind::parse(kind_word).ok_or_else(|| {
        bad(&format!(
            "\"kind\" {kind_word:?} is outside the closed list"
        ))
    })?;
    let text = |key: &str| -> Result<String, String> {
        match object.get(key) {
            None | Some(serde_json::Value::Null) => Ok(String::new()),
            Some(serde_json::Value::String(s)) => Ok(s.clone()),
            Some(other) => Err(bad(&format!("\"{key}\" must be a string, got {other}"))),
        }
    };
    let backup = match object.get("backup") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(other) => {
            return Err(bad(&format!(
                "\"backup\" must be a string or null, got {other}"
            )))
        }
    };
    Ok(JournalStep {
        seq,
        kind,
        id: text("id")?,
        path: text("path")?,
        backup,
    })
}

/// What an [`apply`] call was asked to do: the operations, the load list to write, and the
/// state to write (its `serial` must be the recovered state's serial + 1, MODREPO-01-78).
pub struct ApplyPlan {
    pub ops: Vec<TxnOp>,
    pub new_list: LoadList,
    pub new_state: RepoState,
}

/// A point where [`apply_with_fault`] simulates a crash, for the crash-at-every-step test
/// (plan section 13). Each point fires once, after the first step of its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultPoint {
    AfterJournalWritten,
    AfterMovedOld,
    AfterStaged,
    AfterInstalled,
    AfterModsJsonWritten,
    AfterStateWritten,
    AfterCommittedMarked,
}

impl FaultPoint {
    /// Every fault point, in execution order.
    pub const ALL: [FaultPoint; 7] = [
        FaultPoint::AfterJournalWritten,
        FaultPoint::AfterMovedOld,
        FaultPoint::AfterStaged,
        FaultPoint::AfterInstalled,
        FaultPoint::AfterModsJsonWritten,
        FaultPoint::AfterStateWritten,
        FaultPoint::AfterCommittedMarked,
    ];
}

/// What [`recover`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    /// A journal was there (recovered, committed-only, or kept because it could not be
    /// undone — the notes say which).
    pub found: bool,
    /// The journal was committed: deleted without undo (MODREPO-01-88).
    pub committed_only: bool,
    /// Steps that were undone.
    pub undone_steps: usize,
    /// What recovery noticed (a note per step it could not undo).
    pub notes: Vec<String>,
}

/// Run a transaction (MODREPO-01-87). See the module doc for the step order. On any
/// ordinary failure the transaction is undone before the error returns; the error names
/// the `LoadError` when the new list is the problem (MODREPO-01-119).
pub fn apply(root: &Path, plan: &ApplyPlan) -> Result<(), String> {
    apply_with_fault(root, plan, None)
}

/// [`apply`] with crash injection at `fault` (the crash test's hook; production passes
/// `None` through [`apply`]). A simulated crash leaves files and journal exactly as they
/// stand and leaves the lock file behind, as a dead process's would.
pub fn apply_with_fault(
    root: &Path,
    plan: &ApplyPlan,
    fault: Option<FaultPoint>,
) -> Result<(), String> {
    validate_plan(&plan.ops)?;
    let mut guard = LockGuard::acquire(root).map_err(|e| e.to_string())?;
    match apply_locked(root, plan, fault, &mut guard) {
        Ok(()) => Ok(()),
        Err(TxnFailure::Crash(message)) => {
            // As a crash leaves it: journal kept, lock file kept (its pid is now "dead").
            guard.disarm();
            Err(message)
        }
        Err(TxnFailure::Error(message)) => Err(message),
    }
}

enum TxnFailure {
    Error(String),
    Crash(String),
}

fn crash(point: FaultPoint) -> TxnFailure {
    TxnFailure::Crash(format!(
        "injected fault at {point:?}: simulated crash (the journal and lock are left behind)"
    ))
}

fn validate_plan(ops: &[TxnOp]) -> Result<(), String> {
    if ops.is_empty() {
        return Err("the transaction plan is empty".to_string());
    }
    if ops.len() > MAX_TXN_OPS {
        return Err(format!(
            "the transaction plan has {} operations; the maximum is {MAX_TXN_OPS}",
            ops.len()
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for op in ops {
        op.validate()?;
        if !seen.insert(op.id.clone()) {
            return Err(format!("the transaction names \"{}\" twice", op.id));
        }
    }
    Ok(())
}

fn package_rel(id: &str) -> String {
    format!("mods/{id}.ofpak")
}

fn staging_rel(id: &str) -> String {
    format!("mods/.{id}.ofpak.installing")
}

fn rollback_rel(id: &str, sha: &str) -> String {
    format!(".repo/rollback/{id}/{sha}.ofpak")
}

fn cache_rel(sha: &str) -> String {
    format!(".repo/cache/{sha}.ofpak")
}

fn join_rel(root: &Path, rel: &str) -> PathBuf {
    let mut out = root.to_path_buf();
    for part in rel.split('/') {
        out.push(part);
    }
    out
}

fn sha256_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        match buf.get(..n) {
            Some(chunk) => hasher.update(chunk),
            None => break,
        }
    }
    Ok(hex_encode(&hasher.finalize()))
}

fn sync_file(path: &Path) {
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = file.sync_all();
    }
}

fn apply_locked(
    root: &Path,
    plan: &ApplyPlan,
    fault: Option<FaultPoint>,
    guard: &mut LockGuard,
) -> Result<(), TxnFailure> {
    let _ = guard;
    // MODREPO-01-118: recover before reading the current list or state.
    recover_under_lock(root).map_err(TxnFailure::Error)?;
    let current_state = RepoState::load(root).map_err(|e| {
        TxnFailure::Error(format!(
            "cannot read the current state before applying: {e}"
        ))
    })?;
    if plan.new_state.serial != current_state.serial.saturating_add(1) {
        return Err(TxnFailure::Error(format!(
            "the new state's serial is {}; the recovered state's is {} and a committed \
             transaction bumps it by 1 (MODREPO-01-78)",
            plan.new_state.serial, current_state.serial
        )));
    }
    // Preflight: every file the plan needs is where the plan says, before a journal
    // exists. Folder mods are never touched: the plan names packages only.
    for op in &plan.ops {
        match op.op {
            TxnOpKind::Install => {
                let cache = join_rel(
                    root,
                    &cache_rel(op.to_sha256.as_deref().unwrap_or_default()),
                );
                if !cache.is_file() {
                    return Err(TxnFailure::Error(format!(
                        "install \"{}\": the cache blob {} is missing",
                        op.id,
                        cache.display()
                    )));
                }
                let dest = join_rel(root, &package_rel(&op.id));
                if dest.exists() {
                    return Err(TxnFailure::Error(format!(
                        "install \"{}\": {} already exists; an install never overwrites \
                         without a rollback step (MODREPO-01-87)",
                        op.id,
                        dest.display()
                    )));
                }
            }
            TxnOpKind::Update | TxnOpKind::Remove => {
                let source = join_rel(root, &package_rel(&op.id));
                if !source.is_file() {
                    return Err(TxnFailure::Error(format!(
                        "\"{}\": {} is missing; the plan's from_sha256 names it",
                        op.id,
                        source.display()
                    )));
                }
            }
        }
    }

    let mods_backup = read_bounded(
        &LoadList::path_for(root),
        crate::loadorder::LOAD_LIST_MAX_BYTES,
    )
    .map_err(TxnFailure::Error)?;
    let state_backup_raw = read_bounded(
        &RepoState::path_for(root),
        crate::repo_state::STATE_MAX_BYTES,
    )
    .map_err(TxnFailure::Error)?;
    let mut journal = Journal {
        created: unix_now().max(1),
        plan: plan.ops.clone(),
        steps: Vec::new(),
        committed: false,
        mods_json_backup: mods_backup.as_ref().map(|b| hex_encode(b)),
        state_backup: state_backup_raw.as_ref().map(|b| hex_encode(b)),
    };
    journal.write(root).map_err(TxnFailure::Error)?;
    if fault == Some(FaultPoint::AfterJournalWritten) {
        return Err(crash(FaultPoint::AfterJournalWritten));
    }

    // Steps 2-5 can fail ordinarily; any such failure undoes the transaction (recovery)
    // before the error returns, so the folder is the old one again.
    let outcome = apply_steps(root, plan, fault, &mut journal);
    match outcome {
        Ok(()) => Ok(()),
        Err(TxnFailure::Crash(message)) => Err(TxnFailure::Crash(message)),
        Err(TxnFailure::Error(message)) => {
            let _ = recover_under_lock(root);
            Err(TxnFailure::Error(message))
        }
    }
}

fn apply_steps(
    root: &Path,
    plan: &ApplyPlan,
    fault: Option<FaultPoint>,
    journal: &mut Journal,
) -> Result<(), TxnFailure> {
    let fail = |e: String| TxnFailure::Error(e);
    // (2) Move each replaced package to its rollback slot.
    for op in &plan.ops {
        if !matches!(op.op, TxnOpKind::Update | TxnOpKind::Remove) {
            continue;
        }
        let from = op.from_sha256.as_deref().unwrap_or_default();
        let source = join_rel(root, &package_rel(&op.id));
        let dest = join_rel(root, &rollback_rel(&op.id, from));
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| fail(format!("cannot create {}: {e}", parent.display())))?;
        }
        // Depth 1 (MODREPO-01-83): a slot holding an older version is replaced.
        if dest.exists() {
            let _ = std::fs::remove_file(&dest);
        }
        std::fs::rename(&source, &dest)
            .map_err(|e| fail(format!("cannot move {} aside: {e}", source.display())))?;
        sync_file(&dest);
        journal.push_step(
            StepKind::MovedOld,
            &op.id,
            package_rel(&op.id),
            Some(rollback_rel(&op.id, from)),
        );
        journal.write(root).map_err(fail)?;
        if fault == Some(FaultPoint::AfterMovedOld) {
            return Err(crash(FaultPoint::AfterMovedOld));
        }
    }
    // (3) Stage each new package, check it, rename it into place.
    for op in &plan.ops {
        if !matches!(op.op, TxnOpKind::Install | TxnOpKind::Update) {
            continue;
        }
        let to = op.to_sha256.as_deref().unwrap_or_default();
        let cache = join_rel(root, &cache_rel(to));
        let staging = join_rel(root, &staging_rel(&op.id));
        let dest = join_rel(root, &package_rel(&op.id));
        let copied = std::fs::copy(&cache, &staging)
            .map_err(|e| fail(format!("cannot stage {}: {e}", cache.display())))?;
        sync_file(&staging);
        let source_len = std::fs::metadata(&cache)
            .map(|m| m.len())
            .map_err(|e| fail(format!("cannot stat {}: {e}", cache.display())))?;
        if copied != source_len {
            return Err(fail(format!(
                "install \"{}\": staged {} bytes from a {} byte cache blob",
                op.id, copied, source_len
            )));
        }
        let digest = sha256_file(&staging).map_err(fail)?;
        if digest != to {
            return Err(fail(format!(
                "install \"{}\": the staged file hashes to {digest}, not {to}",
                op.id
            )));
        }
        journal.push_step(
            StepKind::Staged,
            &op.id,
            staging_rel(&op.id),
            Some(cache_rel(to)),
        );
        journal.write(root).map_err(fail)?;
        if fault == Some(FaultPoint::AfterStaged) {
            return Err(crash(FaultPoint::AfterStaged));
        }
        std::fs::rename(&staging, &dest)
            .map_err(|e| fail(format!("cannot install {}: {e}", dest.display())))?;
        sync_file(&dest);
        journal.push_step(
            StepKind::Installed,
            &op.id,
            package_rel(&op.id),
            Some(staging_rel(&op.id)),
        );
        journal.write(root).map_err(fail)?;
        if fault == Some(FaultPoint::AfterInstalled) {
            return Err(crash(FaultPoint::AfterInstalled));
        }
    }
    // (4) mods.json, checked first (MODREPO-01-119).
    match LoadPlan::from_list(plan.new_list.clone(), root) {
        Ok(Ok(_)) => {}
        Ok(Err(errors)) => {
            let named: Vec<String> = errors.iter().map(|e| e.describe()).collect();
            return Err(fail(format!(
                "the new load list does not validate ({}); it is not written",
                named.join("; ")
            )));
        }
        Err(e) => {
            return Err(fail(format!(
                "the new load list cannot be checked ({e}); it is not written"
            )))
        }
    }
    crate::loadorder::LoadList::write_atomic(&plan.new_list, root).map_err(fail)?;
    journal.push_step(
        StepKind::WroteModsJson,
        "",
        crate::loadorder::LOAD_LIST_NAME.to_string(),
        None,
    );
    journal.write(root).map_err(fail)?;
    if fault == Some(FaultPoint::AfterModsJsonWritten) {
        return Err(crash(FaultPoint::AfterModsJsonWritten));
    }
    // (5) state.json, serial + 1 (checked by the caller of the steps).
    plan.new_state.save(root).map_err(fail)?;
    journal.push_step(
        StepKind::WroteState,
        "",
        format!(".repo/{STATE_NAME}"),
        None,
    );
    journal.write(root).map_err(fail)?;
    if fault == Some(FaultPoint::AfterStateWritten) {
        return Err(crash(FaultPoint::AfterStateWritten));
    }
    // (6) Commit, delete the journal. The lock is released by the guard's drop.
    journal.committed = true;
    journal.push_step(
        StepKind::Committed,
        "",
        format!(".repo/{JOURNAL_NAME}"),
        None,
    );
    journal.write(root).map_err(fail)?;
    if fault == Some(FaultPoint::AfterCommittedMarked) {
        return Err(crash(FaultPoint::AfterCommittedMarked));
    }
    std::fs::remove_file(Journal::path_for(root))
        .map_err(|e| fail(format!("cannot delete the journal: {e}")))?;
    // After the commit, an older rollback slot of a replaced id goes (depth 1,
    // MODREPO-01-83); the slot this transaction wrote stays.
    sweep_rollback_slots(root, &plan.ops);
    Ok(())
}

/// Remove the older rollback slots of every id an update or removal replaced, keeping the
/// slot this transaction wrote (`rollback/<id>/<from_sha256>.ofpak`, MODREPO-01-83).
/// Runs after the commit and again from committed-journal recovery, so a crash just after
/// the commit mark leaves the same folder as a run that reached the end.
fn sweep_rollback_slots(root: &Path, ops: &[TxnOp]) {
    for op in ops {
        let keep = match (&op.op, &op.from_sha256) {
            (TxnOpKind::Update | TxnOpKind::Remove, Some(sha)) => Some(sha.as_str()),
            _ => None,
        };
        let dir = repo_dir(root).join("rollback").join(&op.id);
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let is_kept = keep.is_some_and(|sha| name == format!("{sha}.ofpak"));
                if !is_kept && entry.path().is_file() {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }
}

/// Recover an interrupted transaction under `.repo/` (MODREPO-01-88). Takes the lock;
/// the game calls it at boot before `ModSet::resolve`, the setup before every write.
pub fn recover(root: &Path) -> Result<RecoveryReport, String> {
    let _guard = LockGuard::acquire(root).map_err(|e| e.to_string())?;
    recover_under_lock(root)
}

fn recover_under_lock(root: &Path) -> Result<RecoveryReport, String> {
    let Some(journal) = Journal::load(root)? else {
        return Ok(RecoveryReport::default());
    };
    if journal.committed {
        // The commit mark stands: delete the journal without undo, and finish the
        // post-commit rollback-slot sweep a crash just after the mark skipped
        // (MODREPO-01-83, -88). Idempotent when the sweep already ran.
        sweep_rollback_slots(root, &journal.plan);
        std::fs::remove_file(Journal::path_for(root))
            .map_err(|e| format!("cannot delete the committed journal: {e}"))?;
        return Ok(RecoveryReport {
            found: true,
            committed_only: true,
            undone_steps: 0,
            notes: Vec::new(),
        });
    }
    // Validate every step's paths before touching anything: recovery never acts outside
    // mods/<id>.ofpak, mods.json and .repo/ (MODREPO-01-88).
    for step in &journal.steps {
        validate_step_path(step)
            .map_err(|e| format!("the journal cannot be undone safely: {e}"))?;
    }
    let mut notes: Vec<String> = Vec::new();
    let mut undone = 0usize;
    for step in journal.steps.iter().rev() {
        match step.kind {
            StepKind::MovedOld => {
                let source = join_rel(root, &step.path);
                let slot = join_rel(root, step.backup.as_deref().unwrap_or_default());
                if !slot.is_file() {
                    notes.push(format!(
                        "step {} (moved_old \"{}\"): {} is gone; the previous package \
                         cannot be put back",
                        step.seq,
                        step.id,
                        slot.display()
                    ));
                } else if source.exists() {
                    notes.push(format!(
                        "step {} (moved_old \"{}\"): {} is in its place; the rollback \
                         slot {} is left alone",
                        step.seq,
                        step.id,
                        source.display(),
                        slot.display()
                    ));
                } else {
                    match std::fs::rename(&slot, &source) {
                        Ok(()) => undone = undone.saturating_add(1),
                        Err(e) => notes.push(format!(
                            "step {} (moved_old \"{}\"): cannot move {} back: {e}",
                            step.seq,
                            step.id,
                            slot.display()
                        )),
                    }
                }
            }
            StepKind::Staged => {
                let staging = join_rel(root, &step.path);
                remove_file_counted(&staging, &mut undone);
            }
            StepKind::Installed => {
                // Reverse order undoes this before its moved_old, which then puts the
                // previous package back; for a plain install there is nothing to put
                // back. Either way the installed file is this transaction's, so it goes.
                let dest = join_rel(root, &step.path);
                remove_file_counted(&dest, &mut undone);
            }
            StepKind::WroteModsJson | StepKind::WroteState | StepKind::Committed => {}
        }
    }
    // Leftover staging files for plan ids (a crash between the copy and its step record).
    for op in &journal.plan {
        if matches!(op.op, TxnOpKind::Install | TxnOpKind::Update) {
            let staging = join_rel(root, &staging_rel(&op.id));
            remove_file_counted(&staging, &mut undone);
        }
    }
    // Restore both files byte-identically (or their absence) from the backups.
    restore_backup(
        root,
        crate::loadorder::LOAD_LIST_NAME,
        journal.mods_json_backup.as_deref(),
        &mut notes,
    )?;
    restore_backup(
        root,
        &format!(".repo/{}", crate::repo_state::STATE_NAME),
        journal.state_backup.as_deref(),
        &mut notes,
    )?;
    if notes.is_empty() {
        std::fs::remove_file(Journal::path_for(root))
            .map_err(|e| format!("cannot delete the recovered journal: {e}"))?;
        Ok(RecoveryReport {
            found: true,
            committed_only: false,
            undone_steps: undone,
            notes,
        })
    } else {
        // Keep the journal for `sfkit mods.repo recover` (MODREPO-01-88).
        Err(format!(
            "the interrupted transaction could not be fully undone ({}); the journal \
             is kept: {}",
            notes.len(),
            notes.join("; ")
        ))
    }
}

fn remove_file_counted(path: &Path, undone: &mut usize) {
    if path.is_file() && std::fs::remove_file(path).is_ok() {
        *undone = undone.saturating_add(1);
    }
}

fn restore_backup(
    root: &Path,
    rel: &str,
    backup_hex: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<(), String> {
    let target = join_rel(root, rel);
    match backup_hex {
        Some(hex) => {
            let bytes = hex_decode(hex)?;
            write_bytes_atomic(&target, &bytes).map_err(|e| format!("cannot restore {rel}: {e}"))
        }
        None => {
            if target.exists() {
                std::fs::remove_file(&target).map_err(|e| format!("cannot remove {rel}: {e}"))?;
            }
            let _ = notes;
            Ok(())
        }
    }
}

/// Whether a journal step may be undone by [`recover`]: its paths are exactly the ones
/// its kind is allowed to touch, derived from its id (MODREPO-01-88).
fn validate_step_path(step: &JournalStep) -> Result<(), String> {
    let plain_id = is_plain_id(&step.id) && !step.id.starts_with('.');
    match step.kind {
        StepKind::MovedOld => {
            if !plain_id {
                return Err(format!("step {} names mod {:?}", step.seq, step.id));
            }
            if step.path != package_rel(&step.id) {
                return Err(format!(
                    "step {} path {:?} is not the package",
                    step.seq, step.path
                ));
            }
            let slot = step.backup.as_deref().unwrap_or_default();
            let prefix = format!(".repo/rollback/{}/", step.id);
            let sha = slot
                .strip_prefix(&prefix)
                .and_then(|rest| rest.strip_suffix(".ofpak"))
                .unwrap_or_default();
            if !is_sha256_hex(sha) {
                return Err(format!(
                    "step {} backup {slot:?} is not its rollback slot",
                    step.seq
                ));
            }
            Ok(())
        }
        StepKind::Staged => {
            if !plain_id || step.path != staging_rel(&step.id) {
                return Err(format!(
                    "step {} path {:?} is not its staging file",
                    step.seq, step.path
                ));
            }
            let cache = step.backup.as_deref().unwrap_or_default();
            let sha = cache
                .strip_prefix(".repo/cache/")
                .and_then(|rest| rest.strip_suffix(".ofpak"))
                .unwrap_or_default();
            if !is_sha256_hex(sha) {
                return Err(format!(
                    "step {} backup {cache:?} is not a cache blob",
                    step.seq
                ));
            }
            Ok(())
        }
        StepKind::Installed => {
            if !plain_id || step.path != package_rel(&step.id) {
                return Err(format!(
                    "step {} path {:?} is not the package",
                    step.seq, step.path
                ));
            }
            Ok(())
        }
        StepKind::WroteModsJson => {
            if step.path == crate::loadorder::LOAD_LIST_NAME {
                Ok(())
            } else {
                Err(format!(
                    "step {} path {:?} is not mods.json",
                    step.seq, step.path
                ))
            }
        }
        StepKind::WroteState => {
            if step.path == format!(".repo/{}", crate::repo_state::STATE_NAME) {
                Ok(())
            } else {
                Err(format!(
                    "step {} path {:?} is not the state file",
                    step.seq, step.path
                ))
            }
        }
        StepKind::Committed => {
            if step.path == format!(".repo/{JOURNAL_NAME}") {
                Ok(())
            } else {
                Err(format!(
                    "step {} path {:?} is not the journal",
                    step.seq, step.path
                ))
            }
        }
    }
}

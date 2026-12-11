// SPDX-License-Identifier: GPL-3.0-or-later
//! The session ledgers (`docs/TESTING.md`, "Live playtest driver"): what went wrong and what was
//! cheated, collected for the whole run so a playtest can say "0 Lua faults, 0 missing texts" and
//! "these dev tools were used", and a scenario can assert it (`expect errors.lua.len == 0`).
//!
//! * **Errors** (PLAYTEST-005): Lua faults (by place, with counts and the first tick), the script
//!   host's load warnings, the script API gaps (`sf_scriptapi::Coverage::gaps`: recorded no-ops,
//!   unbound names, conditions the pump could not evaluate), texts the string table has no entry
//!   for (`sf_ui::text::missing`), GPU/validation errors and panics.
//! * **Cheats** (PLAYTEST-008): every dev-menu command, every scenario `setup` fixture and every
//!   walker assist used, with counts and the first tick.
//!
//! The ledgers are process-wide (the places that see an error - the console intake, the loader,
//! a panic hook, the GPU error callback - have no handle on the game). Each **new** fault is
//! appended as one JSON line to `<run-dir>/errors.jsonl` the moment it is seen, so a run that dies
//! still says what it saw. Nothing here changes what the game does.

use serde_json::{json, Value};
use sf_scriptapi::ScriptApi;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Debug, Default)]
struct Seen {
    count: u64,
    first_tick: u64,
}

impl Seen {
    fn hit(&mut self, count: u64, tick: u64) -> bool {
        let new = self.count == 0;
        if new {
            self.first_tick = tick;
        }
        self.count = self.count.max(count);
        new
    }
}

#[derive(Clone, Debug, Default)]
struct LuaFault {
    seen: Seen,
    error: String,
    context: Vec<String>,
}

#[derive(Debug)]
struct Ledger {
    run_dir: Option<PathBuf>,
    tick: u64,
    lua: BTreeMap<String, LuaFault>,
    warnings: BTreeMap<String, Seen>,
    gaps: BTreeMap<(String, String), Seen>,
    missing_text: BTreeMap<(u16, u8), Seen>,
    gpu: Vec<(u64, String)>,
    panics: Vec<(u64, String)>,
    devmenu: BTreeMap<String, Seen>,
    setups: BTreeMap<String, Seen>,
    assists: BTreeMap<String, Seen>,
}

impl Ledger {
    const fn new() -> Self {
        Self {
            run_dir: None,
            tick: 0,
            lua: BTreeMap::new(),
            warnings: BTreeMap::new(),
            gaps: BTreeMap::new(),
            missing_text: BTreeMap::new(),
            gpu: Vec::new(),
            panics: Vec::new(),
            devmenu: BTreeMap::new(),
            setups: BTreeMap::new(),
            assists: BTreeMap::new(),
        }
    }

    /// Append one JSON line to `errors.jsonl` in the run dir (best effort).
    fn line(&self, value: &Value) {
        let Some(dir) = &self.run_dir else {
            return;
        };
        let _ = std::fs::create_dir_all(dir);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("errors.jsonl"))
        {
            let _ = writeln!(file, "{value}");
        }
    }
}

#[cfg(not(test))]
static LEDGER: Mutex<Ledger> = Mutex::new(Ledger::new());

#[cfg(not(test))]
fn with<T>(f: impl FnOnce(&mut Ledger) -> T) -> Option<T> {
    LEDGER.lock().ok().map(|mut l| f(&mut l))
}

// The unit tests keep one ledger per test thread: the process-wide one counted every parallel
// test's dev-menu cheats and Lua faults into the ledger tests' exact counts (flake48).
#[cfg(test)]
thread_local! {
    static LEDGER: std::cell::RefCell<Ledger> = const { std::cell::RefCell::new(Ledger::new()) };
}

#[cfg(test)]
fn with<T>(f: impl FnOnce(&mut Ledger) -> T) -> Option<T> {
    LEDGER.with(|l| l.try_borrow_mut().ok().map(|mut l| f(&mut l)))
}

/// The run's folder: `errors.jsonl` and `panic.txt` go there.
pub fn set_run_dir(dir: &Path) {
    with(|l| l.run_dir = Some(dir.to_path_buf()));
}

/// The sim tick the next entries are stamped with (the driver sets it each frame).
pub fn set_tick(tick: u64) {
    with(|l| l.tick = tick);
}

/// The sim tick the ledgers are stamped with now.
pub fn tick() -> u64 {
    with(|l| l.tick).unwrap_or(0)
}

/// Forget everything (the tests share one process).
#[cfg(test)]
pub fn reset() {
    with(|l| *l = Ledger::new());
}

// ----- errors ----------------------------------------------------------------------------------

/// A console message of the script host (`ScriptApi::take_faults`): the whole block, and whether it
/// is a summary of repeats. `tick` is the sim tick it happened on (0 while a platform loads).
pub fn lua_fault(text: &str, repeat: bool, tick: u64) {
    let headline = text.lines().next().unwrap_or("");
    let Some(rest) = headline.strip_prefix("lua error: ") else {
        // A message that is not a fault block (the overflow summary): kept under its own key.
        with(|l| {
            let new = l
                .lua
                .entry(headline.to_string())
                .or_default()
                .seen
                .hit(1, tick);
            if new {
                l.line(&json!({"kind": "lua", "tick": tick, "text": headline}));
            }
        });
        return;
    };
    let (place, error) = rest.split_once(": ").unwrap_or((rest, ""));
    let (error, total) = split_repeat_suffix(error);
    let context: Vec<String> = text.lines().skip(1).map(|l| l.trim().to_string()).collect();
    with(|l| {
        let entry = l.lua.entry(place.to_string()).or_default();
        let new = entry.seen.hit(total.unwrap_or(1), tick);
        if !repeat || entry.error.is_empty() {
            entry.error = error.to_string();
        }
        if !repeat && !context.is_empty() {
            entry.context = context.clone();
        }
        if new {
            let record = json!({
                "kind": "lua", "tick": tick, "place": place, "error": error, "context": context,
            });
            l.line(&record);
        }
    });
}

/// `("boom (3 more times, 4 in all)")` -> `("boom", Some(4))`.
fn split_repeat_suffix(error: &str) -> (&str, Option<u64>) {
    let Some(start) = error.rfind(" (") else {
        return (error, None);
    };
    let tail = error.get(start + 2..).unwrap_or("");
    let Some(body) = tail.strip_suffix(" in all)") else {
        return (error, None);
    };
    let total = body
        .rsplit_once(", ")
        .and_then(|(_, n)| n.trim().parse::<u64>().ok());
    match total {
        Some(n) => (error.get(..start).unwrap_or(error), Some(n)),
        None => (error, None),
    }
}

/// A script load warning (`ScriptApi::warnings`).
pub fn script_warning(file: &str, platform: u32, message: &str, tick: u64) {
    let key = format!("{file} (platform {platform}): {message}");
    with(|l| {
        if l.warnings.entry(key.clone()).or_default().hit(1, tick) {
            l.line(&json!({"kind": "script_warning", "tick": tick, "warning": key}));
        }
    });
}

/// Take in the script host's own tallies: the load warnings, and the API gaps (counts grow as the
/// scripts keep calling). New names are written to `errors.jsonl`; Lua fault counts are refreshed
/// from the host's exact per-place counters.
pub fn sync_script(api: &ScriptApi) {
    let gaps = api.coverage().gaps();
    let tick = with(|l| l.tick).unwrap_or(0);
    for w in api.warnings() {
        script_warning(&w.file, w.platform, &w.message, tick);
    }
    with(|l| {
        for g in gaps {
            let key = (g.bucket.to_string(), g.name.clone());
            let entry = l.gaps.entry(key).or_default();
            let new = entry.count == 0;
            entry.count = g.count;
            if new {
                entry.first_tick = g.first_tick;
                let record = json!({
                    "kind": "api_gap", "tick": g.first_tick, "bucket": g.bucket, "name": g.name,
                });
                l.line(&record);
            }
        }
        // The exact count of each fault place, from the host (the console only prints a summary
        // now and then).
        for (place, fault) in &mut l.lua {
            if let Some((file, line)) = place.rsplit_once(':') {
                if let Ok(line) = line.parse::<u32>() {
                    fault.seen.count = fault.seen.count.max(api.faults_at(file, line));
                }
            }
        }
    });
}

/// Take in the texts the string table had no entry for (`sf_ui::text::missing`).
pub fn sync_text() {
    let missing = sf_ui::text::missing();
    with(|l| {
        let tick = l.tick;
        for m in missing {
            let entry = l.missing_text.entry((m.id, m.kind)).or_default();
            let new = entry.count == 0;
            entry.count = m.lookups;
            if new {
                entry.first_tick = tick;
                let record = json!({
                    "kind": "missing_text", "tick": tick, "id": m.id,
                    "placeholder": format!("#{} <has no entry> Ui{}", m.id, m.kind),
                });
                l.line(&record);
            }
        }
    });
}

/// A GPU or validation error (the device's callback calls this just before the process ends).
pub fn gpu_error(text: &str) {
    with(|l| {
        let tick = l.tick;
        l.gpu.push((tick, text.to_string()));
        l.line(&json!({"kind": "gpu", "tick": tick, "text": text}));
    });
}

/// A panic (the hook below): recorded, and written to `panic.txt`.
fn panic_seen(text: &str) {
    // `try_lock`: a panic raised while the ledger is locked must not deadlock the hook.
    #[cfg(not(test))]
    if let Ok(mut l) = LEDGER.try_lock() {
        record_panic(&mut l, text);
    }
    #[cfg(test)]
    LEDGER.with(|l| {
        if let Ok(mut l) = l.try_borrow_mut() {
            record_panic(&mut l, text);
        }
    });
}

fn record_panic(l: &mut Ledger, text: &str) {
    let tick = l.tick;
    l.panics
        .push((tick, text.lines().next().unwrap_or("").to_string()));
    let first = text.lines().next().unwrap_or("");
    l.line(&json!({"kind": "panic", "tick": tick, "text": first}));
}

/// The `errors` probe root key.
pub fn errors_json(api: Option<&ScriptApi>) -> Value {
    if let Some(api) = api {
        sync_script(api);
    }
    sync_text();
    with(|l| {
        let lua: Vec<Value> = l
            .lua
            .iter()
            .map(|(place, f)| {
                json!({"place": place, "error": f.error, "count": f.seen.count,
                       "first_tick": f.seen.first_tick, "context": f.context})
            })
            .collect();
        let warnings: Vec<Value> = l
            .warnings
            .iter()
            .map(|(w, s)| json!({"warning": w, "count": s.count, "first_tick": s.first_tick}))
            .collect();
        let gap_list = |bucket: &str| -> Vec<Value> {
            l.gaps
                .iter()
                .filter(|((b, _), _)| b == bucket)
                .map(|((_, name), s)| {
                    json!({"name": name, "count": s.count, "first_tick": s.first_tick})
                })
                .collect()
        };
        let missing: Vec<Value> = l
            .missing_text
            .iter()
            .map(|((id, kind), s)| {
                json!({"id": id, "placeholder": format!("#{id} <has no entry> Ui{kind}"),
                       "lookups": s.count, "first_tick": s.first_tick})
            })
            .collect();
        let gpu: Vec<Value> = l
            .gpu
            .iter()
            .map(|(tick, text)| json!({"tick": tick, "text": text}))
            .collect();
        let panics: Vec<Value> = l
            .panics
            .iter()
            .map(|(tick, text)| json!({"tick": tick, "text": text}))
            .collect();
        let api_gaps = json!({
            "noop": gap_list("recorded no-op"),
            "unbound": gap_list("unbound"),
            "unevaluated": gap_list("unevaluated"),
        });
        let total =
            lua.len() + warnings.len() + missing.len() + gpu.len() + panics.len() + l.gaps.len();
        json!({
            "total": total,
            "lua": lua, "script_warnings": warnings, "api_gaps": api_gaps,
            "missing_text": missing, "gpu": gpu, "panics": panics,
        })
    })
    .unwrap_or(Value::Null)
}

// ----- cheats ----------------------------------------------------------------------------------

/// A dev-menu command was applied (`Ctrl+Insert`, `docs/DEVMENU.md`).
pub fn cheat_devmenu(name: &str) {
    with(|l| {
        let tick = l.tick;
        l.devmenu
            .entry(name.to_string())
            .or_default()
            .hit_more(tick);
    });
}

/// A scenario `setup` fixture ran (a state change no click made).
pub fn cheat_setup(kind: &str) {
    with(|l| {
        let tick = l.tick;
        l.setups.entry(kind.to_string()).or_default().hit_more(tick);
    });
}

/// A walker assist was on (the AI played the avatar, figures were left out of fights...).
pub fn cheat_assist(name: &str) {
    with(|l| {
        let tick = l.tick;
        l.assists
            .entry(name.to_string())
            .or_default()
            .hit_more(tick);
    });
}

impl Seen {
    /// One more use.
    fn hit_more(&mut self, tick: u64) {
        if self.count == 0 {
            self.first_tick = tick;
        }
        self.count += 1;
    }
}

/// The `cheats` probe root key.
pub fn cheats_json() -> Value {
    with(|l| {
        let list = |m: &BTreeMap<String, Seen>| -> Value {
            Value::Object(
                m.iter()
                    .map(|(k, s)| {
                        (
                            k.clone(),
                            json!({"count": s.count, "first_tick": s.first_tick}),
                        )
                    })
                    .collect(),
            )
        };
        let sum = |m: &BTreeMap<String, Seen>| m.values().map(|s| s.count).sum::<u64>();
        json!({
            "total": sum(&l.devmenu) + sum(&l.setups) + sum(&l.assists),
            "devmenu": list(&l.devmenu),
            "setup": list(&l.setups),
            "assists": list(&l.assists),
        })
    })
    .unwrap_or(Value::Null)
}

/// The kind of a `setup` fixture, from its debug text (`HeroAt(3, 4)` -> `hero_at`).
pub fn setup_kind(debug: &str) -> String {
    let name: String = debug
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether a `setup` kind is a walker assist (it lets the game play or protect the avatar for the
/// player) rather than a plain state change.
pub fn is_assist(kind: &str) -> bool {
    matches!(kind, "aiwalk" | "peace" | "vip")
}

// ----- the panic hook ----------------------------------------------------------------------------

/// The text of `panic.txt`: the message, the place, the thread and the backtrace.
fn panic_text(message: &str, location: &str, thread: &str, backtrace: &str) -> String {
    format!("panic: {message}\nat: {location}\nthread: {thread}\n\nbacktrace:\n{backtrace}\n")
}

/// Install the panic hook: the first line of the report goes to the ledger, the whole report to
/// `<run-dir>/panic.txt` (appended, a second panic keeps the first); the previous hook still runs.
pub fn install_panic_hook(run_dir: &Path) {
    set_run_dir(run_dir);
    let dir = run_dir.to_path_buf();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "(a panic with no text)".to_string()
        };
        let location = info
            .location()
            .map_or_else(|| "unknown".to_string(), ToString::to_string);
        let thread = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let text = panic_text(&message, &location, &thread, &backtrace);
        panic_seen(&format!("{message} at {location}"));
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("panic.txt"))
        {
            let _ = file.write_all(text.as_bytes());
        }
        previous(info);
    }));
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

    /// The tests that reset the ledger take this lock. (Under test the ledger is per thread, so
    /// no other test's entries reach them; the lock is kept for the run dir's files.)
    static SERIAL: Mutex<()> = Mutex::new(());

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of-ledger-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const BLOCK: &str = "lua error: script/p7/n2494.lua:112: attempt to index a nil value\n  \
                         while running the state machine of NPC 2494\n  \
                         traceback: OnDeath at script/p7/n2494.lua:112";

    #[test]
    fn a_lua_fault_is_counted_by_place_with_its_first_tick_and_written_once() {
        let _g = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reset();
        let dir = temp("lua");
        set_run_dir(&dir);
        lua_fault(BLOCK, false, 41);
        lua_fault(
            "lua error: script/p7/n2494.lua:112: attempt to index a nil value (6 more times, 7 in all)",
            true,
            90,
        );
        let e = errors_json(None);
        let lua = e["lua"].as_array().unwrap();
        assert_eq!(lua.len(), 1, "{e}");
        assert_eq!(lua[0]["place"], "script/p7/n2494.lua:112");
        assert_eq!(lua[0]["error"], "attempt to index a nil value");
        assert_eq!(lua[0]["count"], 7);
        assert_eq!(lua[0]["first_tick"], 41);
        assert_eq!(lua[0]["context"].as_array().unwrap().len(), 2);
        // One new place, one jsonl line.
        let lines = std::fs::read_to_string(dir.join("errors.jsonl")).unwrap();
        assert_eq!(lines.lines().count(), 1, "{lines}");
        assert!(lines.contains("\"kind\":\"lua\""));
        reset();
    }

    #[test]
    fn the_repeat_suffix_is_read_and_a_plain_error_is_left_alone() {
        assert_eq!(
            split_repeat_suffix("boom (3 more times, 4 in all)"),
            ("boom", Some(4))
        );
        assert_eq!(split_repeat_suffix("bad (thing)"), ("bad (thing)", None));
        assert_eq!(split_repeat_suffix("plain"), ("plain", None));
    }

    #[test]
    fn a_clean_run_reports_zero_and_cheats_are_counted() {
        let _g = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reset();
        assert_eq!(errors_json(None)["total"], 0);
        assert_eq!(cheats_json()["total"], 0);
        set_tick(5);
        cheat_devmenu("heal");
        cheat_devmenu("heal");
        cheat_setup("hero_at");
        cheat_assist("aiwalk");
        let c = cheats_json();
        assert_eq!(c["total"], 4);
        assert_eq!(c["devmenu"]["heal"]["count"], 2);
        assert_eq!(c["devmenu"]["heal"]["first_tick"], 5);
        assert_eq!(c["setup"]["hero_at"]["count"], 1);
        assert_eq!(c["assists"]["aiwalk"]["count"], 1);
        reset();
    }

    #[test]
    fn warnings_gpu_errors_and_panics_are_listed() {
        let _g = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reset();
        script_warning("script/p9/n1.lua", 9, "CreateStateMachine: nil", 0);
        script_warning("script/p9/n1.lua", 9, "CreateStateMachine: nil", 5);
        gpu_error("wgpu error: validation");
        let e = errors_json(None);
        assert_eq!(e["script_warnings"].as_array().unwrap().len(), 1);
        assert_eq!(e["gpu"].as_array().unwrap().len(), 1);
        assert_eq!(e["total"], 2);
        reset();
    }

    #[test]
    fn setup_kinds_are_snake_case() {
        assert_eq!(setup_kind("HeroAt(3, 4)"), "hero_at");
        assert_eq!(setup_kind("Peace"), "peace");
        assert_eq!(setup_kind("AiWalk { hard: true }"), "ai_walk");
        assert!(is_assist("peace"));
        assert!(!is_assist("hero_at"));
    }

    /// The hook writes `panic.txt` with the message, the place and a backtrace, and the ledger
    /// lists the panic.
    #[test]
    fn a_panic_writes_its_report() {
        // The panic hook is process-wide: the crash tests' hooks take turns with this one.
        let _h = crate::gamelog::TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _g = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reset();
        let dir = temp("panic");
        let before = std::panic::take_hook();
        std::panic::set_hook(before);
        install_panic_hook(&dir);
        let caught = std::panic::catch_unwind(|| {
            panic!("the playtest panic");
        });
        assert!(caught.is_err());
        // Back to the default hook for the rest of the test binary.
        let _ = std::panic::take_hook();
        let text = std::fs::read_to_string(dir.join("panic.txt")).unwrap();
        assert!(text.contains("panic: the playtest panic"), "{text}");
        assert!(text.contains("ledger.rs"), "{text}");
        assert!(text.contains("backtrace:"), "{text}");
        let e = errors_json(None);
        // (A panic of another test thread while the hook is installed is listed too.)
        assert!(
            e["panics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["text"].as_str().unwrap().contains("the playtest panic")),
            "{e}"
        );
        reset();
    }
}

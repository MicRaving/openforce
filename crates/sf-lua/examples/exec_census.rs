// SPDX-License-Identifier: GPL-3.0-or-later
//! The execution census over the shipped bytecode: does the bytecode executor actually *run*
//! the game's scripts, and how far does it get?
//!
//! WP-06's T6.6 decision made the PAK bytecode the authoritative runtime script set (ledger
//! WPF-7). The undump census (`sfkit verify luac`, `tests/bytecode.rs`) proves all 10,518
//! distinct compiled chunks *load*; this tool answers the next question: how many *execute*
//! when handed to the machine, and for the rest, exactly why they stop.
//!
//! Run it (dev-time; reads the install in place, writes nothing):
//!   `cargo run -p sf-lua --example exec_census`
//!   `SF_CENSUS_BUDGET=2000000 SF_CENSUS_SHARED=0 cargo run -p sf-lua --example exec_census`
//!
//! Two passes:
//!   * **isolated** - each chunk in a fresh state with the standard library installed. The
//!     honest floor: what one chunk can do alone.
//!   * **shared** - one state across every chunk in sorted path order, so a global an earlier
//!     script defines is present for a later one. Closer to the engine, which loads scripts
//!     into one global table.
//!
//! Neither pass provides the engine's host bindings (WP-07): a chunk that calls `CreateObject`
//! stops there, and that is a named category, not a failure of the machine.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sf_lua::error::LuaErrorKind;
use sf_lua::LuaError;

/// The instruction budget one chunk gets. Generous enough for a script that builds tables at
/// load time, small enough that a runaway loop is a refusal in well under a second.
fn budget() -> u64 {
    std::env::var("SF_CENSUS_BUDGET")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5_000_000)
}

/// One chunk's outcome, categorised.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Category {
    /// Ran to completion inside the budget.
    Executed,
    /// Stopped at a call/index of a value the environment does not provide: an engine host
    /// binding, or a global another script defines (isolated pass).
    NeedsHost,
    /// Stopped at another run-time error (arithmetic on nil, table index nil, ...).
    RuntimeError,
    /// Exceeded the instruction budget.
    Budget,
    /// Exceeded the call-depth guard.
    Depth,
    /// The chunk did not load.
    LoadRefused,
}

impl Category {
    fn label(self) -> &'static str {
        match self {
            Category::Executed => "executed",
            Category::NeedsHost => "needs_host_binding",
            Category::RuntimeError => "runtime_error",
            Category::Budget => "refused_budget",
            Category::Depth => "refused_depth",
            Category::LoadRefused => "refused_load",
        }
    }
}

/// Classify a run failure. `None` means it ran.
fn classify(err: &LuaError) -> (Category, String) {
    let m = err.message.as_str();
    if err.kind == LuaErrorKind::Limit && m.contains("step budget") {
        return (Category::Budget, m.to_string());
    }
    if err.kind == LuaErrorKind::Limit {
        return (Category::Depth, m.to_string());
    }
    if m.starts_with("attempt to call a nil value")
        || m.starts_with("attempt to index a nil value")
        || m.starts_with("attempt to index global")
    {
        return (Category::NeedsHost, first_line(m));
    }
    (Category::RuntimeError, first_line(m))
}

/// The first line of a multi-line Lua error, for grouping.
fn first_line(m: &str) -> String {
    m.lines().next().unwrap_or(m).to_string()
}

/// The distinct compiled chunks the install ships: case-folded stored path -> bytes. Also
/// returns the count of distinct source-shaped `.lua` entries (the one entry that is not a
/// compiled dump).
fn collect_chunks(install: &Path) -> (Vec<(String, Vec<u8>)>, usize, usize) {
    let mut paks: Vec<PathBuf> = Vec::new();
    let mut stack = vec![install.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("pak"))
                .unwrap_or(false)
            {
                paks.push(path);
            }
        }
    }
    paks.sort();

    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut chunks: Vec<(String, Vec<u8>)> = Vec::new();
    let mut source_entries = 0usize;
    let mut unreadable = 0usize;
    for pak in &paks {
        let Ok(bytes) = std::fs::read(pak) else {
            unreadable += 1;
            continue;
        };
        let Ok(archive) = sf_io::pak::PakArchive::parse(&bytes) else {
            unreadable += 1;
            continue;
        };
        for entry in archive.entries() {
            let stored = entry.full_path();
            if !stored.to_ascii_lowercase().ends_with(".lua") {
                continue;
            }
            let key = stored.to_ascii_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            let Ok(data) = archive.read(&entry) else {
                unreadable += 1;
                continue;
            };
            if data.len() >= 5 && data[..5] == [0x1b, 0x4c, 0x75, 0x61, 0x40] {
                chunks.push((key, data.to_vec()));
            } else {
                source_entries += 1;
            }
        }
    }
    chunks.sort_by(|a, b| a.0.cmp(&b.0));
    (chunks, source_entries, unreadable)
}

/// The names the standard library defines, read from a freshly installed state so the list
/// can never drift from `stdlib::install`.
fn stdlib_names() -> BTreeSet<String> {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    let mut out = BTreeSet::new();
    for (k, _v) in st.globals().borrow().pairs() {
        if let sf_lua::Value::Str(s) = k {
            out.insert(String::from_utf8_lossy(&s).into_owned());
        }
    }
    out
}

/// Walk a proto tree collecting the names read and written as globals, and the number of
/// instruction words. `reads` are `OP_GETGLOBAL` names, `writes` are `OP_SETGLOBAL` names.
fn scan_proto(
    proto: &sf_lua::BcProto,
    reads: &mut BTreeSet<String>,
    writes: &mut BTreeSet<String>,
) {
    for &word in &proto.code {
        let op = word & 0x3f;
        // OP_GETGLOBAL = 12, OP_SETGLOBAL = 19 (bcexec's constants).
        if op == 12 || op == 19 {
            let k = (word >> 6) as usize;
            if let Some(Some(bytes)) = proto.kstr.get(k) {
                let name = String::from_utf8_lossy(bytes).into_owned();
                if op == 12 {
                    reads.insert(name);
                } else {
                    writes.insert(name);
                }
            }
        }
    }
    for sub in &proto.kproto {
        scan_proto(sub, reads, writes);
    }
}

/// A tally of outcomes.
#[derive(Default)]
struct Tally {
    counts: BTreeMap<&'static str, usize>,
    /// For the non-executed categories, the top error messages.
    reasons: BTreeMap<String, usize>,
}

impl Tally {
    fn add(&mut self, cat: Category, reason: Option<String>) {
        *self.counts.entry(cat.label()).or_insert(0) += 1;
        if let Some(r) = reason {
            *self.reasons.entry(r).or_insert(0) += 1;
        }
    }

    fn report(&self, pass: &str, total: usize) {
        println!("\n== {pass} pass: {total} chunks ==");
        let order = [
            "executed",
            "needs_host_binding",
            "runtime_error",
            "refused_budget",
            "refused_depth",
            "refused_load",
        ];
        for label in order {
            let n = self.counts.get(label).copied().unwrap_or(0);
            let pct = if total == 0 {
                0.0
            } else {
                100.0 * n as f64 / total as f64
            };
            println!("  {label:<20} {n:>6}  ({pct:.1}%)");
        }
        if !self.reasons.is_empty() {
            println!("  top refusal reasons:");
            let mut v: Vec<(&String, &usize)> = self.reasons.iter().collect();
            v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            for (msg, n) in v.into_iter().take(15) {
                println!("    {n:>6}  {msg}");
            }
        }
    }
}

fn main() {
    let install = std::env::var("SPELLFORCE_INSTALL")
        .unwrap_or_else(|_| r"D:\spellforce_reconstruction\game_data\gamefiles_shard".into());
    let install = PathBuf::from(install);
    if !install.is_dir() {
        println!(
            "skip: install root {} is absent (set SPELLFORCE_INSTALL)",
            install.display()
        );
        return;
    }

    let (chunks, source_entries, unreadable) = collect_chunks(&install);
    let stdlib = stdlib_names();
    let b = budget();
    println!(
        "population: {} distinct compiled chunks across the install's PAK archives \
         ({source_entries} source-shaped entry, {unreadable} unreadable); \
         standard library: {} globals; budget: {b} instructions/chunk",
        chunks.len(),
        stdlib.len()
    );

    // Static inventory: the globals the corpus reads and writes, and per-chunk host refs.
    let mut reads: BTreeSet<String> = BTreeSet::new();
    let mut writes: BTreeSet<String> = BTreeSet::new();
    let mut words: u64 = 0;
    let mut reads_per_chunk: Vec<BTreeSet<String>> = Vec::with_capacity(chunks.len());
    for (_key, bytes) in &chunks {
        let mut chunk_reads: BTreeSet<String> = BTreeSet::new();
        if let Ok(proto) = sf_lua::undump("chunk", bytes) {
            words += count_words(&proto);
            scan_proto(&proto, &mut chunk_reads, &mut writes);
        }
        reads.extend(chunk_reads.iter().cloned());
        reads_per_chunk.push(chunk_reads);
    }
    let host: BTreeSet<String> = reads
        .iter()
        .filter(|n| !stdlib.contains(*n) && !writes.contains(*n))
        .cloned()
        .collect();
    let host_sorted: Vec<String> = host.iter().cloned().collect();
    println!(
        "static scan: {} global names read, {} written; {} referenced names are neither in \
         the standard library nor statically defined by any shipped script (the unresolved \
         global surface: engine host bindings, plus any global a script defines only \
         dynamically)",
        reads.len(),
        writes.len(),
        host.len()
    );
    println!(
        "  first 40 unresolved globals: {:?}",
        host_sorted.iter().take(40).collect::<Vec<_>>()
    );
    println!("  total instruction words in the corpus: {words}");

    // Pass 1: isolated.
    let mut isolated = Tally::default();
    let mut budget_hits: Vec<String> = Vec::new();
    let mut host_hits: BTreeMap<String, usize> = BTreeMap::new();
    for (i, (key, bytes)) in chunks.iter().enumerate() {
        let proto = match sf_lua::undump(&format!("pak `{key}'"), bytes) {
            Ok(p) => p,
            Err(e) => {
                isolated.add(Category::LoadRefused, Some(first_line(&e.message)));
                continue;
            }
        };
        let mut st = sf_lua::State::new();
        sf_lua::install(&mut st);
        st.set_step_budget(Some(b));
        let closure = sf_lua::bytecode::chunk_value(proto);
        match sf_lua::call_value(&mut st, &closure, Vec::new()) {
            Ok(_) => isolated.add(Category::Executed, None),
            Err(e) => {
                let (cat, reason) = classify(&e);
                if cat == Category::Budget {
                    budget_hits.push(key.clone());
                }
                if cat == Category::RuntimeError {
                    println!("  runtime error in {key}: {reason}");
                }
                if cat == Category::NeedsHost {
                    if let Some(refs) = reads_per_chunk.get(i) {
                        for name in refs {
                            if host.contains(name) {
                                *host_hits.entry(name.clone()).or_insert(0) += 1;
                            }
                        }
                    }
                }
                isolated.add(cat, Some(reason));
            }
        }
    }
    isolated.report("isolated", chunks.len());
    if !budget_hits.is_empty() {
        println!(
            "  budget-refused chunks (first 20): {:?}",
            budget_hits.iter().take(20).collect::<Vec<_>>()
        );
    }
    let mut hv: Vec<(&String, &usize)> = host_hits.iter().collect();
    hv.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    println!("  unresolved globals referenced by the stopped chunks (chunks, top 25):");
    for (name, n) in hv.into_iter().take(25) {
        println!("    {n:>5}  {name}");
    }

    // Pass 2: shared environment, sorted path order.
    if std::env::var("SF_CENSUS_SHARED")
        .map(|v| v != "0")
        .unwrap_or(true)
    {
        let mut shared = Tally::default();
        let mut st = sf_lua::State::new();
        sf_lua::install(&mut st);
        for (key, bytes) in &chunks {
            let proto = match sf_lua::undump(&format!("pak `{key}'"), bytes) {
                Ok(p) => p,
                Err(e) => {
                    shared.add(Category::LoadRefused, Some(first_line(&e.message)));
                    continue;
                }
            };
            st.set_step_budget(Some(b));
            let _ = st.take_output();
            let closure = sf_lua::bytecode::chunk_value(proto);
            match sf_lua::call_value(&mut st, &closure, Vec::new()) {
                Ok(_) => shared.add(Category::Executed, None),
                Err(e) => {
                    let (cat, reason) = classify(&e);
                    shared.add(cat, Some(reason));
                }
            }
        }
        shared.report("shared", chunks.len());
    }
}

/// Count every instruction word in a proto tree.
fn count_words(proto: &sf_lua::BcProto) -> u64 {
    let mut n = proto.code.len() as u64;
    for sub in &proto.kproto {
        n += count_words(sub);
    }
    n
}

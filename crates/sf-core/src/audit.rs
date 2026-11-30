// SPDX-License-Identifier: GPL-3.0-or-later
//! The read audit: every lookup the game makes through its shared asset resolvers, with the
//! layer that answered it, and every miss (`OPENFORCE_READ_AUDIT=<file>`).
//!
//! A packed install (`base.ofpak`, the folder packs, `videos.ofpak`) resolves names through the
//! same code as a loose tree, so a family that one layout finds and the other does not is a defect
//! that no per-feature test sees. The audit makes it visible: with the switch set, every lookup of
//! the VFS, the curated folder's sources, the cutscene player and the art loaders is logged once
//! per `(caller, name, answer)` as one tab-separated line
//!
//! ```text
//! HIT    <caller>  <name>  <layer>
//! MISS   <caller>  <name>
//! ```
//!
//! and counted per area (the name's first path segment). The counts are what a scenario's probe
//! asserts (`reads.misses`); the file is what a person reads. Without the switch every call is one
//! relaxed atomic load.
//!
//! This is a debugging aid: it reads and writes nothing the game uses.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

/// The environment variable that turns the audit on; its value is the file the lines go to
/// (`-` for stderr).
pub const ENV: &str = "OPENFORCE_READ_AUDIT";

/// 0 = not read yet, 1 = off, 2 = on.
static STATE: AtomicU8 = AtomicU8::new(0);

/// How many distinct lines the audit keeps in memory before it only counts (a bound, not a
/// limit anybody should reach: a session's distinct names are in the tens of thousands).
const MAX_DISTINCT: usize = 400_000;

#[derive(Default)]
struct Audit {
    out: Option<Box<dyn Write + Send>>,
    seen: BTreeSet<(u8, String, String)>,
    /// `(area, hit)` -> distinct names.
    areas: BTreeMap<String, (u64, u64)>,
    /// The distinct misses, `(caller, name)`, in first-seen order.
    misses: Vec<(String, String)>,
    /// The distinct hits' layers, `layer -> count`.
    layers: BTreeMap<String, u64>,
}

fn audit() -> &'static Mutex<Audit> {
    static AUDIT: OnceLock<Mutex<Audit>> = OnceLock::new();
    AUDIT.get_or_init(|| {
        let mut state = Audit::default();
        if let Some(target) = std::env::var_os(ENV).filter(|v| !v.is_empty()) {
            if target == "-" {
                state.out = Some(Box::new(std::io::stderr()));
            } else if let Ok(file) = std::fs::File::create(&target) {
                state.out = Some(Box::new(file));
            }
        }
        Mutex::new(state)
    })
}

/// Whether the audit is on (`OPENFORCE_READ_AUDIT` is set to something).
pub fn enabled() -> bool {
    match STATE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => {
            let on = std::env::var_os(ENV).is_some_and(|v| !v.is_empty());
            STATE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        }
    }
}

/// The area of a name: its first path segment (`sound`, `texture`, `textures_hd`, `videos`…).
pub fn area_of(name: &str) -> &str {
    let name = name.trim_start_matches(['/', '\\']);
    name.split(['/', '\\']).next().unwrap_or("")
}

/// Record one lookup: `layer` is the source that answered it (`None` = a miss).
pub fn record(caller: &str, name: &str, layer: Option<&str>) {
    if !enabled() {
        return;
    }
    let lowered = name.replace('\\', "/").to_ascii_lowercase();
    let hit = layer.is_some();
    let answer = layer.unwrap_or("");
    let Ok(mut state) = audit().lock() else {
        return;
    };
    if state.seen.len() >= MAX_DISTINCT {
        return;
    }
    let key = (
        u8::from(hit),
        format!("{caller}\t{lowered}"),
        answer.to_string(),
    );
    if !state.seen.insert(key) {
        return;
    }
    let area = area_of(&lowered).to_string();
    let entry = state.areas.entry(format!("{caller}:{area}")).or_default();
    if hit {
        entry.0 += 1;
        *state.layers.entry(answer.to_string()).or_default() += 1;
    } else {
        entry.1 += 1;
        state.misses.push((caller.to_string(), lowered.clone()));
    }
    let line = if hit {
        format!("HIT\t{caller}\t{lowered}\t{answer}\n")
    } else {
        format!("MISS\t{caller}\t{lowered}\n")
    };
    if let Some(out) = state.out.as_mut() {
        let _ = out.write_all(line.as_bytes());
        let _ = out.flush();
    }
}

/// A lookup that found `name` in `layer`.
pub fn hit(caller: &str, name: &str, layer: &str) {
    record(caller, name, Some(layer));
}

/// A lookup that found nothing.
pub fn miss(caller: &str, name: &str) {
    record(caller, name, None);
}

/// What the audit counted so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Distinct `(caller, name)` lookups that were answered.
    pub hits: u64,
    /// Distinct `(caller, name)` lookups that were not.
    pub misses: u64,
    /// `caller:area` -> `(hits, misses)`.
    pub areas: BTreeMap<String, (u64, u64)>,
    /// The first misses, `caller name`, at most `limit`.
    pub first_misses: Vec<String>,
    /// How many names each layer answered.
    pub layers: BTreeMap<String, u64>,
}

/// The counts so far (an empty snapshot when the audit is off).
pub fn snapshot(limit: usize) -> Snapshot {
    if !enabled() {
        return Snapshot::default();
    }
    let Ok(state) = audit().lock() else {
        return Snapshot::default();
    };
    let (hits, misses) = state
        .areas
        .values()
        .fold((0, 0), |(h, m), (ah, am)| (h + ah, m + am));
    Snapshot {
        hits,
        misses,
        areas: state.areas.clone(),
        first_misses: state
            .misses
            .iter()
            .take(limit)
            .map(|(c, n)| format!("{c} {n}"))
            .collect(),
        layers: state.layers.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_area_is_the_first_segment() {
        assert_eq!(area_of("sound/speech/a.mp3"), "sound");
        assert_eq!(area_of("\\textures_hd\\x.ktx2"), "textures_hd");
        assert_eq!(area_of("loose.txt"), "loose.txt");
    }

    #[test]
    fn off_without_the_switch_records_nothing() {
        // The test environment does not set the switch.
        if std::env::var_os(ENV).is_none() {
            record("t", "sound/x.wav", None);
            assert_eq!(snapshot(4), Snapshot::default());
        }
    }
}

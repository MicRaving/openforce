// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the script pump's milliseconds go (ours, PERF-01-69): `OPENFORCE_PUMP_PROFILE=1` makes
//! every `lap` add the time since the previous one to a named slot and `report` print the mean
//! per pump every 300 pumps. Off, a lap is one relaxed flag read.

use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::Instant;

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OPENFORCE_PUMP_PROFILE").is_some_and(|v| v != "0"))
}

struct Laps {
    last: Instant,
    slots: Vec<(&'static str, f64, f64)>,
    pumps: u32,
}

thread_local! {
    static LAPS: RefCell<Option<Laps>> = const { RefCell::new(None) };
}

thread_local! {
    static KEYED: RefCell<std::collections::BTreeMap<String, (u64, f64)>> =
        const { RefCell::new(std::collections::BTreeMap::new()) };
}

/// Whether profiling is on (callers skip building keys when it is not).
pub(crate) fn enabled() -> bool {
    on()
}

/// Add `ms` to the entry `key` (a machine, a condition class).
pub(crate) fn keyed(key: String, ms: f64) {
    KEYED.with(|k| {
        let mut k = k.borrow_mut();
        let e = k.entry(key).or_insert((0, 0.0));
        e.0 += 1;
        e.1 += ms;
    });
}

fn print_keyed(pumps: u32) {
    KEYED.with(|k| {
        let mut k = k.borrow_mut();
        let mut v: Vec<_> = k.iter().map(|(n, (c, ms))| (n.clone(), *c, *ms)).collect();
        v.sort_by(|a, b| b.2.total_cmp(&a.2));
        let line: Vec<String> = v
            .iter()
            .take(26)
            .map(|(n, c, ms)| {
                format!(
                    "{n} {:.3}ms/pump x{}",
                    ms / f64::from(pumps),
                    c / u64::from(pumps).max(1)
                )
            })
            .collect();
        eprintln!("pump profile top: {}", line.join(" | "));
        k.clear();
    });
}

/// Start a pump's timing.
pub(crate) fn begin() {
    if !on() {
        return;
    }
    LAPS.with(|l| {
        let mut l = l.borrow_mut();
        let laps = l.get_or_insert_with(|| Laps {
            last: Instant::now(), // determinism: allow profiling clock (OPENFORCE_PUMP_PROFILE), read by no sim code
            slots: Vec::new(),
            pumps: 0,
        });
        laps.last = Instant::now(); // determinism: allow profiling clock (OPENFORCE_PUMP_PROFILE), read by no sim code
    });
}

/// Add the time since the previous lap to `name`.
pub(crate) fn lap(name: &'static str) {
    if !on() {
        return;
    }
    LAPS.with(|l| {
        if let Some(laps) = l.borrow_mut().as_mut() {
            let now = Instant::now(); // determinism: allow profiling clock (OPENFORCE_PUMP_PROFILE), read by no sim code
            let ms = now.duration_since(laps.last).as_secs_f64() * 1000.0;
            laps.last = now;
            match laps.slots.iter_mut().find(|s| s.0 == name) {
                Some(s) => {
                    s.1 += ms;
                    s.2 = s.2.max(ms);
                }
                None => laps.slots.push((name, ms, ms)),
            }
        }
    });
}

/// End a pump: every 300 pumps print the mean and the worst of each slot.
pub(crate) fn end() {
    if !on() {
        return;
    }
    LAPS.with(|l| {
        if let Some(laps) = l.borrow_mut().as_mut() {
            laps.pumps += 1;
            if laps.pumps >= 300 {
                let mut line = format!("pump profile ({} pumps, mean/max ms):", laps.pumps);
                for (name, sum, max) in &laps.slots {
                    line.push_str(&format!(
                        " {name} {:.3}/{:.2},",
                        sum / f64::from(laps.pumps),
                        max
                    ));
                }
                eprintln!("{line}");
                print_keyed(laps.pumps);
                laps.slots.clear();
                laps.pumps = 0;
            }
        }
    });
}

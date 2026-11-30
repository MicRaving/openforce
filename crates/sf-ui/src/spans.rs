// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in span timing for the paint code (`OPENFORCE_PAINT_SPANS=1`, perf-hud-r61): a named group
//! of laps, summed over calls and printed as means every 100 calls. Off, it reads one flag.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

type Sums = HashMap<&'static str, (Vec<f64>, u32)>;

thread_local! {
    static SUMS: RefCell<Sums> = RefCell::new(HashMap::new());
}

/// Whether span timing is on (read once).
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OPENFORCE_PAINT_SPANS").is_some())
}

/// One call's laps of the group `label`.
pub struct Spans {
    label: &'static str,
    names: &'static [&'static str],
    at: Option<Instant>,
    ms: Vec<f64>,
    once: bool,
}

impl Spans {
    /// Start a call of the group `label` whose laps are `names`, in order.
    pub fn new(label: &'static str, names: &'static [&'static str]) -> Self {
        Self {
            label,
            names,
            at: on().then(Instant::now),
            ms: vec![0.0; names.len()],
            once: false,
        }
    }

    /// Print this call's laps on their own when it ends (a call that is rare and large).
    pub fn once(&mut self) {
        self.once = true;
    }

    /// Close lap `slot` (the time since the previous lap).
    pub fn lap(&mut self, slot: usize) {
        if let Some(at) = self.at {
            let now = Instant::now();
            if let Some(v) = self.ms.get_mut(slot) {
                *v += (now - at).as_secs_f64() * 1000.0;
            }
            self.at = Some(now);
        }
    }
}

impl Drop for Spans {
    fn drop(&mut self) {
        if self.at.is_none() {
            return;
        }
        if self.once {
            let mut line = format!("spans {} (one call):", self.label);
            for (name, ms) in self.names.iter().zip(&self.ms) {
                line.push_str(&format!(" {name} {ms:.2}"));
            }
            eprintln!("{line} ms");
            return;
        }
        SUMS.with(|s| {
            let mut s = s.borrow_mut();
            let entry = s
                .entry(self.label)
                .or_insert_with(|| (vec![0.0; self.names.len()], 0));
            for (a, b) in entry.0.iter_mut().zip(&self.ms) {
                *a += b;
            }
            entry.1 += 1;
            if entry.1 >= 100 {
                let n = f64::from(entry.1);
                let mut line = format!("spans {} (mean of {} calls):", self.label, entry.1);
                for (name, total) in self.names.iter().zip(&entry.0) {
                    line.push_str(&format!(" {name} {:.2}", total / n));
                }
                eprintln!("{line} ms");
                *entry = (vec![0.0; self.names.len()], 0);
            }
        });
    }
}

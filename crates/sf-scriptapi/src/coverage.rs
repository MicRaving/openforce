// SPDX-License-Identifier: GPL-3.0-or-later
//! What the host bound, what it only recorded, and what it refused.
//!
//! Every name a script reaches through the host lands in exactly one of three buckets
//! (`docs/PLAN.md` B.5): *bound* (a real binding ran), *recorded no-op* (the name is in the engine's
//! surface tables, the call was counted and did nothing) and *unbound* (a name the host does not
//! carry, or a method of a bound class it has no binding for: the call raised a Lua error).

use std::collections::BTreeMap;

/// Call counts by name.
#[derive(Clone, Debug, Default)]
pub struct Coverage {
    pub bound: BTreeMap<String, u64>,
    pub noop: BTreeMap<String, u64>,
    pub unbound: BTreeMap<String, u64>,
    /// Condition or action classes the pump met and could not evaluate or apply.
    pub unevaluated: BTreeMap<String, u64>,
    /// When set, [`Coverage::fired`] counts every condition the pump evaluated and every action a
    /// fired transition applied, by class (SCRIPT-02-36's runtime view). Off by default: a run
    /// that does not ask for it pays one branch per node.
    pub track_classes: bool,
    /// Class -> times the pump evaluated or applied it while `track_classes` was set.
    pub fired: BTreeMap<String, u64>,
    /// The tick the host is on (0 while the scripts load).
    pub tick: u64,
    /// The first tick a recorded no-op, unbound or unevaluated name was hit.
    pub first_tick: BTreeMap<String, u64>,
}

/// One script API call the host does not carry out: its bucket, name, count and first tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap {
    pub bucket: &'static str,
    pub name: String,
    pub count: u64,
    pub first_tick: u64,
}

impl Coverage {
    pub fn hit_bound(&mut self, name: &str) {
        *self.bound.entry(name.to_string()).or_insert(0) += 1;
    }

    pub fn hit_noop(&mut self, name: &str) {
        *self.noop.entry(name.to_string()).or_insert(0) += 1;
        self.first(name);
    }

    pub fn hit_unbound(&mut self, name: &str) {
        *self.unbound.entry(name.to_string()).or_insert(0) += 1;
        self.first(name);
    }

    pub fn hit_unevaluated(&mut self, name: &str) {
        *self.unevaluated.entry(name.to_string()).or_insert(0) += 1;
        self.first(name);
    }

    /// Count a class the pump evaluated or applied (only while [`Coverage::track_classes`]).
    pub fn hit_fired(&mut self, class: &str) {
        *self.fired.entry(class.to_string()).or_insert(0) += 1;
    }

    fn first(&mut self, name: &str) {
        let tick = self.tick;
        self.first_tick.entry(name.to_string()).or_insert(tick);
    }

    /// Every call the host recorded without doing it, refused, or could not evaluate, with its
    /// count and first tick (tick 0 = while the scripts loaded), most frequent first.
    pub fn gaps(&self) -> Vec<Gap> {
        let mut out = Vec::new();
        for (bucket, map) in [
            ("recorded no-op", &self.noop),
            ("unbound", &self.unbound),
            ("unevaluated", &self.unevaluated),
        ] {
            for (name, count) in map {
                out.push(Gap {
                    bucket,
                    name: name.clone(),
                    count: *count,
                    first_tick: self.first_tick.get(name).copied().unwrap_or(0),
                });
            }
        }
        out.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name)));
        out
    }

    /// Distinct names per bucket: (bound, recorded no-op, unbound).
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.bound.len(), self.noop.len(), self.unbound.len())
    }

    /// A readable report, one line per name with its call count.
    pub fn report(&self) -> String {
        let mut out = String::new();
        let (b, n, u) = self.counts();
        out.push_str(&format!(
            "coverage: {b} bound, {n} recorded no-op, {u} unbound names hit\n"
        ));
        for (title, map) in [
            ("bound", &self.bound),
            ("recorded no-op", &self.noop),
            ("unbound", &self.unbound),
            ("unevaluated by the pump", &self.unevaluated),
        ] {
            out.push_str(&format!("-- {title} ({})\n", map.len()));
            for (name, hits) in map {
                out.push_str(&format!("   {name} x{hits}\n"));
            }
        }
        out
    }
}

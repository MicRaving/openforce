// SPDX-License-Identifier: GPL-3.0-or-later
//! The warm runner's schedule: which scenarios share one warm game process, and how a crash, a
//! hang or a timeout is cut out of the batch without taking the rest down.
//!
//! A warm process boots once, loads a map once and plays its share of the list one scenario after
//! another, resetting the world before each. The rule that a scenario can only be warm is the
//! **run's own list**: the warm process starts its world through the same step path a cold run
//! does, and a scenario whose first steps replace the world (a `set map`, a `load`, a fixture, the
//! menu) is not warm whatever its share says. [`WarmBatch`] keeps the cuts and the restart:
//!
//! - a scenario that crashes its process takes the rest of that share with it, so the batch
//!   reports every scenario that had not started yet as `unplayed`, and the caller plays those in
//!   a fresh warm process (after one crash that process is retired, not reused);
//! - a scenario that hangs (the wall-clock limit) or fails a step is reported alone; the process
//!   is reset before the next scenario, and if the reset itself fails the remaining share moves
//!   to a fresh process.
//!
//! Nothing here opens a window: it decides, the runner plays.

use std::collections::VecDeque;

/// One scenario of a batch: the name, and whether it may share the warm process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub name: String,
    /// `false`: the scenario cannot share a world (it starts its own map, loads a save, needs a
    /// fixture or the menu) and keeps its own process.
    pub warm: bool,
}

impl Planned {
    pub fn new(name: impl Into<String>, warm: bool) -> Self {
        Self {
            name: name.into(),
            warm,
        }
    }
}

/// How a scenario of a batch ended, as the batch's runner reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// It ran and its own verdict stands.
    Played,
    /// Its process died (a crash, a lost device): the scenarios after it in the share never ran.
    Crashed,
    /// It did not end within its limit; the process was stopped.
    Hung,
    /// The warm process was already gone when its turn came.
    NotStarted,
}

/// What the batch did, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The scenarios the batch started, with how each ended.
    pub played: Vec<(String, Step)>,
    /// The scenarios whose turn never came (a crash cut the share short): the caller plays these
    /// again in a fresh process.
    pub left: Vec<String>,
    /// How many warm processes the batch needed (one, plus one per restart).
    pub processes: usize,
}

/// One warm process's share: the scenario whose turn it is.
#[derive(Clone, Debug, Default)]
pub struct WarmBatch {
    queue: VecDeque<Planned>,
    report: Report,
    /// The process was lost: nothing more may start in it.
    dead: bool,
    /// The process failed its reset between two scenarios: nothing more may start in it.
    unusable: bool,
}

impl WarmBatch {
    /// A batch of the scenarios one warm process plays, in order.
    pub fn new(share: impl IntoIterator<Item = Planned>) -> Self {
        Self {
            queue: share.into_iter().collect(),
            report: Report {
                processes: 1,
                ..Report::default()
            },
            dead: false,
            unusable: false,
        }
    }

    /// The scenario to play next, if this process may still play one.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<String> {
        if self.dead || self.unusable {
            // Everything still queued never ran; the caller hands it to a fresh process.
            self.report
                .left
                .extend(self.queue.drain(..).map(|p| p.name));
            return None;
        }
        let head = self.queue.pop_front()?;
        Some(head.name)
    }

    /// The scenario `name` ended as `step`.
    ///
    /// A crash (or a hang, whose process is stopped) is reported for the scenario that was
    /// running, and everything queued takes its turn in a fresh process: the crash is not the
    /// next scenario's fault, so the runner restarts and carries on. A failure of the scenario's
    /// own steps (`Played` with a failing verdict) needs nothing: the process is reset by the
    /// caller and the next scenario goes on in it.
    pub fn finished(&mut self, name: &str, step: Step) {
        self.report.played.push((name.to_string(), step));
        match step {
            Step::Crashed | Step::Hung | Step::NotStarted => {
                self.dead = true;
                self.report
                    .left
                    .extend(self.queue.drain(..).map(|p| p.name));
            }
            Step::Played => {}
        }
    }

    /// The caller could not reset the world between two scenarios: the rest of the share moves
    /// to a fresh process.
    pub fn reset_failed(&mut self, why: &str) {
        let _ = why;
        self.unusable = true;
        self.report
            .left
            .extend(self.queue.drain(..).map(|p| p.name));
    }

    /// The batch is over.
    pub fn report(&self) -> Report {
        let mut report = self.report.clone();
        if !self.queue.is_empty()
            && !report
                .left
                .iter()
                .any(|n| Some(n) == self.queue.front().map(|p| &p.name))
        {
            report
                .left
                .extend(self.queue.iter().map(|p| p.name.clone()));
        }
        report
    }
}

/// Split the list into shares for `slots` warm processes, so every scenario is in exactly one
/// share. A scenario that cannot be warm keeps its own entry in the shares too (its share plays
/// it alone, in its own process: [`Plan::cold_share`]); the split only balances the warm ones.
///
/// The shares keep the list's order: slot `k` gets every `slots`-th scenario from `k` on. The
/// scenarios run at the same time, so an order per share is what the run's own report keeps.
pub fn shares(list: &[Planned], slots: usize) -> Vec<Vec<Planned>> {
    let slots = slots.max(1);
    let mut out: Vec<Vec<Planned>> = vec![Vec::new(); slots];
    for (i, p) in list.iter().enumerate() {
        if let Some(share) = out.get_mut(i % slots) {
            share.push(p.clone());
        }
    }
    out.retain(|s| !s.is_empty());
    out
}

/// One share's cut into warm processes: a warm scenario joins the running warm batch, a cold one
/// is a batch of its own (it starts its own world, so it cannot follow another one).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// The warm batches, in order, each a list of scenario names played in one process.
    pub batches: Vec<Vec<String>>,
    /// The scenarios each batch holds may be warm.
    pub warm: Vec<bool>,
}

impl Plan {
    /// The plan of one share.
    pub fn of(share: &[Planned]) -> Self {
        let mut plan = Plan::default();
        let mut current: Option<Vec<String>> = None;
        for p in share {
            if p.warm {
                current.get_or_insert_with(Vec::new).push(p.name.clone());
            } else {
                if let Some(done) = current.take() {
                    plan.batches.push(done);
                    plan.warm.push(true);
                }
                plan.batches.push(vec![p.name.clone()]);
                plan.warm.push(false);
            }
        }
        if let Some(done) = current {
            plan.batches.push(done);
            plan.warm.push(true);
        }
        plan
    }

    /// How many processes the plan needs.
    pub fn processes(&self) -> usize {
        self.batches.len()
    }

    /// Every scenario of the plan, in order.
    pub fn names(&self) -> Vec<String> {
        self.batches.iter().flatten().cloned().collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The first scenario of a share, as a string (no indexing: the lints).
    fn first(share: &[Planned]) -> &str {
        share.first().map_or("", |p| p.name.as_str())
    }

    fn warm(names: &[&str]) -> Vec<Planned> {
        names.iter().map(|n| Planned::new(*n, true)).collect()
    }

    /// Four slots take every fourth scenario, in the list's order, and nothing is lost or
    /// played twice.
    #[test]
    fn a_share_is_every_slot_th_scenario_and_the_union_is_the_list() {
        let list: Vec<Planned> = (0..10)
            .map(|i| Planned::new(format!("s{i}"), true))
            .collect();
        let shares = shares(&list, 4);
        assert_eq!(shares.len(), 4);
        assert_eq!(
            shares.iter().map(Vec::len).collect::<Vec<_>>(),
            [3, 3, 2, 2]
        );
        let mut all: Vec<String> = shares.iter().flatten().map(|p| p.name.clone()).collect();
        all.sort();
        let mut want: Vec<String> = list.iter().map(|p| p.name.clone()).collect();
        want.sort();
        assert_eq!(all, want);
        let heads: Vec<&str> = shares.iter().map(|s| first(s)).take(2).collect();
        assert_eq!(heads, ["s0", "s1"]);
    }

    /// Fewer scenarios than slots: only the non-empty shares exist.
    #[test]
    fn empty_shares_are_dropped() {
        let shares = shares(&warm(&["a", "b"]), 4);
        assert_eq!(shares.len(), 2);
        let heads: Vec<&str> = shares.iter().map(|s| first(s)).collect();
        assert_eq!(heads, ["a", "b"]);
    }

    /// A warm run plays its share in one batch; a cold scenario splits the share into batches
    /// and is played alone, in its own process.
    #[test]
    fn a_cold_scenario_splits_the_share_and_plays_alone() {
        let share = vec![
            Planned::new("a", true),
            Planned::new("b", true),
            Planned::new("c", false),
            Planned::new("d", true),
        ];
        let plan = Plan::of(&share);
        assert_eq!(
            plan.batches,
            vec![
                vec!["a".to_string(), "b".to_string()],
                vec!["c".to_string()],
                vec!["d".to_string()],
            ]
        );
        assert_eq!(plan.warm, [true, false, true]);
        assert_eq!(plan.processes(), 3);
        assert_eq!(plan.names(), ["a", "b", "c", "d"]);
    }

    /// A share of cold scenarios only: one process each, in order.
    #[test]
    fn cold_scenarios_are_one_process_each() {
        let share = vec![Planned::new("a", false), Planned::new("b", false)];
        let plan = Plan::of(&share);
        assert_eq!(plan.processes(), 2);
        assert_eq!(plan.warm, [false, false]);
    }

    /// The happy path: every scenario of the share plays in the one process.
    #[test]
    fn a_batch_plays_its_whole_share_in_one_process() {
        let mut batch = WarmBatch::new(warm(&["a", "b", "c"]));
        for name in ["a", "b", "c"] {
            assert_eq!(batch.next().as_deref(), Some(name));
            batch.finished(name, Step::Played);
        }
        assert_eq!(batch.next(), None);
        let report = batch.report();
        assert_eq!(report.left, Vec::<String>::new());
        assert_eq!(report.processes, 1);
        assert_eq!(
            report.played,
            vec![
                ("a".to_string(), Step::Played),
                ("b".to_string(), Step::Played),
                ("c".to_string(), Step::Played),
            ]
        );
    }

    /// A crash: the scenario is reported, the rest of the share is handed back for a fresh
    /// process, and nothing else is started in the dead one.
    #[test]
    fn a_crash_hands_the_rest_of_the_share_back() {
        let mut batch = WarmBatch::new(warm(&["a", "b", "c"]));
        assert_eq!(batch.next().as_deref(), Some("a"));
        batch.finished("a", Step::Played);
        assert_eq!(batch.next().as_deref(), Some("b"));
        batch.finished("b", Step::Crashed);
        assert_eq!(batch.next(), None);
        let report = batch.report();
        assert_eq!(report.left, ["c"]);
        assert_eq!(
            report.played.last(),
            Some(&("b".to_string(), Step::Crashed))
        );
        // The follower starts from what the dead process never played.
        let mut next = WarmBatch::new(warm(&["c"]));
        assert_eq!(next.next().as_deref(), Some("c"));
        next.finished("c", Step::Played);
        assert_eq!(next.report().left, Vec::<String>::new());
    }

    /// A hang is the same cut: the process is stopped, its scenarios move on.
    #[test]
    fn a_hang_hands_the_rest_of_the_share_back() {
        let mut batch = WarmBatch::new(warm(&["a", "b"]));
        assert_eq!(batch.next().as_deref(), Some("a"));
        batch.finished("a", Step::Hung);
        assert_eq!(batch.next(), None);
        assert_eq!(batch.report().left, ["b"]);
    }

    /// A failed reset (the world did not come back to the loaded state) sends the rest of the
    /// share to a fresh process, while the scenarios already played keep their verdicts.
    #[test]
    fn a_failed_reset_hands_the_rest_of_the_share_back() {
        let mut batch = WarmBatch::new(warm(&["a", "b", "c"]));
        assert_eq!(batch.next().as_deref(), Some("a"));
        batch.finished("a", Step::Played);
        batch.reset_failed("the snapshot did not restore");
        assert_eq!(batch.next(), None);
        let report = batch.report();
        assert_eq!(report.played, [("a".to_string(), Step::Played)]);
        assert_eq!(report.left, ["b", "c"]);
    }

    /// A batch that is dropped before its turn (the runner ends early) still reports what never
    /// ran, so no scenario is silently skipped.
    #[test]
    fn unplayed_scenarios_are_reported_when_the_report_is_asked_for() {
        let mut batch = WarmBatch::new(warm(&["a", "b"]));
        assert_eq!(batch.next().as_deref(), Some("a"));
        batch.finished("a", Step::Played);
        assert_eq!(batch.report().left, ["b"]);
    }
}

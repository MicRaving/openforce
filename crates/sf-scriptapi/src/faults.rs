// SPDX-License-Identifier: GPL-3.0-or-later
//! What the console says when a Lua call fails (owner item, round 70).
//!
//! The engine reports a failed script load as one line per NPC — "Script Error, please report to
//! content-script --> GDS: Error executing script for NPC %i, Error Code %i." (0x008D0750,
//! SCRIPT-01-04) — which says *that* something failed but not where. The owner asks for the
//! context instead: the script file and line, a few traceback frames, the function or event that
//! was being run (the map, the NPC/state machine, the event id) and the error text.
//!
//! Everything here writes only to the host's log (`Shared::log`) and to the console feed
//! (`ScriptApi::take_faults`): no value the scripts can read, no RNG, no ordering. Two identical
//! failures at the same `file:line` are reported once and then counted, so a failure inside a
//! per-tick event does not flood the console.

use std::collections::{BTreeMap, BTreeSet};

use sf_lua::LuaError;

/// The most traceback frames a message shows: the failing function, its caller, and enough to
/// recognize the script's shape.
pub const TRACEBACK_FRAMES: usize = 4;

/// How many ticks of game time pass between two summaries of the same failure (10 ticks = one
/// second; five seconds is long enough to be read and short enough to notice a live failure).
pub const REPEAT_WINDOW_TICKS: u64 = 50;

/// How many messages the console feed keeps while nobody takes them: a host that never drains
/// (a tool, a saved run) must not grow without bound. The oldest go first.
pub const FEED_LIMIT: usize = 256;

/// How many distinct `file:line` places the report tracks. Beyond it a failure is only counted:
/// an error whose text embeds a value must not turn a map into one entry per occurrence.
pub const MAX_PLACES: usize = 512;

/// One failed Lua call, in the shape the console prints it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    /// The script file the failure is attributed to, as the paks spell it; empty when the error
    /// names none (a refused load of a file that does not exist).
    pub file: String,
    /// The line in `file`; 0 when the error carries none.
    pub line: u32,
    /// What was being run: `the state machine of NPC 2494 (platform 7)`, `Events figure.death
    /// (subject 900, tick 41)`, `PostScriptLoad`.
    pub what: String,
    /// The error text as the machine spells it.
    pub error: String,
    /// The innermost frames, innermost first, as text.
    pub frames: Vec<String>,
    /// The host function whose call raised, when one did (`CGdsTransition.AddCondition`).
    pub called: Option<String>,
}

impl Fault {
    /// The fault a failed call is, with `what` naming the run it happened in.
    pub fn of(what: &str, e: &LuaError) -> Fault {
        let (file, line) = e.location().unwrap_or_default();
        Fault {
            file,
            line,
            what: what.to_string(),
            error: e.message.clone(),
            frames: e
                .frames
                .iter()
                .take(TRACEBACK_FRAMES)
                .map(sf_lua::Frame::describe)
                .collect(),
            called: e.called.clone(),
        }
    }

    /// The location as `file:line`, or `unlocated` for an error the machine gave no place to.
    pub fn at(&self) -> String {
        if self.file.is_empty() {
            if self.line == 0 {
                "unlocated".to_string()
            } else {
                format!("line {}", self.line)
            }
        } else if self.line == 0 {
            self.file.clone()
        } else {
            format!("{}:{}", self.file, self.line)
        }
    }

    /// The one console message: a headline with the place and the error text, then the context
    /// and the traceback. A single message, so a reader (or the log) keeps it together.
    pub fn message(&self) -> String {
        let mut out = format!("lua error: {}: {}", self.at(), self.error);
        if let Some(called) = &self.called {
            out.push_str(&format!("\n  in host call `{called}'"));
        }
        out.push_str(&format!("\n  while running {}", self.what));
        if !self.frames.is_empty() {
            out.push_str("\n  traceback: ");
            out.push_str(&self.frames.join(" <- "));
        }
        out
    }
}

/// One message for the console: a first occurrence (the whole block) or a summary of repeats.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    /// A summary of repeated failures, not a first occurrence: the HUD shows only first
    /// occurrences, so a persistent failure does not keep overwriting the player's notice.
    pub repeat: bool,
}

impl Message {
    fn first(text: String) -> Message {
        Message {
            text,
            repeat: false,
        }
    }

    fn summary(text: String) -> Message {
        Message { text, repeat: true }
    }
}

/// The per-`file:line` count of one failure.
#[derive(Clone, Debug, Default)]
struct Count {
    /// How many times it happened.
    seen: u64,
    /// How many of those were already shown (one full message, then summaries).
    shown: u64,
    /// The newest error text seen there, for the summary line.
    text: String,
}

/// The console's report of failed Lua calls: rate-limits identical repeats and keeps the feed the
/// app drains.
///
/// A failure is identified by its **place** (`file:line`), not by its text: an error that embeds
/// a value ("figure 1234") would otherwise be a new key on every occurrence and would neither be
/// rate-limited nor stop the map from growing (scripts-r70 review). The distinct places are
/// capped at [`MAX_PLACES`]; failures beyond it are only counted.
#[derive(Debug, Default)]
pub struct Faults {
    counts: BTreeMap<(String, u32), Count>,
    /// Places whose count grew since the last summary.
    grown: BTreeSet<(String, u32)>,
    /// The headline of each place, for a summary.
    lines: BTreeMap<(String, u32), String>,
    /// Failures at places beyond [`MAX_PLACES`], counted but never shown.
    overflow: u64,
    /// The messages the console has not taken yet.
    feed: Vec<Message>,
    /// The tick the next summary may be written on.
    next_summary: u64,
}

impl Faults {
    /// Take in one failed call. `Some(message)` is the message to show; `None` means a failure at
    /// the same place was shown before and is only counted until [`Faults::flush`].
    pub fn report(&mut self, fault: Fault) -> Option<Message> {
        let key = (fault.file.clone(), fault.line);
        let place = fault.at();
        if !self.counts.contains_key(&key) && self.counts.len() >= MAX_PLACES {
            // A map cannot be allowed to grow one entry per distinct failure. The count is kept,
            // the message is not: one summary line at the next flush says how many.
            self.overflow = self.overflow.saturating_add(1);
            return None;
        }
        let entry = self.counts.entry(key.clone()).or_default();
        entry.seen += 1;
        entry.text.clone_from(&fault.error);
        if entry.shown == 0 {
            entry.shown = entry.seen;
            let message = fault.message();
            self.push_feed(Message::first(message.clone()));
            self.lines
                .insert(key, format!("lua error: {place}: {}", fault.error));
            return Some(Message::first(message));
        }
        self.lines
            .entry(key.clone())
            .or_insert_with(|| format!("lua error: {place}: {}", fault.error));
        self.grown.insert(key);
        None
    }

    /// The summaries of failures repeated since the last one: one line per place, with the count.
    /// `force` writes them now (the end of a load, a test); otherwise at most one summary per
    /// [`REPEAT_WINDOW_TICKS`] of game time, so a per-tick failure does not flood the console.
    pub fn flush(&mut self, now: u64, force: bool) -> Vec<Message> {
        let mut out: Vec<Message> = Vec::new();
        if self.overflow > 0 && (force || now >= self.next_summary) {
            out.push(Message::summary(format!(
                "lua error: {} further failures at places beyond the {MAX_PLACES} the console \
                 tracks (counted, not shown)",
                self.overflow
            )));
            self.overflow = 0;
        }
        if self.grown.is_empty() {
            for message in &out {
                self.push_feed(message.clone());
            }
            return out;
        }
        if !force && now < self.next_summary {
            return out;
        }
        self.next_summary = now.saturating_add(REPEAT_WINDOW_TICKS);
        for key in std::mem::take(&mut self.grown) {
            let Some(count) = self.counts.get_mut(&key) else {
                continue;
            };
            let repeats = count.seen.saturating_sub(count.shown);
            if repeats == 0 {
                continue;
            }
            count.shown = count.seen;
            let line = self
                .lines
                .get(&key)
                .cloned()
                .unwrap_or_else(|| "lua error".to_string());
            out.push(Message::summary(format!(
                "{line} ({repeats} more times, {} in all)",
                count.seen
            )));
        }
        for message in &out {
            self.push_feed(message.clone());
        }
        out
    }

    /// Add one message to the console feed, dropping the oldest while it is at [`FEED_LIMIT`].
    fn push_feed(&mut self, message: Message) {
        if self.feed.len() >= FEED_LIMIT {
            self.feed.remove(0);
        }
        self.feed.push(message);
    }

    /// Everything shown so far and not yet taken, oldest first.
    pub fn take(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.feed)
    }

    /// How many times a place has failed (a test and the report's aid).
    pub fn seen_at(&self, file: &str, line: u32) -> u64 {
        self.counts
            .iter()
            .filter(|((f, l), _)| f == file && *l == line)
            .map(|(_, c)| c.seen)
            .sum()
    }

    /// How many distinct places the report is tracking (never more than [`MAX_PLACES`]).
    pub fn places(&self) -> usize {
        self.counts.len()
    }
}

#[cfg(test)]
#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn fault(line: u32, text: &str) -> Fault {
        Fault {
            file: "script/p7/n2494.lua".to_string(),
            line,
            what: "the state machine of NPC 2494 (platform 7)".to_string(),
            error: text.to_string(),
            frames: vec!["OnDeath at script/p7/n2494.lua:112".to_string()],
            called: None,
        }
    }

    #[test]
    fn a_failure_shows_its_place_context_and_traceback_once() {
        let mut f = Faults::default();
        let first = f.report(fault(112, "attempt to index a nil value"));
        let message = first.expect("the first failure is shown");
        assert!(!message.repeat, "a first occurrence is not a summary");
        let text = &message.text;
        assert!(text.contains("script/p7/n2494.lua:112"), "{text}");
        assert!(text.contains("attempt to index a nil value"), "{text}");
        assert!(text.contains("NPC 2494"), "the context is named: {text}");
        assert!(text.contains("traceback: OnDeath"), "{text}");
        // The same failure again: counted, not shown.
        assert!(f
            .report(fault(112, "attempt to index a nil value"))
            .is_none());
        assert_eq!(f.seen_at("script/p7/n2494.lua", 112), 2);
    }

    #[test]
    fn repeats_are_summarised_with_a_count_and_then_at_most_once_a_window() {
        let mut f = Faults::default();
        let _ = f.report(fault(112, "boom"));
        for _ in 0..9 {
            let _ = f.report(fault(112, "boom"));
        }
        // The second failure may be summarised at once (the window starts open): one line,
        // never one per repeat.
        let summaries = f.flush(10, false);
        assert_eq!(summaries.len(), 1, "{summaries:?}");
        assert!(summaries[0].repeat, "a summary says so");
        let text = &summaries[0].text;
        assert!(
            text.contains("9 more times") && text.contains("10 in all"),
            "{text}"
        );
        // Inside the next window: counted, not written.
        let _ = f.report(fault(112, "boom"));
        assert!(f.flush(10 + REPEAT_WINDOW_TICKS - 1, false).is_empty());
        // At the window's edge the count is written once, whatever else happens.
        assert_eq!(f.flush(10 + REPEAT_WINDOW_TICKS, false).len(), 1);
        // Nothing new since: no line at all.
        assert!(f.flush(10 + REPEAT_WINDOW_TICKS + 1, false).is_empty());
    }

    #[test]
    fn a_forced_flush_writes_the_summary_now() {
        let mut f = Faults::default();
        let _ = f.report(fault(3, "boom"));
        let _ = f.report(fault(3, "boom"));
        let summaries = f.flush(0, true);
        assert_eq!(summaries.len(), 1);
        assert!(
            summaries[0].text.contains("1 more times"),
            "{}",
            summaries[0].text
        );
    }

    #[test]
    fn a_different_place_is_its_own_failure() {
        let mut f = Faults::default();
        assert!(f.report(fault(112, "boom")).is_some());
        assert!(f.report(fault(113, "boom")).is_some());
        // The same place with different words is the same place: counted, and the summary names
        // the newest text (an error that embeds a value must not make a key per occurrence).
        assert!(f.report(fault(112, "another error")).is_none());
        assert_eq!(f.seen_at("script/p7/n2494.lua", 112), 2);
    }

    #[test]
    fn the_report_tracks_a_capped_number_of_places() {
        let mut f = Faults::default();
        for line in 1..=(MAX_PLACES as u32 + 10) {
            let _ = f.report(fault(line, "boom"));
        }
        assert_eq!(f.places(), MAX_PLACES);
        // The overflow is counted and said once.
        let summaries = f.flush(0, true);
        assert!(
            summaries
                .iter()
                .any(|m| m.text.contains("10 further failures")),
            "{summaries:?}"
        );
        assert!(f.flush(0, true).is_empty(), "said once");
    }

    #[test]
    fn the_feed_holds_what_was_shown_and_takes_it_once() {
        let mut f = Faults::default();
        let _ = f.report(fault(112, "boom"));
        let _ = f.report(fault(112, "boom"));
        let _ = f.flush(REPEAT_WINDOW_TICKS, false);
        let feed = f.take();
        assert_eq!(feed.len(), 2, "the message and its summary: {feed:?}");
        assert!(!feed[0].repeat && feed[1].repeat, "one of each kind");
        assert!(f.take().is_empty());
    }

    #[test]
    fn the_feed_keeps_the_newest_when_nobody_takes_them() {
        let mut f = Faults::default();
        for line in 1..=(FEED_LIMIT as u32 + 10) {
            let _ = f.report(fault(line, "boom"));
        }
        assert_eq!(f.take().len(), FEED_LIMIT);
    }
}

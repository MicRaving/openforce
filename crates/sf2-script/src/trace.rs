// SPDX-License-Identifier: GPL-3.0-or-later
//! The reader of the GDS trace rig's log (`GdsTrace.log`, `SF2-SCRIPT-TRACEDIFF`).
//!
//! The rig appends one event per line, 14 tab-separated fields (`seq kind epoch beat map pid
//! machine from to transition name args extra reserved`), and restarts its `seq` on every map
//! load: an `open` line begins a *session*, one map's block. This module turns the file into
//! sessions holding the machines the game built (states, transitions with their conditions and
//! actions), the transitions that fired and the world snapshot the rig inlined.
//!
//! The reader never fails on input: a line with fewer than the six required fields is kept as a
//! [`TraceLog::malformed`] entry, a line of a kind this reader does not know is kept in its
//! session and counted, and a field that is not a number reads as absent. Text is decoded as
//! Latin-1 (every byte one char), the encoding `convert.py` uses.
//!
//! A hand-written log may leave out trailing fields or shift a short line left (the shipped
//! `sample.log` does for `machine` and `open`), so the value of a `key=value` field is looked up in
//! every field from the seventh on, not only in the thirteenth.

use std::collections::BTreeMap;

/// The fields a line must have to count as an event.
const REQUIRED_FIELDS: usize = 6;

/// One parsed line, every column as its own value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TraceLine {
    /// 1-based position in the file.
    pub line: usize,
    pub seq: Option<u64>,
    pub kind: String,
    pub epoch: Option<u64>,
    pub beat: Option<u64>,
    pub map: String,
    pub pid: Option<u32>,
    pub machine: String,
    pub from: String,
    pub to: String,
    /// The rig's transition id (`T000123`).
    pub id: String,
    pub name: String,
    pub args: String,
    /// The `key=value` pairs, in order.
    pub extra: Vec<(String, String)>,
}

impl TraceLine {
    /// The value of an `extra` key.
    pub fn extra(&self, key: &str) -> Option<&str> {
        self.extra
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn extra_number(&self, key: &str) -> Option<u64> {
        self.extra(key).and_then(|v| v.trim().parse().ok())
    }
}

/// Parse `key=value key=value` pairs. A token that does not start a pair continues the previous
/// value (a path with a space in it). `None` when the text does not start with a key.
fn parse_pairs(text: &str) -> Option<Vec<(String, String)>> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (i, token) in text.split(' ').enumerate() {
        match token.split_once('=') {
            Some((key, value)) if is_key(key) => pairs.push((key.to_string(), value.to_string())),
            _ => {
                if i == 0 {
                    return None;
                }
                if let Some((_, value)) = pairs.last_mut() {
                    value.push(' ');
                    value.push_str(token);
                }
            }
        }
    }
    (!pairs.is_empty()).then_some(pairs)
}

fn is_key(key: &str) -> bool {
    let mut chars = key.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Parse one line. `Err` carries the reason (too few fields, no seq/kind).
pub fn parse_line(raw: &str, line: usize) -> Result<TraceLine, String> {
    let fields: Vec<&str> = raw.split('\t').collect();
    if fields.len() < REQUIRED_FIELDS {
        return Err(format!(
            "line {line}: {} fields, want at least {REQUIRED_FIELDS}",
            fields.len()
        ));
    }
    let field = |i: usize| fields.get(i).copied().unwrap_or("").to_string();
    if field(0).trim().is_empty() || field(1).trim().is_empty() {
        return Err(format!("line {line}: no seq/kind column"));
    }
    let number = |i: usize| fields.get(i).and_then(|s| s.trim().parse::<u64>().ok());
    let mut extra: Vec<(String, String)> = Vec::new();
    // The documented place first; a shifted hand-written line carries its pairs further left.
    for i in (7..fields.len().max(13)).rev() {
        if let Some(pairs) = fields.get(i).and_then(|f| parse_pairs(f)) {
            extra = pairs;
            break;
        }
    }
    Ok(TraceLine {
        line,
        seq: number(0),
        kind: field(1).trim().to_string(),
        epoch: number(2),
        beat: number(3),
        map: field(4),
        pid: number(5).and_then(|v| u32::try_from(v).ok()),
        machine: field(6),
        from: field(7),
        to: field(8),
        id: field(9),
        name: field(10),
        args: field(11),
        extra,
    })
}

/// A script path as the trace spells it, normalised for comparison: one backslash separator,
/// lower case, no doubled separators.
pub fn normalise_path(path: &str) -> String {
    let mut s = path.trim().replace('/', "\\");
    while s.contains("\\\\") {
        s = s.replace("\\\\", "\\");
    }
    s.to_ascii_lowercase()
}

/// A condition or an action the rig recorded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TraceCall {
    /// The GDS script name (`QuestState`).
    pub script_name: String,
    /// The raw argument string (`CScriptConditionQuestState('424', 2, 0)`).
    pub args: String,
    /// The engine class named by the argument string, when it starts with `CScript`.
    pub class: String,
    /// Its position in the transition's list (`n=`).
    pub n: Option<u32>,
    pub negated: bool,
    pub interval: Option<u32>,
}

fn call_from(line: &TraceLine) -> TraceCall {
    let class = if line.args.starts_with("CScript") {
        line.args.split('(').next().unwrap_or("").trim().to_string()
    } else {
        String::new()
    };
    TraceCall {
        script_name: line.name.clone(),
        args: line.args.clone(),
        class,
        n: line.extra_number("n").and_then(|v| u32::try_from(v).ok()),
        negated: line.extra("negated").is_some_and(|v| v == "1"),
        interval: line
            .extra_number("interval")
            .and_then(|v| u32::try_from(v).ok()),
    }
}

/// One state a machine built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceState {
    pub name: String,
    pub index: Option<u32>,
}

/// One transition of a traced machine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TraceTransition {
    /// The rig's id, unique inside the map.
    pub rig_id: String,
    pub from: String,
    pub to: String,
    /// The event (`OnOneTimeEvent`).
    pub event: String,
    /// The event's own name when the script gave one.
    pub event_name: String,
    /// The `index=` the rig wrote: the event's number, **not** the position in the state.
    pub event_index: Option<u32>,
    pub conditions: Vec<TraceCall>,
    pub actions: Vec<TraceCall>,
    /// The `arm` line: how the firing hook was attached, and the condition count it saw.
    pub arm_mode: Option<String>,
    pub arm_conditions: Option<u32>,
    pub line: usize,
}

/// One machine the game built in a session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TraceMachine {
    /// The script tag that owns it (`N0`).
    pub tag: String,
    /// The script file, normalised.
    pub script_file: String,
    pub path: String,
    pub platform: String,
    pub pid: Option<u32>,
    /// `platform`, `figure`, `building`, `object`, ...
    pub kind: String,
    pub states: Vec<TraceState>,
    pub transitions: Vec<TraceTransition>,
    pub line: usize,
}

impl TraceMachine {
    /// The state names in the order the machine added them.
    pub fn state_names(&self) -> Vec<&str> {
        self.states.iter().map(|s| s.name.as_str()).collect()
    }
}

/// A transition that fired.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceFire {
    pub line: usize,
    pub beat: u64,
    pub epoch: Option<u64>,
    pub machine: String,
    pub from: String,
    pub to: String,
    pub rig_id: String,
    pub event: String,
    pub conditions: Option<u32>,
    /// The fire came from the rig's flag fallback, not the hook.
    pub flag: bool,
}

/// One engine variable line of a snapshot: `[0] name = 1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapVar {
    pub index: Option<i32>,
    pub name: String,
    pub value: i64,
}

/// One quest line of a snapshot: `[0] quest 424 state Unknown solved 0`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapQuest {
    pub index: Option<i32>,
    pub quest: String,
    pub state: String,
    pub solved: Option<i64>,
}

/// The dump the heartbeat inlined.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub ask_beat: Option<u64>,
    pub vars: Vec<SnapVar>,
    pub quests: Vec<SnapQuest>,
    /// Snapshot lines that match neither shape.
    pub other: Vec<String>,
    /// `lines=` of the `snap-done` line.
    pub done_lines: Option<u64>,
    pub done: bool,
}

/// A `error` event of the rig.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceError {
    pub line: usize,
    pub beat: u64,
    pub machine: String,
    pub name: String,
    pub args: String,
}

/// One map's block of the log: everything from an `open` line to the next.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    /// 1-based block number.
    pub block: usize,
    pub map: String,
    pub pid: Option<u32>,
    pub open_epoch: Option<u64>,
    pub machines: Vec<TraceMachine>,
    /// The rig's own machines (`GDS_TRACE_BEAT`, ...), not part of the game's build.
    pub rig_machines: Vec<String>,
    pub fires: Vec<TraceFire>,
    /// `(beat, epoch)` of every `tick` heartbeat.
    pub ticks: Vec<(u64, Option<u64>)>,
    pub snapshots: Vec<Snapshot>,
    pub probes: Vec<String>,
    pub errors: Vec<TraceError>,
    pub snap_misses: usize,
    /// Lines of a kind this reader does not know: `(line, kind)`.
    pub unknown: Vec<(usize, String)>,
    /// A `cond`/`action`/`arm` line whose transition id was never declared.
    pub orphans: usize,
    pub events: usize,
    pub first_epoch: Option<u64>,
    pub last_epoch: Option<u64>,
    pub last_beat: u64,
}

impl Session {
    /// The wall-clock length in seconds, when the log has epochs.
    pub fn duration_seconds(&self) -> Option<u64> {
        match (self.first_epoch, self.last_epoch) {
            (Some(a), Some(b)) if b >= a => Some(b - a),
            _ => None,
        }
    }

    /// The machine a line belongs to: the latest one built with that tag.
    fn machine_mut(&mut self, tag: &str) -> Option<&mut TraceMachine> {
        self.machines.iter_mut().rev().find(|m| m.tag == tag)
    }

    /// The transitions of every machine, flat.
    pub fn transitions(&self) -> impl Iterator<Item = (&TraceMachine, &TraceTransition)> {
        self.machines
            .iter()
            .flat_map(|m| m.transitions.iter().map(move |t| (m, t)))
    }

    fn transition_mut(&mut self, tag: &str, id: &str) -> Option<&mut TraceTransition> {
        self.machine_mut(tag)
            .and_then(|m| m.transitions.iter_mut().rev().find(|t| t.rig_id == id))
    }
}

/// The whole file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TraceLog {
    pub sessions: Vec<Session>,
    pub lines: usize,
    pub events: usize,
    /// Lines per kind, known and unknown.
    pub kinds: BTreeMap<String, usize>,
    /// Lines that are not events (too few fields, no seq/kind): the reason per line.
    pub malformed: Vec<String>,
    /// Events of a kind this reader does not know.
    pub unknown_lines: usize,
}

impl TraceLog {
    /// The session of a map (`P300` or `300`), the latest one when the map was loaded twice.
    pub fn session_for(&self, map: &str) -> Option<&Session> {
        let wanted = map.trim().to_ascii_lowercase();
        self.sessions.iter().rev().find(|s| {
            s.map.to_ascii_lowercase() == wanted
                || s.pid.is_some_and(|p| p.to_string() == wanted)
                || s.map.trim_start_matches(['P', 'p']) == wanted
        })
    }
}

/// Parse a whole log from its bytes. Never fails.
pub fn parse_log(bytes: &[u8]) -> TraceLog {
    let text: String = bytes.iter().map(|&b| b as char).collect();
    parse_text(&text)
}

/// Parse a log already decoded.
pub fn parse_text(text: &str) -> TraceLog {
    let mut log = TraceLog::default();
    let mut current: Option<Session> = None;
    for (i, raw) in text.split('\n').enumerate() {
        let n = i + 1;
        let raw = raw.trim_end_matches('\r');
        if raw.trim().is_empty() || raw.starts_with('#') {
            continue;
        }
        log.lines += 1;
        let line = match parse_line(raw, n) {
            Ok(line) => line,
            Err(reason) => {
                log.malformed.push(reason);
                continue;
            }
        };
        log.events += 1;
        *log.kinds.entry(line.kind.clone()).or_insert(0) += 1;
        if line.kind == "open" {
            if let Some(done) = current.take() {
                log.sessions.push(done);
            }
            let block = log.sessions.len() + 1;
            current = Some(Session {
                block,
                open_epoch: line.epoch,
                ..Session::default()
            });
        }
        let block = log.sessions.len() + 1;
        let session = current.get_or_insert_with(|| Session {
            block,
            ..Session::default()
        });
        if !apply(session, &line) {
            log.unknown_lines += 1;
        }
    }
    if let Some(done) = current.take() {
        log.sessions.push(done);
    }
    log
}

/// Fold one line into its session; `false` for a kind this reader does not know.
fn apply(s: &mut Session, line: &TraceLine) -> bool {
    s.events += 1;
    if s.map.is_empty() && !line.map.is_empty() {
        s.map = line.map.clone();
    }
    if s.pid.is_none() {
        s.pid = line.pid;
    }
    if let Some(epoch) = line.epoch.filter(|e| *e > 0) {
        s.first_epoch.get_or_insert(epoch);
        s.last_epoch = Some(s.last_epoch.map_or(epoch, |p| p.max(epoch)));
    }
    let beat = line.beat.unwrap_or(0);
    s.last_beat = s.last_beat.max(beat);
    match line.kind.as_str() {
        "open" | "boot" => {}
        "machine" => {
            if line.machine == "-" || line.machine.is_empty() {
                // The documented layout puts the rig machine's name in `name`; a shifted
                // hand-written line has it in `from` and prose in `name`.
                let name = [&line.name, &line.from, &line.to]
                    .into_iter()
                    .find(|f| !f.is_empty() && *f != "rig" && !f.contains(' '))
                    .cloned()
                    .unwrap_or_default();
                s.rig_machines.push(name);
            } else {
                s.machines.push(machine_from(line));
            }
        }
        "state" => {
            // The state name is in `from` (and again in `name`).
            let name = if line.from.is_empty() {
                line.name.clone()
            } else {
                line.from.clone()
            };
            if let Some(m) = s.machine_mut(&line.machine) {
                m.states.push(TraceState {
                    name,
                    index: line
                        .extra_number("index")
                        .and_then(|v| u32::try_from(v).ok()),
                });
            }
        }
        "transition" => {
            let t = TraceTransition {
                rig_id: line.id.clone(),
                from: line.from.clone(),
                to: line.to.clone(),
                event: line.name.clone(),
                event_name: line.args.clone(),
                event_index: line
                    .extra_number("index")
                    .and_then(|v| u32::try_from(v).ok()),
                line: line.line,
                ..TraceTransition::default()
            };
            match s.machine_mut(&line.machine) {
                Some(m) => m.transitions.push(t),
                None => s.orphans += 1,
            }
        }
        "cond" | "action" => {
            let call = call_from(line);
            let is_cond = line.kind == "cond";
            match s.transition_mut(&line.machine, &line.id) {
                Some(t) if is_cond => t.conditions.push(call),
                Some(t) => t.actions.push(call),
                None => s.orphans += 1,
            }
        }
        "arm" => {
            if !line.id.is_empty() {
                let mode = line.extra("mode").map(str::to_string);
                let ncond = line
                    .extra_number("ncond")
                    .and_then(|v| u32::try_from(v).ok());
                match s.transition_mut(&line.machine, &line.id) {
                    Some(t) => {
                        t.arm_mode = mode;
                        t.arm_conditions = ncond;
                    }
                    None => s.orphans += 1,
                }
            }
        }
        "fire" => s.fires.push(TraceFire {
            line: line.line,
            beat,
            epoch: line.epoch,
            machine: line.machine.clone(),
            from: line.from.clone(),
            to: line.to.clone(),
            rig_id: line.id.clone(),
            event: line.name.clone(),
            conditions: line
                .extra_number("ncond")
                .and_then(|v| u32::try_from(v).ok()),
            flag: line.extra("source").is_some_and(|v| v == "flag"),
        }),
        "tick" => s
            .ticks
            .push((line.extra_number("beat").unwrap_or(beat), line.epoch)),
        "probe" => {
            let verdict = [&line.args, &line.to]
                .into_iter()
                .find(|f| *f == "true" || *f == "false")
                .unwrap_or(&line.args);
            s.probes.push(verdict.clone());
        }
        "snap-ask" => s.snapshots.push(Snapshot {
            ask_beat: line.extra_number("beat").or(line.beat),
            ..Snapshot::default()
        }),
        "snap" => {
            if s.snapshots.last().is_none_or(|snap| snap.done) {
                s.snapshots.push(Snapshot::default());
            }
            // Documented: `name` is `vars`/`quests`, `args` the raw line. A shifted
            // hand-written line has them one field to the left.
            let what = [&line.name, &line.from]
                .into_iter()
                .find(|f| *f == "vars" || *f == "quests")
                .cloned()
                .unwrap_or_default();
            let text = [&line.args, &line.to, &line.name]
                .into_iter()
                .find(|f| f.trim_start().starts_with('['))
                .unwrap_or(&line.args)
                .clone();
            if let Some(snap) = s.snapshots.last_mut() {
                snap_line(snap, &what, &text);
            }
        }
        "snap-done" => {
            if let Some(snap) = s.snapshots.last_mut() {
                snap.done = true;
                snap.done_lines = line.extra_number("lines");
            }
        }
        "snap-miss" => s.snap_misses += 1,
        "error" => s.errors.push(TraceError {
            line: line.line,
            beat,
            machine: line.machine.clone(),
            name: line.name.clone(),
            args: line.args.clone(),
        }),
        _ => {
            s.unknown.push((line.line, line.kind.clone()));
            return false;
        }
    }
    true
}

fn machine_from(line: &TraceLine) -> TraceMachine {
    // The script file is `args` in the documented layout; a shifted line carries it in the field
    // before the pairs.
    let file = [&line.args, &line.name, &line.to, &line.from, &line.id]
        .into_iter()
        .find(|f| f.trim().to_ascii_lowercase().ends_with(".lua"))
        .cloned()
        .unwrap_or_default();
    TraceMachine {
        tag: line.machine.clone(),
        script_file: normalise_path(&file),
        path: normalise_path(line.extra("path").unwrap_or("")),
        platform: line.extra("platform").unwrap_or("").to_string(),
        pid: line
            .extra_number("pid")
            .and_then(|v| u32::try_from(v).ok())
            .or(line.pid),
        kind: line.extra("type").unwrap_or("").trim().to_string(),
        line: line.line,
        ..TraceMachine::default()
    }
}

/// `[0] name = 1` and `[0] quest 424 state Unknown solved 0`.
fn snap_line(snap: &mut Snapshot, what: &str, text: &str) {
    let text = text.trim();
    let (index, rest) = match text.strip_prefix('[').and_then(|r| r.split_once(']')) {
        Some((i, rest)) => (i.trim().parse::<i32>().ok(), rest.trim()),
        None => (None, text),
    };
    if what == "quests" || rest.starts_with("quest ") {
        let words: Vec<&str> = rest.split_whitespace().collect();
        if let (Some("quest"), Some(quest)) = (words.first().copied(), words.get(1)) {
            let state = words
                .iter()
                .position(|w| *w == "state")
                .and_then(|p| words.get(p + 1))
                .map(|w| (*w).to_string())
                .unwrap_or_default();
            let solved = words
                .iter()
                .position(|w| *w == "solved")
                .and_then(|p| words.get(p + 1))
                .and_then(|w| w.parse().ok());
            snap.quests.push(SnapQuest {
                index,
                quest: (*quest).to_string(),
                state,
                solved,
            });
            return;
        }
    } else if let Some((name, value)) = rest.split_once('=') {
        if let Ok(value) = value.trim().parse::<i64>() {
            snap.vars.push(SnapVar {
                index,
                name: name.trim().to_string(),
                value,
            });
            return;
        }
    }
    snap.other.push(text.to_string());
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

    fn row(fields: &[&str]) -> String {
        let mut v: Vec<&str> = fields.to_vec();
        while v.len() < 14 {
            v.push("");
        }
        v.join("\t")
    }

    #[test]
    fn a_machine_line_in_the_rig_layout_reads_file_path_and_type() {
        let line = row(&[
            "3",
            "machine",
            "1",
            "0",
            "P300",
            "300",
            "N0",
            "",
            "",
            "",
            "N0",
            "base\\map\\campaign\\p300_x\\script\\n0.lua",
            "path=base\\map\\campaign\\p300_x\\script\\ platform=P300 pid=300 type=platform",
        ]);
        let log = parse_text(&line);
        let m = &log.sessions[0].machines[0];
        assert_eq!(m.tag, "N0");
        assert_eq!(m.script_file, "base\\map\\campaign\\p300_x\\script\\n0.lua");
        assert_eq!(m.kind, "platform");
        assert_eq!(m.pid, Some(300));
    }

    #[test]
    fn a_path_with_a_space_stays_one_value() {
        let pairs = parse_pairs("path=C:\\My Docs\\Diag\\x.log").unwrap();
        assert_eq!(pairs[0].1, "C:\\My Docs\\Diag\\x.log");
    }

    #[test]
    fn a_short_line_is_malformed_and_does_not_stop_the_parse() {
        let text = format!(
            "garbage\n{}\na\tb\n",
            row(&["1", "boot", "0", "0", "", "-"])
        );
        let log = parse_text(&text);
        assert_eq!(log.malformed.len(), 2);
        assert_eq!(log.events, 1);
    }

    #[test]
    fn a_non_numeric_beat_reads_as_zero_and_a_unknown_kind_is_kept() {
        let text = row(&["1", "wobble", "x", "y", "P1", "1", "N0"]);
        let log = parse_text(&text);
        assert_eq!(log.unknown_lines, 1);
        assert_eq!(log.sessions[0].unknown, vec![(1, "wobble".to_string())]);
        assert_eq!(log.kinds.get("wobble"), Some(&1));
    }

    #[test]
    fn latin1_bytes_and_crlf_do_not_break_a_line() {
        let mut bytes = row(&["1", "boot", "0", "0", "", "-", "x", "\u{e9}"]).into_bytes();
        bytes.extend_from_slice(b"\r\n");
        bytes.extend_from_slice(&[0xff, 0xfe, b'\n']);
        let log = parse_log(&bytes);
        assert_eq!(log.events, 1);
        assert_eq!(log.malformed.len(), 1);
    }

    #[test]
    fn snapshot_lines_split_into_variables_and_quests() {
        let mut snap = Snapshot::default();
        snap_line(&mut snap, "vars", "[0] gds_a = 1");
        snap_line(&mut snap, "vars", "[2] gds_b = -4");
        snap_line(&mut snap, "quests", "[0] quest 424 state Unknown solved 0");
        snap_line(&mut snap, "vars", "not a line");
        assert_eq!(snap.vars.len(), 2);
        assert_eq!(snap.vars[1].value, -4);
        assert_eq!(snap.vars[1].index, Some(2));
        assert_eq!(snap.quests[0].quest, "424");
        assert_eq!(snap.quests[0].state, "Unknown");
        assert_eq!(snap.other, vec!["not a line".to_string()]);
    }

    #[test]
    fn a_condition_before_its_transition_is_an_orphan() {
        let text = row(&[
            "1",
            "cond",
            "0",
            "0",
            "P1",
            "1",
            "N0",
            "A",
            "B",
            "T000009",
            "QuestState",
            "x",
        ]);
        let log = parse_text(&text);
        assert_eq!(log.sessions[0].orphans, 1);
    }
}

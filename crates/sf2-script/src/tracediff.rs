// SPDX-License-Identifier: GPL-3.0-or-later
//! The trace-diff: the host's machines and fired transitions against the owner's GDS play trace
//! (`SF2-SCRIPT-TRACEDIFF`).
//!
//! Three comparisons, all on one traced map ([`crate::trace::Session`]) and the host's
//! [`ScriptMain`] for the same map:
//!
//! 1. [`identity`]: each traced machine/transition is matched to the host's built one (script
//!    file, machine tag, state names, transition target, the condition/action class lists), and
//!    what is left on either side is reported.
//! 2. [`diff_fires`]: the host runs the traced step count against a [`ScriptWorld`] (a parameter:
//!    [`crate::RecordingWorld`] now, a game world later) and its fired transitions are compared with
//!    the trace's `fire` lines, per step, within a tolerance.
//! 3. [`command_needs`]: the condition and action classes of the transitions that fired in the
//!    trace, in order of first fire.
//!
//! [`synthesize_log`] writes a trace from the host's own build and run, so a diff against it must
//! be empty: the self-test of the whole chain.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::obj::{class_rule, ClassRule};
use crate::runtime::{ActionRef, CondKind, CondRef, FireEvent, Machine, ScriptMain};
use crate::trace::{
    normalise_path, Session, Snapshot, TraceCall, TraceFire, TraceMachine, TraceTransition,
};
use crate::world::ScriptWorld;

// ------------------------------------------------------------------------------------ JSON

/// A JSON value, enough for the reports (the crate has no serialisation dependency).
#[derive(Clone, Debug)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn str(s: impl Into<String>) -> Json {
        Json::Str(s.into())
    }

    pub fn num(v: usize) -> Json {
        Json::Int(i64::try_from(v).unwrap_or(i64::MAX))
    }

    pub fn obj(fields: Vec<(&str, Json)>) -> Json {
        Json::Obj(
            fields
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    }

    /// Pretty text, two-space indent.
    pub fn render(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out.push('\n');
        out
    }

    fn write(&self, out: &mut String, depth: usize) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Int(i) => {
                let _ = write!(out, "{i}");
            }
            Json::Str(s) => write_string(out, s),
            Json::Arr(items) if items.is_empty() => out.push_str("[]"),
            Json::Arr(items) => {
                out.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    indent(out, depth + 1);
                    item.write(out, depth + 1);
                    out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
                }
                indent(out, depth);
                out.push(']');
            }
            Json::Obj(fields) if fields.is_empty() => out.push_str("{}"),
            Json::Obj(fields) => {
                out.push_str("{\n");
                for (i, (key, value)) in fields.iter().enumerate() {
                    indent(out, depth + 1);
                    write_string(out, key);
                    out.push_str(": ");
                    value.write(out, depth + 1);
                    out.push_str(if i + 1 < fields.len() { ",\n" } else { "\n" });
                }
                indent(out, depth);
                out.push('}');
            }
        }
    }
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn strings(items: &[String]) -> Json {
    Json::Arr(items.iter().map(|s| Json::str(s.as_str())).collect())
}

// ------------------------------------------------------------------------------- identity

/// A condition or action as the comparison sees it: its engine class, `!` in front when the
/// script negated the condition.
fn trace_sig(call: &TraceCall) -> String {
    let class = if call.class.is_empty() {
        call.script_name.as_str()
    } else {
        call.class.as_str()
    };
    if call.negated {
        format!("!{class}")
    } else {
        class.to_string()
    }
}

/// An action recorded by the rig that GDS never builds: `AddTransitionAction` returns before it
/// for a Lua-function action, and such an action has no engine class.
fn is_lua_function_action(call: &TraceCall) -> bool {
    !call.args.starts_with("CScript")
}

fn host_cond_sig(cond: &CondRef) -> String {
    let c = cond.borrow();
    match &*c.kind {
        // `GdsNegateCondition` wraps the condition the script wrote.
        CondKind::Not(child) => format!("!{}", host_cond_sig(child)),
        _ => c.class.clone(),
    }
}

fn host_action_sig(action: &ActionRef) -> String {
    action.borrow().class.clone()
}

/// One traced transition's pairing with a host transition.
#[derive(Clone, Debug)]
pub struct TransitionMatch {
    pub rig_id: String,
    pub from: String,
    pub to: String,
    pub host_state: u32,
    pub host_index: usize,
    /// Everything differs-or-agrees notes; empty when the pair agrees completely.
    pub notes: Vec<String>,
}

/// One machine's pairing.
#[derive(Clone, Debug, Default)]
pub struct MachineMatch {
    pub tag: String,
    pub host_serial: u32,
    pub trace_file: String,
    pub host_file: String,
    pub notes: Vec<String>,
    pub transitions: Vec<TransitionMatch>,
    /// Traced transitions no host transition matched, as `rig_id from -> to`.
    pub trace_only_transitions: Vec<String>,
    /// Host transitions nothing traced matched, as `state#index -> state`.
    pub host_only_transitions: Vec<String>,
}

/// Counts of the built objects on one side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub machines: usize,
    pub states: usize,
    pub transitions: usize,
    pub conditions: usize,
    pub actions: usize,
}

impl Counts {
    fn json(&self) -> Json {
        Json::obj(vec![
            ("machines", Json::num(self.machines)),
            ("states", Json::num(self.states)),
            ("transitions", Json::num(self.transitions)),
            ("conditions", Json::num(self.conditions)),
            ("actions", Json::num(self.actions)),
        ])
    }
}

/// Where a traced transition lives in the host.
pub type HostKey = (u32, u32, usize);

/// The identity mapping of one map.
#[derive(Clone, Debug, Default)]
pub struct Identity {
    pub machines: Vec<MachineMatch>,
    pub trace_only_machines: Vec<String>,
    pub host_only_machines: Vec<String>,
    pub trace: Counts,
    pub host: Counts,
    /// The traced actions GDS does not build (Lua-function actions), left out of `trace`.
    pub lua_function_actions: usize,
    /// Rig transition id -> the host's (machine serial, state id, index).
    pub by_rig_id: BTreeMap<String, HostKey>,
}

impl Identity {
    /// Everything on both sides paired and agreeing.
    pub fn is_clean(&self) -> bool {
        self.trace_only_machines.is_empty()
            && self.host_only_machines.is_empty()
            && self.trace == self.host
            && self.machines.iter().all(|m| {
                m.notes.is_empty()
                    && m.trace_only_transitions.is_empty()
                    && m.host_only_transitions.is_empty()
                    && m.transitions.iter().all(|t| t.notes.is_empty())
            })
    }

    pub fn matched_transitions(&self) -> usize {
        self.machines.iter().map(|m| m.transitions.len()).sum()
    }

    pub fn json(&self) -> Json {
        Json::obj(vec![
            ("clean", Json::Bool(self.is_clean())),
            ("trace", self.trace.json()),
            ("host", self.host.json()),
            ("lua_function_actions", Json::num(self.lua_function_actions)),
            ("matched_transitions", Json::num(self.matched_transitions())),
            ("trace_only_machines", strings(&self.trace_only_machines)),
            ("host_only_machines", strings(&self.host_only_machines)),
            (
                "machines",
                Json::Arr(
                    self.machines
                        .iter()
                        .map(|m| {
                            Json::obj(vec![
                                ("tag", Json::str(m.tag.as_str())),
                                ("host_serial", Json::num(m.host_serial as usize)),
                                ("trace_file", Json::str(m.trace_file.as_str())),
                                ("host_file", Json::str(m.host_file.as_str())),
                                ("notes", strings(&m.notes)),
                                ("matched", Json::num(m.transitions.len())),
                                (
                                    "transition_notes",
                                    Json::Arr(
                                        m.transitions
                                            .iter()
                                            .filter(|t| !t.notes.is_empty())
                                            .map(|t| {
                                                Json::obj(vec![
                                                    ("rig_id", Json::str(t.rig_id.as_str())),
                                                    ("notes", strings(&t.notes)),
                                                ])
                                            })
                                            .collect(),
                                    ),
                                ),
                                ("trace_only", strings(&m.trace_only_transitions)),
                                ("host_only", strings(&m.host_only_transitions)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }
}

/// The host's machines in serial order, with their counts.
fn host_counts(main: &ScriptMain) -> Counts {
    let mut c = Counts::default();
    for m in main.machines.values() {
        c.machines += 1;
        c.states += m.states.len();
        for s in m.states.values() {
            c.transitions += s.transitions.len();
            for t in &s.transitions {
                c.conditions += t.conditions.len();
                c.actions += t.actions.len();
            }
        }
    }
    c
}

fn trace_counts(session: &Session) -> (Counts, usize) {
    let mut c = Counts::default();
    let mut lua = 0usize;
    for m in &session.machines {
        c.machines += 1;
        c.states += m.states.len();
        c.transitions += m.transitions.len();
        for t in &m.transitions {
            c.conditions += t.conditions.len();
            for a in &t.actions {
                if is_lua_function_action(a) {
                    lua += 1;
                } else {
                    c.actions += 1;
                }
            }
        }
    }
    (c, lua)
}

fn kind_matches(host: &Machine, trace_kind: &str) -> bool {
    if host.script.file.is_empty() || trace_kind.is_empty() {
        return true;
    }
    let expected = if host.script.platform_script {
        "platform"
    } else {
        match host.script.entity_type {
            1 => "figure",
            2 => "building",
            3 => "object",
            _ => return true,
        }
    };
    expected == trace_kind
}

/// Match the traced machines of `session` to the machines `main` built.
pub fn identity(session: &Session, main: &ScriptMain) -> Identity {
    let (trace, lua) = trace_counts(session);
    let mut id = Identity {
        trace,
        host: host_counts(main),
        lua_function_actions: lua,
        ..Identity::default()
    };
    let mut used: BTreeSet<u32> = BTreeSet::new();
    for tm in &session.machines {
        let host = main
            .machines
            .values()
            .find(|m| !used.contains(&m.serial) && m.name.eq_ignore_ascii_case(&tm.tag));
        let Some(host) = host else {
            id.trace_only_machines.push(tm.tag.clone());
            continue;
        };
        used.insert(host.serial);
        let matched = match_machine(tm, host);
        for t in &matched.transitions {
            id.by_rig_id
                .insert(t.rig_id.clone(), (host.serial, t.host_state, t.host_index));
        }
        id.machines.push(matched);
    }
    for m in main.machines.values() {
        if !used.contains(&m.serial) {
            id.host_only_machines.push(m.name.clone());
        }
    }
    id
}

fn match_machine(tm: &TraceMachine, host: &Machine) -> MachineMatch {
    let mut out = MachineMatch {
        tag: tm.tag.clone(),
        host_serial: host.serial,
        trace_file: tm.script_file.clone(),
        host_file: normalise_path(&host.script.file),
        ..MachineMatch::default()
    };
    if !host.script.file.is_empty() && !tm.script_file.is_empty() && out.host_file != out.trace_file
    {
        out.notes.push(format!(
            "script file differs: trace {} / host {}",
            out.trace_file, out.host_file
        ));
    }
    if !kind_matches(host, &tm.kind) {
        out.notes.push(format!(
            "machine type differs: trace {} / host platform={} entity_type={}",
            tm.kind, host.script.platform_script, host.script.entity_type
        ));
    }
    let host_states: Vec<&str> = host.states.values().map(|s| s.name.as_str()).collect();
    let trace_states = tm.state_names();
    if host_states != trace_states {
        out.notes.push(format!(
            "states differ: trace {trace_states:?} / host {host_states:?}"
        ));
    }
    let state_name = |id: u32| -> String {
        host.states
            .get(&id)
            .map(|s| s.name.clone())
            .unwrap_or_default()
    };
    // Traced transitions per source state, in build order; host transitions likewise.
    let mut used: BTreeSet<(u32, usize)> = BTreeSet::new();
    let mut unmatched: Vec<&TraceTransition> = Vec::new();
    for tt in &tm.transitions {
        let Some(state) = host.states.values().find(|s| s.name == tt.from) else {
            unmatched.push(tt);
            continue;
        };
        let tsig_c: Vec<String> = tt.conditions.iter().map(trace_sig).collect();
        let tsig_a: Vec<String> = tt
            .actions
            .iter()
            .filter(|a| !is_lua_function_action(a))
            .map(trace_sig)
            .collect();
        let signature_of = |t: &crate::runtime::Transition| {
            (
                state_name(t.to),
                t.conditions.iter().map(host_cond_sig).collect::<Vec<_>>(),
                t.actions.iter().map(host_action_sig).collect::<Vec<_>>(),
            )
        };
        let wanted = (tt.to.clone(), tsig_c, tsig_a);
        // The exact signature first, then the first unused transition of the state.
        let exact = state
            .transitions
            .iter()
            .enumerate()
            .find(|(i, t)| !used.contains(&(state.id, *i)) && signature_of(t) == wanted);
        let pick = exact.or_else(|| {
            state
                .transitions
                .iter()
                .enumerate()
                .find(|(i, _)| !used.contains(&(state.id, *i)))
        });
        let Some((index, ht)) = pick else {
            unmatched.push(tt);
            continue;
        };
        used.insert((state.id, index));
        let mut notes = Vec::new();
        let got = signature_of(ht);
        if got.0 != wanted.0 {
            notes.push(format!(
                "target differs: trace {} / host {}",
                wanted.0, got.0
            ));
        }
        if got.1 != wanted.1 {
            notes.push(format!(
                "conditions differ: trace {:?} / host {:?}",
                wanted.1, got.1
            ));
        }
        if got.2 != wanted.2 {
            notes.push(format!(
                "actions differ: trace {:?} / host {:?}",
                wanted.2, got.2
            ));
        }
        // GDS names an event transition `uT<event number>`; the rig's `index=` is that number.
        if let (Some(n), Some(rest)) = (tt.event_index, ht.name.strip_prefix("uT")) {
            if rest.parse::<u32>().is_ok_and(|h| h != n) {
                notes.push(format!(
                    "event number differs: trace {n} / host {}",
                    ht.name
                ));
            }
        }
        out.transitions.push(TransitionMatch {
            rig_id: tt.rig_id.clone(),
            from: tt.from.clone(),
            to: tt.to.clone(),
            host_state: state.id,
            host_index: index,
            notes,
        });
    }
    for tt in unmatched {
        out.trace_only_transitions
            .push(format!("{} {} -> {}", tt.rig_id, tt.from, tt.to));
    }
    for state in host.states.values() {
        for (i, t) in state.transitions.iter().enumerate() {
            if !used.contains(&(state.id, i)) {
                out.host_only_transitions.push(format!(
                    "{}#{i} -> {}",
                    state.name,
                    state_name(t.to)
                ));
            }
        }
    }
    out
}

// -------------------------------------------------------------------------------- snapshot

/// What [`feed_snapshot`] did with a snapshot.
#[derive(Clone, Debug, Default)]
pub struct FeedReport {
    pub vars_set: usize,
    /// Variables of a store other than the map's (index 0), not fed.
    pub vars_skipped: usize,
    /// Quest lines the host has no quest log for.
    pub quests_not_fed: usize,
}

/// Put the trace's variables into the map's store. The rig dumps the engine's variable list with
/// a leading `[index]`; index 0 (or none) is the map's own store, the only one fed here
/// (`SF2-SCRIPT-TRACEDIFF`). Quest states are counted, not fed: the host has no quest log.
pub fn feed_snapshot(
    main: &mut ScriptMain,
    world: &mut dyn ScriptWorld,
    snap: &Snapshot,
) -> FeedReport {
    let mut report = FeedReport::default();
    for v in &snap.vars {
        if v.index.unwrap_or(0) == 0 {
            let value =
                i32::try_from(v.value).unwrap_or(if v.value < 0 { i32::MIN } else { i32::MAX });
            main.set_value("", &v.name, value, world);
            report.vars_set += 1;
        } else {
            report.vars_skipped += 1;
        }
    }
    report.quests_not_fed = snap.quests.len();
    report
}

// ------------------------------------------------------------------------------------ fires

/// How a fire comparison runs.
#[derive(Clone, Copy, Debug, Default)]
pub struct DiffOptions {
    /// A fire counts as matched when the steps differ by at most this (`SF2-SCRIPT-TRACEDIFF`).
    pub tolerance: u64,
    /// Added to the trace's beat to get the host step it is compared with.
    pub step_offset: i64,
    /// Never run more steps than this (the trace's last beat otherwise).
    pub max_steps: Option<u64>,
}

/// One side of a divergence.
#[derive(Clone, Debug)]
pub struct FireRef {
    pub step: u64,
    pub text: String,
}

/// Fires present on one side only, per transition.
#[derive(Clone, Debug)]
pub struct KeyCount {
    pub text: String,
    pub count: usize,
    pub first_step: u64,
}

/// The fire comparison of one map.
#[derive(Clone, Debug, Default)]
pub struct FireDiff {
    pub steps_run: u64,
    pub tolerance: u64,
    pub step_offset: i64,
    pub trace_fires: usize,
    pub host_fires: usize,
    pub matched_exact: usize,
    pub matched_within_tolerance: usize,
    pub max_delta: u64,
    /// Trace fires whose rig id the identity mapping could not place (not compared).
    pub unmapped_trace_fires: usize,
    /// Fires of the rig's flag fallback (not compared as hook fires, but counted).
    pub flag_fires: usize,
    /// Fires after the steps the host ran (not compared).
    pub beyond_run: usize,
    pub trace_only: Vec<KeyCount>,
    pub host_only: Vec<KeyCount>,
    /// `(machine, trace fires, host fires)`.
    pub per_machine: Vec<(String, usize, usize)>,
    /// The earliest step at which a fire has no partner within the tolerance.
    pub first_divergence: Option<(Option<FireRef>, Option<FireRef>)>,
    /// The earliest step at which the two sides' fires differ exactly.
    pub first_exact_difference: Option<u64>,
    pub feed: FeedReport,
}

impl FireDiff {
    /// No fire on either side without a partner.
    pub fn is_empty_diff(&self) -> bool {
        self.trace_only.is_empty() && self.host_only.is_empty() && self.unmapped_trace_fires == 0
    }

    pub fn json(&self) -> Json {
        let key_counts = |items: &[KeyCount]| {
            Json::Arr(
                items
                    .iter()
                    .map(|k| {
                        Json::obj(vec![
                            ("transition", Json::str(k.text.as_str())),
                            ("count", Json::num(k.count)),
                            (
                                "first_step",
                                Json::Int(i64::try_from(k.first_step).unwrap_or(0)),
                            ),
                        ])
                    })
                    .collect(),
            )
        };
        let fire_ref = |r: &Option<FireRef>| match r {
            Some(r) => Json::obj(vec![
                ("step", Json::Int(i64::try_from(r.step).unwrap_or(0))),
                ("transition", Json::str(r.text.as_str())),
            ]),
            None => Json::Null,
        };
        Json::obj(vec![
            ("empty_diff", Json::Bool(self.is_empty_diff())),
            (
                "steps_run",
                Json::Int(i64::try_from(self.steps_run).unwrap_or(0)),
            ),
            (
                "tolerance",
                Json::Int(i64::try_from(self.tolerance).unwrap_or(0)),
            ),
            ("step_offset", Json::Int(self.step_offset)),
            ("trace_fires", Json::num(self.trace_fires)),
            ("host_fires", Json::num(self.host_fires)),
            ("matched_exact", Json::num(self.matched_exact)),
            (
                "matched_within_tolerance",
                Json::num(self.matched_within_tolerance),
            ),
            (
                "max_delta",
                Json::Int(i64::try_from(self.max_delta).unwrap_or(0)),
            ),
            ("unmapped_trace_fires", Json::num(self.unmapped_trace_fires)),
            ("flag_fires", Json::num(self.flag_fires)),
            ("beyond_run", Json::num(self.beyond_run)),
            ("trace_only", key_counts(&self.trace_only)),
            ("host_only", key_counts(&self.host_only)),
            (
                "per_machine",
                Json::Arr(
                    self.per_machine
                        .iter()
                        .map(|(m, t, h)| {
                            Json::obj(vec![
                                ("machine", Json::str(m.as_str())),
                                ("trace", Json::num(*t)),
                                ("host", Json::num(*h)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "first_divergence",
                match &self.first_divergence {
                    Some((t, h)) => Json::obj(vec![("trace", fire_ref(t)), ("host", fire_ref(h))]),
                    None => Json::Null,
                },
            ),
            (
                "first_exact_difference",
                match self.first_exact_difference {
                    Some(s) => Json::Int(i64::try_from(s).unwrap_or(0)),
                    None => Json::Null,
                },
            ),
            ("vars_fed", Json::num(self.feed.vars_set)),
            ("vars_not_fed", Json::num(self.feed.vars_skipped)),
            ("quests_not_fed", Json::num(self.feed.quests_not_fed)),
        ])
    }
}

/// The text of a host transition key.
fn host_key_text(main: &ScriptMain, key: HostKey) -> String {
    let (serial, from, index) = key;
    let Some(m) = main.machines.get(&serial) else {
        return format!("machine {serial}");
    };
    let name = |id: u32| {
        m.states
            .get(&id)
            .map(|s| s.name.as_str())
            .unwrap_or("?")
            .to_string()
    };
    let to = m
        .states
        .get(&from)
        .and_then(|s| s.transitions.get(index))
        .map(|t| name(t.to))
        .unwrap_or_else(|| "?".into());
    format!("{}:{}#{index} -> {to}", m.name, name(from))
}

/// Run `main` for the session's step count against `world` and compare its fires with the
/// trace's. `main` must be freshly built (steps 0) with the identity from [`identity`].
pub fn diff_fires(
    main: &mut ScriptMain,
    world: &mut dyn ScriptWorld,
    session: &Session,
    ident: &Identity,
    opts: DiffOptions,
) -> FireDiff {
    let mut diff = FireDiff {
        tolerance: opts.tolerance,
        step_offset: opts.step_offset,
        ..FireDiff::default()
    };
    // The snapshot the trace gave: the last complete one.
    if let Some(snap) = session
        .snapshots
        .iter()
        .rev()
        .find(|s| s.done || !s.vars.is_empty())
    {
        diff.feed = feed_snapshot(main, world, snap);
    }
    let steps = opts
        .max_steps
        .map_or(session.last_beat, |m| m.min(session.last_beat));
    main.record_fires = true;
    main.fire_log.clear();
    for _ in 0..steps {
        main.step(world);
    }
    diff.steps_run = steps;
    let host_events: Vec<FireEvent> = std::mem::take(&mut main.fire_log);
    main.record_fires = false;

    // Both sides as (key -> steps, ascending).
    let mut trace_steps: BTreeMap<HostKey, Vec<u64>> = BTreeMap::new();
    let mut host_steps: BTreeMap<HostKey, Vec<u64>> = BTreeMap::new();
    for f in &session.fires {
        if f.flag {
            diff.flag_fires += 1;
            continue;
        }
        let Some(key) = ident.by_rig_id.get(&f.rig_id) else {
            diff.unmapped_trace_fires += 1;
            continue;
        };
        let step = i128::from(f.beat) + i128::from(opts.step_offset);
        let step = u64::try_from(step.max(0)).unwrap_or(0);
        if step > steps {
            diff.beyond_run += 1;
            continue;
        }
        trace_steps.entry(*key).or_default().push(step);
        diff.trace_fires += 1;
    }
    for e in &host_events {
        host_steps
            .entry((e.machine, e.from, e.index))
            .or_default()
            .push(e.step);
        diff.host_fires += 1;
    }
    for list in trace_steps.values_mut().chain(host_steps.values_mut()) {
        list.sort_unstable();
    }

    let mut per_machine: BTreeMap<u32, (usize, usize)> = BTreeMap::new();
    let mut unmatched_trace: Vec<(u64, HostKey)> = Vec::new();
    let mut unmatched_host: Vec<(u64, HostKey)> = Vec::new();
    let keys: BTreeSet<HostKey> = trace_steps
        .keys()
        .chain(host_steps.keys())
        .copied()
        .collect();
    let mut exact_differences: BTreeSet<u64> = BTreeSet::new();
    for key in keys {
        let t = trace_steps.get(&key).map(Vec::as_slice).unwrap_or(&[]);
        let h = host_steps.get(&key).map(Vec::as_slice).unwrap_or(&[]);
        let pm = per_machine.entry(key.0).or_default();
        pm.0 += t.len();
        pm.1 += h.len();
        let mut j = 0usize;
        for &ts in t {
            while let Some(&hs) = h.get(j) {
                if hs + opts.tolerance < ts {
                    unmatched_host.push((hs, key));
                    exact_differences.insert(hs);
                    j += 1;
                } else {
                    break;
                }
            }
            match h.get(j) {
                Some(&hs) if hs <= ts + opts.tolerance => {
                    let delta = hs.abs_diff(ts);
                    if delta == 0 {
                        diff.matched_exact += 1;
                    } else {
                        diff.matched_within_tolerance += 1;
                        exact_differences.insert(ts.min(hs));
                    }
                    diff.max_delta = diff.max_delta.max(delta);
                    j += 1;
                }
                _ => {
                    unmatched_trace.push((ts, key));
                    exact_differences.insert(ts);
                }
            }
        }
        for &hs in h.get(j..).unwrap_or(&[]) {
            unmatched_host.push((hs, key));
            exact_differences.insert(hs);
        }
    }
    diff.first_exact_difference = exact_differences.iter().next().copied();
    let summarise = |list: &[(u64, HostKey)]| -> Vec<KeyCount> {
        let mut by_key: BTreeMap<HostKey, (usize, u64)> = BTreeMap::new();
        for (step, key) in list {
            let e = by_key.entry(*key).or_insert((0, *step));
            e.0 += 1;
            e.1 = e.1.min(*step);
        }
        let mut out: Vec<KeyCount> = by_key
            .into_iter()
            .map(|(key, (count, first))| KeyCount {
                text: host_key_text(main, key),
                count,
                first_step: first,
            })
            .collect();
        out.sort_by(|a, b| a.first_step.cmp(&b.first_step).then(a.text.cmp(&b.text)));
        out
    };
    diff.trace_only = summarise(&unmatched_trace);
    diff.host_only = summarise(&unmatched_host);
    let first_trace = unmatched_trace
        .iter()
        .min_by_key(|(s, k)| (*s, *k))
        .copied();
    let first_host = unmatched_host.iter().min_by_key(|(s, k)| (*s, *k)).copied();
    if first_trace.is_some() || first_host.is_some() {
        let as_ref = |v: Option<(u64, HostKey)>| {
            v.map(|(step, key)| FireRef {
                step,
                text: host_key_text(main, key),
            })
        };
        diff.first_divergence = Some((as_ref(first_trace), as_ref(first_host)));
    }
    diff.per_machine = per_machine
        .into_iter()
        .map(|(serial, (t, h))| {
            let name = main
                .machines
                .get(&serial)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| format!("machine {serial}"));
            (name, t, h)
        })
        .collect();
    diff
}

// ----------------------------------------------------------------------------------- needs

/// One condition or action class a fired transition needed.
#[derive(Clone, Debug)]
pub struct CommandNeed {
    pub class: String,
    /// `condition` or `action`.
    pub kind: &'static str,
    pub first_beat: u64,
    pub first_machine: String,
    pub first_transition: String,
    /// Fires of transitions that use it.
    pub fires: usize,
    /// `implemented` (a rule in this crate), `world` (forwarded), `stub` or `unknown`.
    pub host_rule: &'static str,
}

/// The classes of the transitions that fired in the trace, ordered by first fire. This is the list
/// that names the script-command batches (`SF2-SCRIPT-TRACEDIFF`).
pub fn command_needs(session: &Session) -> Vec<CommandNeed> {
    let by_id: BTreeMap<&str, (&TraceMachine, &TraceTransition)> = session
        .transitions()
        .map(|(m, t)| (t.rig_id.as_str(), (m, t)))
        .collect();
    let mut needs: Vec<CommandNeed> = Vec::new();
    let mut seen: BTreeMap<(&'static str, String), usize> = BTreeMap::new();
    let mut fires: Vec<&TraceFire> = session.fires.iter().collect();
    fires.sort_by_key(|f| f.beat);
    for f in fires {
        let Some((m, t)) = by_id.get(f.rig_id.as_str()) else {
            continue;
        };
        let calls = t
            .conditions
            .iter()
            .map(|c| ("condition", c))
            .chain(t.actions.iter().map(|a| ("action", a)));
        for (kind, call) in calls {
            if kind == "action" && is_lua_function_action(call) {
                continue;
            }
            let class = if call.class.is_empty() {
                call.script_name.clone()
            } else {
                call.class.clone()
            };
            let slot = *seen.entry((kind, class.clone())).or_insert_with(|| {
                needs.push(CommandNeed {
                    class: class.clone(),
                    kind,
                    first_beat: f.beat,
                    first_machine: m.tag.clone(),
                    first_transition: t.rig_id.clone(),
                    fires: 0,
                    host_rule: match class_rule(&class) {
                        ClassRule::Condition | ClassRule::Action => "implemented",
                        ClassRule::Forward => "world",
                        ClassRule::Stub => "stub",
                        ClassRule::Unknown => "unknown",
                    },
                });
                needs.len() - 1
            });
            if let Some(n) = needs.get_mut(slot) {
                n.fires += 1;
            }
        }
    }
    needs
}

pub fn needs_json(needs: &[CommandNeed]) -> Json {
    Json::Arr(
        needs
            .iter()
            .map(|n| {
                Json::obj(vec![
                    ("class", Json::str(n.class.as_str())),
                    ("kind", Json::str(n.kind)),
                    (
                        "first_beat",
                        Json::Int(i64::try_from(n.first_beat).unwrap_or(0)),
                    ),
                    ("first_machine", Json::str(n.first_machine.as_str())),
                    ("first_transition", Json::str(n.first_transition.as_str())),
                    ("fires", Json::num(n.fires)),
                    ("host_rule", Json::str(n.host_rule)),
                ])
            })
            .collect(),
    )
}

// -------------------------------------------------------------------------------- a whole map

/// Everything the three comparisons say about one map.
#[derive(Clone, Debug)]
pub struct MapDiff {
    pub map: String,
    pub identity: Identity,
    pub fires: FireDiff,
    pub needs: Vec<CommandNeed>,
}

/// Identity, then the fire comparison, then the command needs.
pub fn diff_map(
    main: &mut ScriptMain,
    world: &mut dyn ScriptWorld,
    session: &Session,
    opts: DiffOptions,
) -> MapDiff {
    let ident = identity(session, main);
    let fires = diff_fires(main, world, session, &ident, opts);
    MapDiff {
        map: session.map.clone(),
        needs: command_needs(session),
        identity: ident,
        fires,
    }
}

impl MapDiff {
    pub fn json(&self) -> Json {
        Json::obj(vec![
            ("map", Json::str(self.map.as_str())),
            ("identity", self.identity.json()),
            ("fires", self.fires.json()),
            ("command_needs", needs_json(&self.needs)),
        ])
    }

    /// A short text summary.
    pub fn summary(&self) -> String {
        let id = &self.identity;
        let f = &self.fires;
        let mut s = String::new();
        let _ = writeln!(s, "map {}", self.map);
        let _ = writeln!(
            s,
            "  identity   trace m/s/t/c/a {}/{}/{}/{}/{}   host {}/{}/{}/{}/{}   matched transitions {}{}",
            id.trace.machines, id.trace.states, id.trace.transitions, id.trace.conditions, id.trace.actions,
            id.host.machines, id.host.states, id.host.transitions, id.host.conditions, id.host.actions,
            id.matched_transitions(),
            if id.is_clean() { "  (clean)" } else { "" },
        );
        let list = |names: &[String]| {
            let shown: Vec<&str> = names.iter().take(12).map(String::as_str).collect();
            let more = names.len().saturating_sub(12);
            if more > 0 {
                format!("{} ... and {more} more", shown.join(", "))
            } else {
                shown.join(", ")
            }
        };
        if !id.trace_only_machines.is_empty() {
            let _ = writeln!(
                s,
                "  machines only in the trace ({}): {}",
                id.trace_only_machines.len(),
                list(&id.trace_only_machines)
            );
        }
        if !id.host_only_machines.is_empty() {
            let _ = writeln!(
                s,
                "  machines only in the host ({}): {}",
                id.host_only_machines.len(),
                list(&id.host_only_machines)
            );
        }
        let noted = id.machines.iter().filter(|m| !m.notes.is_empty()).count();
        let tnoted: usize = id
            .machines
            .iter()
            .map(|m| m.transitions.iter().filter(|t| !t.notes.is_empty()).count())
            .sum();
        let tonly: usize = id
            .machines
            .iter()
            .map(|m| m.trace_only_transitions.len())
            .sum();
        let honly: usize = id
            .machines
            .iter()
            .map(|m| m.host_only_transitions.len())
            .sum();
        let _ = writeln!(
            s,
            "  differences: machines with notes {noted}, transitions with notes {tnoted}, trace-only transitions {tonly}, host-only transitions {honly}"
        );
        let _ = writeln!(
            s,
            "  fires      steps {} trace {} host {}   exact {} within {} (max delta {})   only-trace {} only-host {}   unmapped {}",
            f.steps_run,
            f.trace_fires,
            f.host_fires,
            f.matched_exact,
            f.matched_within_tolerance,
            f.max_delta,
            f.trace_only.iter().map(|k| k.count).sum::<usize>(),
            f.host_only.iter().map(|k| k.count).sum::<usize>(),
            f.unmapped_trace_fires,
        );
        if let Some((t, h)) = &f.first_divergence {
            let show = |r: &Option<FireRef>| match r {
                Some(r) => format!("step {} {}", r.step, r.text),
                None => "-".to_string(),
            };
            let _ = writeln!(
                s,
                "  first divergence: trace [{}] host [{}]",
                show(t),
                show(h)
            );
        } else {
            let _ = writeln!(s, "  no divergence");
        }
        for k in f.trace_only.iter().take(10) {
            let _ = writeln!(
                s,
                "  only in trace: {} x{} from step {}",
                k.text, k.count, k.first_step
            );
        }
        for k in f.host_only.iter().take(10) {
            let _ = writeln!(
                s,
                "  only in host:  {} x{} from step {}",
                k.text, k.count, k.first_step
            );
        }
        let unmodelled: Vec<&CommandNeed> = self
            .needs
            .iter()
            .filter(|n| n.host_rule != "implemented")
            .collect();
        let _ = writeln!(
            s,
            "  command needs: {} classes ({} not implemented in the host)",
            self.needs.len(),
            unmodelled.len()
        );
        for n in self.needs.iter().take(15) {
            let _ = writeln!(
                s,
                "    beat {:>6}  {:<9} {:<44} {}  x{}",
                n.first_beat, n.kind, n.class, n.host_rule, n.fires
            );
        }
        s
    }
}

// --------------------------------------------------------------------------- summaries

/// How many distinct transitions fired in a session.
fn distinct_fired(session: &Session) -> usize {
    session
        .fires
        .iter()
        .map(|f| (f.machine.as_str(), f.rig_id.as_str()))
        .collect::<BTreeSet<_>>()
        .len()
}

/// A short text summary of one traced map.
pub fn session_summary(session: &Session) -> String {
    let (c, lua) = trace_counts(session);
    let mut s = String::new();
    let _ = writeln!(
        s,
        "session {} map {} pid {}   {} events, beats 0..{}, {} s wall clock",
        session.block,
        if session.map.is_empty() {
            "?"
        } else {
            &session.map
        },
        session.pid.map_or("?".to_string(), |p| p.to_string()),
        session.events,
        session.last_beat,
        session
            .duration_seconds()
            .map_or("?".to_string(), |d| d.to_string()),
    );
    let _ = writeln!(
        s,
        "  built: {} machines, {} states, {} transitions, {} conditions, {} actions ({} Lua-function actions not built by GDS)",
        c.machines, c.states, c.transitions, c.conditions, c.actions, lua
    );
    let _ = writeln!(
        s,
        "  fired: {} fires of {} distinct transitions; {} ticks; {} snapshots; {} rig errors; {} unknown lines",
        session.fires.len(),
        distinct_fired(session),
        session.ticks.len(),
        session.snapshots.len(),
        session.errors.len(),
        session.unknown.len()
    );
    s
}

/// The same as JSON.
pub fn session_json(session: &Session) -> Json {
    let (c, lua) = trace_counts(session);
    Json::obj(vec![
        ("block", Json::num(session.block)),
        ("map", Json::str(session.map.as_str())),
        (
            "pid",
            session.pid.map_or(Json::Null, |p| Json::Int(i64::from(p))),
        ),
        ("events", Json::num(session.events)),
        (
            "last_beat",
            Json::Int(i64::try_from(session.last_beat).unwrap_or(0)),
        ),
        (
            "duration_seconds",
            session
                .duration_seconds()
                .map_or(Json::Null, |d| Json::Int(i64::try_from(d).unwrap_or(0))),
        ),
        ("built", c.json()),
        ("lua_function_actions", Json::num(lua)),
        ("fires", Json::num(session.fires.len())),
        ("distinct_fired", Json::num(distinct_fired(session))),
        ("ticks", Json::num(session.ticks.len())),
        ("snapshots", Json::num(session.snapshots.len())),
        ("rig_errors", Json::num(session.errors.len())),
        ("snap_misses", Json::num(session.snap_misses)),
        ("unknown_lines", Json::num(session.unknown.len())),
        ("orphan_lines", Json::num(session.orphans)),
    ])
}

/// The whole log's counts as JSON.
pub fn log_json(log: &crate::trace::TraceLog) -> Json {
    Json::obj(vec![
        ("lines", Json::num(log.lines)),
        ("events", Json::num(log.events)),
        ("sessions", Json::num(log.sessions.len())),
        ("malformed_lines", Json::num(log.malformed.len())),
        ("unknown_lines", Json::num(log.unknown_lines)),
        (
            "kinds",
            Json::Obj(
                log.kinds
                    .iter()
                    .map(|(k, v)| (k.clone(), Json::num(*v)))
                    .collect(),
            ),
        ),
    ])
}

// ------------------------------------------------------------------------------- synthesize

/// A trace of the host's own build and run: one session, every machine, state, transition,
/// condition and action the host built, and a `fire` line for every transition in
/// [`ScriptMain::fire_log`]. A diff of the host against this text is empty by construction; the
/// self-test of the reader, the mapping and the comparison.
pub fn synthesize_log(main: &ScriptMain, map: &str, pid: u32) -> String {
    let mut out = String::new();
    let mut seq = 0u32;
    let mut line = |out: &mut String, kind: &str, beat: u64, machine: &str, f: [&str; 6]| {
        seq += 1;
        let [from, to, id, name, args, extra] = f;
        let _ = writeln!(
            out,
            "{seq}\t{kind}\t0\t{beat}\t{map}\t{pid}\t{machine}\t{from}\t{to}\t{id}\t{name}\t{args}\t{extra}\t"
        );
    };
    line(
        &mut out,
        "open",
        0,
        "-",
        ["", "", "", "rig", "GdsTrace.lua", "path=synthetic"],
    );
    let mut ids: BTreeMap<HostKey, String> = BTreeMap::new();
    let mut next_id = 1u32;
    for m in main.machines.values() {
        let kind = if m.script.platform_script {
            "platform"
        } else {
            match m.script.entity_type {
                1 => "figure",
                2 => "building",
                3 => "object",
                _ => "",
            }
        };
        let extra = format!("path= platform={map} pid={pid} type={kind}");
        line(
            &mut out,
            "machine",
            0,
            &m.name,
            ["", "", "", &m.name, &m.script.file, &extra],
        );
        for (index, s) in m.states.values().enumerate() {
            let extra = format!("index={index}");
            line(
                &mut out,
                "state",
                0,
                &m.name,
                [&s.name, "", "", &s.name, "", &extra],
            );
        }
        for s in m.states.values() {
            for (index, t) in s.transitions.iter().enumerate() {
                let id = format!("T{next_id:06}");
                next_id += 1;
                let to = m.states.get(&t.to).map(|x| x.name.as_str()).unwrap_or("");
                let event_index = t
                    .name
                    .strip_prefix("uT")
                    .and_then(|r| r.parse::<u32>().ok());
                let extra = event_index.map_or(String::new(), |n| format!("index={n}"));
                line(
                    &mut out,
                    "transition",
                    0,
                    &m.name,
                    [&s.name, to, &id, &t.name, "", &extra],
                );
                for (n, c) in t.conditions.iter().enumerate() {
                    let (class, negated, interval) = host_cond_parts(c);
                    let mut extra = format!("n={}", n + 1);
                    if negated {
                        extra.push_str(" negated=1");
                    }
                    if interval > 0 {
                        let _ = write!(extra, " interval={interval}");
                    }
                    let name = class.trim_start_matches("CScriptCondition");
                    let args = format!("{class}()");
                    line(
                        &mut out,
                        "cond",
                        0,
                        &m.name,
                        [&s.name, to, &id, name, &args, &extra],
                    );
                }
                for (n, a) in t.actions.iter().enumerate() {
                    let class = host_action_sig(a);
                    let name = class.trim_start_matches("CScriptAction");
                    let args = format!("{class}()");
                    let extra = format!("n={}", n + 1);
                    line(
                        &mut out,
                        "action",
                        0,
                        &m.name,
                        [&s.name, to, &id, name, &args, &extra],
                    );
                }
                let extra = format!("mode=last ncond={}", t.conditions.len());
                line(
                    &mut out,
                    "arm",
                    0,
                    &m.name,
                    [&s.name, to, &id, "TestLuaFunction", "", &extra],
                );
                ids.insert((m.serial, s.id, index), id);
            }
        }
    }
    let last = main.now;
    for e in &main.fire_log {
        let Some(id) = ids.get(&(e.machine, e.from, e.index)) else {
            continue;
        };
        let Some(m) = main.machines.get(&e.machine) else {
            continue;
        };
        let from = m.states.get(&e.from).map(|x| x.name.as_str()).unwrap_or("");
        let to = m.states.get(&e.to).map(|x| x.name.as_str()).unwrap_or("");
        let event = m
            .states
            .get(&e.from)
            .and_then(|s| s.transitions.get(e.index))
            .map(|t| t.name.as_str())
            .unwrap_or("");
        let extra = format!("ncond={}", e.conditions);
        line(
            &mut out,
            "fire",
            e.step,
            &m.name,
            [from, to, id, event, "", &extra],
        );
    }
    let extra = format!("beat={last}");
    line(
        &mut out,
        "tick",
        last,
        "-",
        ["", "", "", "beat", "", &extra],
    );
    out
}

fn host_cond_parts(cond: &CondRef) -> (String, bool, u32) {
    let c = cond.borrow();
    match &*c.kind {
        CondKind::Not(child) => {
            let (class, _, interval) = host_cond_parts(child);
            (class, true, interval)
        }
        _ => (c.class.clone(), false, c.interval),
    }
}

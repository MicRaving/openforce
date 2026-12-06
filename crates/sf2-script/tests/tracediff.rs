// SPDX-License-Identifier: GPL-3.0-or-later
//! The trace-diff chain (`SF2-SCRIPT-TRACEDIFF`): the log reader on the rig lane's hand-written
//! `sample.log`, the identity mapping against host-built machines, the fire comparison, the
//! command-need list, and the self-test (a trace synthesised from the host's own run diffs to
//! nothing).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::cell::RefCell;
use std::rc::Rc;

use sf2_script::runtime::{Action, ActionKind, Compare, Cond, CondKind, ScriptContext};
use sf2_script::trace::parse_log;
use sf2_script::tracediff::{command_needs, diff_map, identity, synthesize_log, DiffOptions};
use sf2_script::{RecordingWorld, ScriptMain};

const SAMPLE: &[u8] = include_bytes!("data/sample.log");

fn cond(class: &str, kind: CondKind) -> Rc<RefCell<Cond>> {
    Rc::new(RefCell::new(Cond {
        class: class.to_string(),
        kind: Rc::new(kind),
        interval: 0,
        counter: 0,
        truth: false,
        previous: false,
    }))
}

fn action(class: &str) -> Rc<RefCell<Action>> {
    Rc::new(RefCell::new(Action {
        class: class.to_string(),
        kind: Rc::new(ActionKind::Stub),
        goto_points: Vec::new(),
        effects_off: false,
        added: Vec::new(),
    }))
}

/// What `sample.log`'s first map describes, built by hand through the runtime's own API.
fn sample_host() -> ScriptMain {
    let mut main = ScriptMain::new(1);
    main.context = ScriptContext {
        file: "base/map/campaign/p300_westguard/script/n0.lua".into(),
        tag: "N0".into(),
        platform_script: true,
        entity_type: 0,
    };
    let n0 = main.create_machine("N0", false);
    let idle = main.add_state(n0, "StateIdle").unwrap();
    let talk = main.add_state(n0, "StateTalk").unwrap();
    let t = main.add_transition(n0, idle, "uT1", talk).unwrap();
    for c in [
        "CScriptConditionQuestState",
        "CScriptConditionPlayerHasItem",
    ] {
        main.add_condition(n0, idle, t, cond(c, CondKind::Stub))
            .unwrap();
    }
    for a in ["CScriptActionSetQuestState", "CScriptActionValueModify"] {
        main.add_action(n0, idle, t, action(a)).unwrap();
    }
    main.context = ScriptContext {
        file: "base/map/campaign/p300_westguard/script/n2992.lua".into(),
        tag: "N2992".into(),
        platform_script: false,
        entity_type: 1,
    };
    let n = main.create_machine("N2992", false);
    let idle = main.add_state(n, "StateIdle").unwrap();
    let t = main.add_transition(n, idle, "uT0", idle).unwrap();
    main.add_action(n, idle, t, action("CScriptActionSay"))
        .unwrap();
    // A machine the trace never built.
    main.create_machine("N7", false);
    main
}

#[test]
fn the_sample_log_reads_into_two_sessions() {
    let log = parse_log(SAMPLE);
    assert_eq!(log.sessions.len(), 2);
    assert!(log.malformed.is_empty());
    assert_eq!(log.unknown_lines, 0);
    assert_eq!(log.kinds.get("fire"), Some(&4));
    let s = &log.sessions[0];
    assert_eq!((s.map.as_str(), s.pid), ("P300", Some(300)));
    assert_eq!(s.machines.len(), 2);
    assert_eq!(s.rig_machines, vec!["GDS_TRACE_PROBE", "GDS_TRACE_BEAT"]);
    let n0 = &s.machines[0];
    assert_eq!(n0.tag, "N0");
    assert_eq!(n0.kind, "platform");
    assert_eq!(
        n0.script_file,
        "base\\map\\campaign\\p300_westguard\\script\\n0.lua"
    );
    assert_eq!(n0.state_names(), vec!["StateIdle", "StateTalk"]);
    let t = &n0.transitions[0];
    assert_eq!(
        (t.rig_id.as_str(), t.event.as_str()),
        ("T000001", "OnOneTimeEvent")
    );
    assert_eq!(t.conditions.len(), 2);
    assert_eq!(t.conditions[0].class, "CScriptConditionQuestState");
    assert_eq!(t.actions[1].class, "CScriptActionValueModify");
    assert_eq!(t.arm_conditions, Some(2));
    assert_eq!(t.arm_mode.as_deref(), Some("last"));
    assert_eq!(s.fires.len(), 3);
    assert_eq!(s.fires[0].beat, 4801);
    assert_eq!(
        s.ticks,
        vec![(600, Some(1_795_000_070)), (6600, Some(1_795_000_670))]
    );
    assert_eq!(s.probes, vec!["true"]);
    assert_eq!(s.errors.len(), 1);
    assert_eq!(s.snap_misses, 1);
    assert_eq!(s.last_beat, 6600);
    assert_eq!(s.duration_seconds(), Some(670));
    let snap = &s.snapshots[0];
    assert_eq!(snap.vars.len(), 2);
    assert_eq!(snap.vars[1].name, "gds_intro_seen");
    assert_eq!(snap.vars[1].value, 1);
    assert_eq!(snap.quests[0].quest, "424");
    assert_eq!(snap.done_lines, Some(3));
    // The second map: a fire for a transition the log never declared.
    let s = &log.sessions[1];
    assert_eq!(s.map, "P301");
    assert_eq!(s.fires.len(), 1);
    assert!(log.session_for("301").is_some());
    assert!(log.session_for("p300").is_some());
    assert!(log.session_for("P999").is_none());
}

#[test]
fn identity_pairs_the_host_machines_and_reports_both_leftovers() {
    let log = parse_log(SAMPLE);
    let main = sample_host();
    let id = identity(&log.sessions[0], &main);
    assert_eq!(id.machines.len(), 2);
    let n0 = &id.machines[0];
    assert!(n0.notes.is_empty(), "{:?}", n0.notes);
    assert!(n0.transitions[0].notes.is_empty());
    assert_eq!(id.by_rig_id["T000001"], (1, 1, 0));
    // The trace has no state lines for N2992, the host has one.
    assert_eq!(id.machines[1].tag, "N2992");
    assert!(id.machines[1]
        .notes
        .iter()
        .any(|n| n.contains("states differ")));
    assert_eq!(id.host_only_machines, vec!["N7"]);
    assert!(id.trace_only_machines.is_empty());
    assert!(!id.is_clean());
    assert_eq!((id.trace.machines, id.host.machines), (2, 3));
    assert_eq!((id.trace.conditions, id.host.conditions), (2, 2));
    assert_eq!((id.trace.actions, id.host.actions), (3, 3));
}

#[test]
fn a_changed_condition_list_is_a_note_not_a_failure() {
    let log = parse_log(SAMPLE);
    let mut main = ScriptMain::new(1);
    let n0 = main.create_machine("N0", false);
    let idle = main.add_state(n0, "StateIdle").unwrap();
    let talk = main.add_state(n0, "StateTalk").unwrap();
    let t = main.add_transition(n0, idle, "uT1", talk).unwrap();
    main.add_condition(
        n0,
        idle,
        t,
        cond("CScriptConditionQuestState", CondKind::Stub),
    )
    .unwrap();
    let id = identity(&log.sessions[0], &main);
    let m = &id.machines[0];
    assert_eq!(m.transitions.len(), 1);
    assert!(m.transitions[0]
        .notes
        .iter()
        .any(|n| n.contains("conditions differ")));
    assert_eq!(id.trace_only_machines, vec!["N2992"]);
}

#[test]
fn the_fire_comparison_names_what_only_one_side_fired() {
    let log = parse_log(SAMPLE);
    let mut main = sample_host();
    let mut world = RecordingWorld::new(true);
    let diff = diff_map(
        &mut main,
        &mut world,
        &log.sessions[0],
        DiffOptions::default(),
    );
    let f = &diff.fires;
    assert_eq!(f.steps_run, 6600);
    // N2992's self transition has no condition: it fires on every step; the trace logged two.
    assert_eq!(f.matched_exact, 2, "{}", diff.summary());
    assert_eq!(f.host_fires, 6600);
    assert_eq!(f.host_only.len(), 1);
    assert_eq!(f.host_only[0].count, 6598);
    assert_eq!(f.host_only[0].first_step, 1);
    // N0's conditions are stubs (false): the trace's one fire is what the world must model.
    assert_eq!(f.trace_only.len(), 1);
    assert_eq!(f.trace_only[0].count, 1);
    assert_eq!(f.trace_only[0].first_step, 4801);
    assert_eq!(f.feed.vars_set, 2);
    assert_eq!(f.feed.quests_not_fed, 1);
    let (t, h) = f.first_divergence.as_ref().unwrap();
    assert_eq!(t.as_ref().unwrap().step, 4801);
    assert_eq!(h.as_ref().unwrap().step, 1);
    assert!(diff.summary().contains("first divergence"));
}

#[test]
fn a_tolerance_pairs_a_fire_a_few_steps_off() {
    let mut main = ScriptMain::new(1);
    let n0 = main.create_machine("N0", false);
    let a = main.add_state(n0, "A").unwrap();
    let b = main.add_state(n0, "B").unwrap();
    let t = main.add_transition(n0, a, "uT0", b).unwrap();
    main.add_condition(
        n0,
        a,
        t,
        cond(
            "CScriptConditionValue",
            CondKind::Value {
                player: String::new(),
                name: "go".into(),
                value: 0,
                compare: Compare::Equal,
                other: None,
            },
        ),
    )
    .unwrap();
    let text = "1\topen\t0\t0\tP1\t1\t-\n\
        2\tmachine\t0\t0\tP1\t1\tN0\t\t\t\tN0\tx.lua\ttype=platform\n\
        3\tstate\t0\t0\tP1\t1\tN0\tA\t\t\tA\t\tindex=0\n\
        4\tstate\t0\t0\tP1\t1\tN0\tB\t\t\tB\t\tindex=1\n\
        5\ttransition\t0\t0\tP1\t1\tN0\tA\tB\tT000001\tOnEvent\t\tindex=0\n\
        6\tcond\t0\t0\tP1\t1\tN0\tA\tB\tT000001\tValue\tCScriptConditionValue()\tn=1\n\
        7\tfire\t0\t4\tP1\t1\tN0\tA\tB\tT000001\tOnEvent\t\tncond=1\n\
        8\ttick\t0\t10\tP1\t1\t-\t\t\t\tbeat\t\tbeat=10\n";
    let log = parse_log(text.as_bytes());
    // The host fires at step 1; the trace says 4.
    let strict = {
        let mut m = ScriptMain::new(1);
        std::mem::swap(&mut m, &mut main);
        let mut world = RecordingWorld::new(true);
        let d = diff_map(&mut m, &mut world, &log.sessions[0], DiffOptions::default());
        main = m;
        d
    };
    assert_eq!(strict.fires.matched_exact, 0);
    assert_eq!(strict.fires.trace_only.len(), 1);
    assert_eq!(strict.fires.first_exact_difference, Some(1));
    // A fresh host, tolerance 3.
    let mut fresh = ScriptMain::new(1);
    let n0 = fresh.create_machine("N0", false);
    let a = fresh.add_state(n0, "A").unwrap();
    let b = fresh.add_state(n0, "B").unwrap();
    let t = fresh.add_transition(n0, a, "uT0", b).unwrap();
    let c = main.machines[&1].states[&a].transitions[0].conditions[0].clone();
    fresh.add_condition(n0, a, t, c).unwrap();
    let mut world = RecordingWorld::new(true);
    let opts = DiffOptions {
        tolerance: 3,
        ..DiffOptions::default()
    };
    let d = diff_map(&mut fresh, &mut world, &log.sessions[0], opts);
    assert_eq!(d.fires.matched_within_tolerance, 1);
    assert_eq!(d.fires.max_delta, 3);
    assert!(d.fires.is_empty_diff());
}

#[test]
fn command_needs_follow_the_first_fire() {
    let log = parse_log(SAMPLE);
    let needs = command_needs(&log.sessions[0]);
    let classes: Vec<(&str, &str)> = needs.iter().map(|n| (n.kind, n.class.as_str())).collect();
    assert_eq!(
        classes,
        vec![
            ("condition", "CScriptConditionQuestState"),
            ("condition", "CScriptConditionPlayerHasItem"),
            ("action", "CScriptActionSetQuestState"),
            ("action", "CScriptActionValueModify"),
            ("action", "CScriptActionSay"),
        ]
    );
    assert_eq!(needs[0].first_beat, 4801);
    assert_eq!(needs[4].first_beat, 4901);
    assert_eq!(needs[4].fires, 2);
    assert_eq!(needs[3].host_rule, "implemented");
}

fn self_test_host() -> ScriptMain {
    let mut main = ScriptMain::new(7);
    main.context = ScriptContext {
        file: "base/map/campaign/p1_x/script/n0.lua".into(),
        tag: "N0".into(),
        platform_script: true,
        entity_type: 0,
    };
    let m = main.create_machine("N0", false);
    let a = main.add_state(m, "A").unwrap();
    let b = main.add_state(m, "B").unwrap();
    let value = |compare| CondKind::Value {
        player: String::new(),
        name: "go".into(),
        value: 0,
        compare,
        other: None,
    };
    let t = main.add_transition(m, a, "uT1", b).unwrap();
    main.add_condition(
        m,
        a,
        t,
        cond("CScriptConditionValue", value(Compare::Equal)),
    )
    .unwrap();
    main.add_action(m, a, t, action("CScriptActionFigureVanish"))
        .unwrap();
    let t = main.add_transition(m, b, "uT2", b).unwrap();
    main.add_action(m, b, t, action("CScriptActionSay"))
        .unwrap();
    let t = main.add_transition(m, b, "uT3", a).unwrap();
    let inner = cond("CScriptConditionValue", value(Compare::Equal));
    main.add_condition(m, b, t, cond("CScriptConditionNOT", CondKind::Not(inner)))
        .unwrap();
    main
}

#[test]
fn a_trace_synthesised_from_the_hosts_own_run_diffs_to_nothing() {
    let mut first = self_test_host();
    first.record_fires = true;
    let mut world = RecordingWorld::new(true);
    for _ in 0..50 {
        first.step(&mut world);
    }
    assert!(first.fire_log.len() > 40);
    let text = synthesize_log(&first, "P1", 1);
    let log = parse_log(text.as_bytes());
    assert!(log.malformed.is_empty());
    assert_eq!(log.unknown_lines, 0);

    let mut second = self_test_host();
    let mut world = RecordingWorld::new(true);
    let diff = diff_map(
        &mut second,
        &mut world,
        &log.sessions[0],
        DiffOptions::default(),
    );
    assert!(diff.identity.is_clean(), "{:?}", diff.identity);
    assert_eq!(diff.identity.matched_transitions(), 3);
    assert!(diff.fires.is_empty_diff(), "{}", diff.summary());
    assert_eq!(diff.fires.matched_exact, first.fire_log.len());
    assert_eq!(diff.fires.host_fires, first.fire_log.len());
    assert!(diff.fires.first_divergence.is_none());
    let json = diff.json().render();
    assert!(json.contains("\"empty_diff\": true"));
    assert!(json.contains("\"clean\": true"));
}

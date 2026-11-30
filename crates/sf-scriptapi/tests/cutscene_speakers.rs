// SPDX-License-Identifier: GPL-3.0-or-later
//! A cutscene's speakers are known when it begins (FACE-02-36): the pump reads them from the
//! state chain the begin action leads into (the shape `CreateCutScene` builds, one condition-less
//! transition per step here), before any line is spoken, and stops at the chain's end, so a second
//! cutscene of the same machine is not read. The presentation loads those figures' heads ahead.
//!
//! Needs the install (`SPELLFORCE_INSTALL`); skips when it is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::{GridPlanner, JobTable, MapGrid, World};
use sf_scriptapi::cutscene::CutsceneEvent;

#[test]
fn the_speakers_are_read_when_the_cutscene_begins() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    let mut world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    api.load(&sf_scriptapi::loader::figures_of(&world));
    for src in [
        r#"m = GdsMain:CreateStateMachine("_NPC_77", 1, 77, 0, 0)"#,
        r#"s0 = m:CreateState(0, "idle")"#,
        r#"s1 = m:CreateState(1, "begin")"#,
        r#"s2 = m:CreateState(2, "a")"#,
        r#"s3 = m:CreateState(3, "b")"#,
        r#"s4 = m:CreateState(4, "c")"#,
        r#"s5 = m:CreateState(5, "over")"#,
        r#"s6 = m:CreateState(6, "other")"#,
        r#"t0 = s0:CreateTransition("go", s1)"#,
        r#"t0:AddAction(CutSceneBegin())"#,
        r#"t1 = s1:CreateTransition("a", s2)"#,
        r#"t1:AddAction(CutSceneSay{NpcId = 101, String = "one"})"#,
        r#"t2 = s2:CreateTransition("b", s3)"#,
        r#"t2:AddAction(CutSceneSay{NpcId = 0, String = "two"})"#,
        r#"t3 = s3:CreateTransition("c", s4)"#,
        r#"t3:AddAction(CutSceneSay{NpcId = 202, String = "three"})"#,
        r#"t3b = s4:CreateTransition("end", s5)"#,
        r#"t3b:AddAction(CutSceneEnd())"#,
        // Past the end: another cutscene's line, not this one's.
        r#"t4 = s5:CreateTransition("later", s6)"#,
        r#"t4:AddAction(CutSceneSay{NpcId = 303, String = "later"})"#,
        // Speaker 202 is brought in by a spawn action (here after the cutscene; only its unit
        // matters): its unit is known when the cutscene begins.
        r#"t4:AddAction(Spawn{NpcId = 202, UnitId = 1002, X = 10, Y = 10, Target = -1, Range = 0, Clan = 0})"#,
    ] {
        api.eval(src).unwrap_or_else(|e| panic!("{src}: {e}"));
    }
    let mut at_begin = None;
    let mut lines = Vec::new();
    for _ in 0..30 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
        for e in api.take_cutscene_events() {
            match e {
                CutsceneEvent::Begin { .. } => {
                    at_begin = Some((
                        api.cutscene().speakers.clone(),
                        api.cutscene().speaker_units.clone(),
                        lines.len(),
                    ));
                }
                CutsceneEvent::Line(l) => lines.push(l.npc),
                _ => {}
            }
        }
    }
    let (speakers, units, spoken) = at_begin.expect("the cutscene began");
    assert_eq!(spoken, 0, "no line was spoken before the begin");
    assert_eq!(
        speakers,
        vec![101, 0, 202],
        "every speaker, in order, none past the end"
    );
    assert_eq!(units, vec![(202, 1002)], "the spawned speaker's unit");
    assert!(lines.starts_with(&[101, 0, 202]), "{lines:?}");
    assert!(
        api.cutscene().speakers.is_empty(),
        "the list ends with the cutscene"
    );
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Playtest F8 (pt-grey): in Greyfell's town the NPCs Orthanc 2896, Sentos/Coran 2897, 2872, Tanara
//! 2861, 2865, 2992, 2993 and 3044 did not answer a right click. The original switches their
//! dialogs off on purpose (`script/p63/n0.lua`): `OnToggleEvent` "only from journey 2" removes the
//! dialogs of 2865, 3044, 2867, 2872, 2896 and 2897 while quest 110 is unknown (it is begun by
//! the cutscene of Rohen's death on map 7, `P7/n3035_CutsceneRohenDeath.lua:320`), Tanara's is
//! removed until the global flag `TanaraKannSprechen` is set (Gabar's dialog `n2860.lua:550`, or
//! another map), and Tombard 2992's until quest 397 begins. The toggles' other side enables the
//! dialog again. This test proves both sides on the real map with its shipped scripts: the marker
//! is off after the opening and back when the original's condition is met.
//!
//! Skips when the install or the corpus map is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::figure::figure_flags;
use sf_game::{Cell, GridPlanner, World};
use sf_scriptapi::dialog::{DialogEvent, DialogOut};
use sf_scriptapi::ScriptApi;

struct Rig {
    world: World,
    api: ScriptApi,
}

fn start() -> Option<Rig> {
    let install = common::install_root()?;
    let grid = common::greyfell_grid(&install)?;
    let doc =
        sf_map::MapDocument::load(&common::corpus_map("map/campaign/000_Greyfell.map")?).ok()?;
    let units = common::unit_catalog(&install)?;
    let mut world = World::new(grid, common::job_table(&install));
    world.set_battle_rules(common::battle_rules(&install)?);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.populate_from_map(&doc, &units);
    let at = sf_game::campaign_start_cell(&doc, world.grid.size())?;
    let mut hero = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        at,
    );
    hero.cell = at;
    hero.destination = at;
    let avatar = world.free_slot()?;
    world.insert(avatar, hero);
    world.start_idle(avatar);
    world.units = Some(units);
    let api = ScriptApi::new(&install, 63).ok()?;
    Some(Rig { world, api })
}

fn step(rig: &mut Rig, ticks: u64) {
    let end = rig.world.tick + ticks;
    while rig.world.tick < end {
        rig.world.step(&mut GridPlanner);
        rig.api.pump(&mut rig.world);
        rig.api.take_cutscene_events();
        rig.api.take_dialog();
    }
}

fn marker(rig: &Rig, npc: u32) -> Option<bool> {
    let slot = rig.world.find_npc(npc)?;
    Some(rig.world.figure(slot)?.has_flag(figure_flags::HAS_DIALOG))
}

/// A machine that runs the given actions every tick (the actions used here are idempotent).
fn run_actions(rig: &mut Rig, name: &str, actions: &[&str]) {
    for line in [
        format!(r#"{name}m = GdsMain:CreateStateMachine("_NPC_{name}", 63, 1, 0, 0)"#),
        format!(r#"{name}a = {name}m:CreateState("a")"#),
        format!(r#"{name}t = {name}a:CreateTransition("t", {name}a)"#),
    ] {
        rig.api.eval(&line).unwrap();
    }
    for action in actions {
        rig.api
            .eval(&format!("{name}t:AddAction({action})"))
            .unwrap();
    }
    step(rig, 30);
}

const JOURNEY_2: [u32; 5] = [2865, 3044, 2872, 2896, 2897];

#[test]
fn the_town_dialogs_are_off_until_journey_two_and_come_back() {
    let Some(mut rig) = start() else {
        return;
    };
    step(&mut rig, 1600);
    assert!(rig.api.errors().is_empty(), "{:?}", rig.api.errors());
    for npc in JOURNEY_2 {
        if let Some(on) = marker(&rig, npc) {
            assert!(
                !on,
                "npc {npc}: the dialog is off while quest 110 is unknown"
            );
        }
    }
    // Quest 110 is begun by Rohen's death on map 7: the toggles' off side enables the dialogs.
    run_actions(&mut rig, "j2", &["QuestBegin{QuestId = 110}"]);
    step(&mut rig, 300);
    println!(
        "quest rows: {:?}",
        rig.api
            .quest_rows()
            .iter()
            .map(|r| (r.quest, r.state))
            .collect::<Vec<_>>()
    );
    println!("markers: {:?}", JOURNEY_2.map(|n| (n, marker(&rig, n))));
    for npc in JOURNEY_2 {
        if let Some(on) = marker(&rig, npc) {
            assert!(on, "npc {npc}: the dialog is enabled once quest 110 began");
        }
    }
    // Tanara: off until `TanaraKannSprechen`.
    if let Some(on) = marker(&rig, 2861) {
        assert!(!on, "Tanara's dialog is off until her flag");
        run_actions(
            &mut rig,
            "tk",
            &[r#"SetGlobalFlagTrue{Name = "TanaraKannSprechen"}"#],
        );
        step(&mut rig, 300);
        assert_eq!(
            marker(&rig, 2861),
            Some(true),
            "Tanara's dialog is enabled by the flag"
        );
    }
}

/// F9: Gabar's first meeting is the long introduction (`n2860.lua:171-273`), and it sets
/// `IsGabarKnown` and begins quests 335-337 only at its end.
#[test]
fn gabar_s_first_meeting_is_the_long_introduction() {
    let Some(mut rig) = start() else {
        return;
    };
    step(&mut rig, 1600);
    let Some(slot) = rig.world.find_npc(2860) else {
        return;
    };
    let cell = rig.world.figure(slot).map(|f| f.cell).unwrap();
    let near = rig
        .world
        .spawn_cell(cell, &[cell])
        .unwrap_or(Cell::new(cell.x, cell.y));
    let avatar = rig.world.avatar().unwrap();
    if let Some(f) = rig.world.figure_mut(avatar) {
        f.cell = near;
        f.destination = near;
    }
    let mut tags = Vec::new();
    rig.api.dialog_event(2860, DialogEvent::Begin);
    for _ in 0..600 {
        rig.world.step(&mut GridPlanner);
        rig.api.pump(&mut rig.world);
        for out in rig.api.take_dialog() {
            match out {
                DialogOut::End { .. } => rig.api.dialog_event(2860, DialogEvent::End),
                DialogOut::Talk { talk, .. } => {
                    if !talk.message.tag.is_empty() {
                        tags.push(talk.message.tag.clone());
                    }
                    if let Some(a) = talk.answers.first() {
                        rig.api.dialog_event(2860, DialogEvent::Answer(a.id));
                    }
                }
            }
        }
    }
    println!("Gabar's first meeting: {tags:?}");
    assert!(tags.iter().any(|t| t == "gabar006"), "{tags:?}");
    assert!(tags.iter().any(|t| t == "gabar010"), "{tags:?}");
    assert!(!tags.iter().any(|t| t == "gabar005"), "{tags:?}");
    let quests: Vec<u32> = rig.api.quest_rows().iter().map(|r| r.quest).collect();
    for q in [335, 336, 337] {
        assert!(quests.contains(&q), "quest {q} began: {quests:?}");
    }
}

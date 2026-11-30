// SPDX-License-Identifier: GPL-3.0-or-later
//! The fish delivery (owner 11-15: "I tried to deliver the fish to the quest owner but it never
//! removed the fish from the inventory"). Tyrgar's sack of fish (item 2461, quest 129-131) goes to
//! Sunder (`script/p1/n1390.lua`): answer 2 "Ich bringe Euch den Fisch von Tyrgar!", then answer 4
//! runs `TransferItem{TakeItem = 2461, Flag = Take}` with the quest solves.
//!
//! Skips when the install or the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::figure::Cell;
use sf_game::{GridPlanner, MapGrid, World};
use sf_scriptapi::dialog::{DialogEvent, DialogOut};

const SACK: u16 = 2461;
const SUNDER: u32 = 1390;

#[test]
fn sunders_dialog_takes_the_sack_of_fish() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/001_liannon.map") else {
        eprintln!("skipped: Liannon not found");
        return;
    };
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, common::job_table(&install));
    world.platform = 1;
    world.place_campaign_objects(&doc);
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    let sunder = world.find_npc(SUNDER).expect("Sunder");
    let at = world.figure(sunder).unwrap().cell;
    let mut avatar = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        Cell::new(at.x + 1, at.y),
    );
    avatar.destination = avatar.cell;
    let slot = world.free_slot().unwrap();
    world.insert(slot, avatar);
    world.start_idle(slot);

    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    api.load_with(
        &sf_scriptapi::loader::figures_of(&world),
        &sf_scriptapi::loader::object_scripts_of(&world),
    );
    // The player holds the sack and the delivery quests are open (Tyrgar's answer 9 began 131).
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_1", 1, 1, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState("a"); b = m:CreateState("b")"#)
        .unwrap();
    api.eval(r#"t = a:CreateTransition("t", b)"#).unwrap();
    api.eval(&format!(
        "t:AddAction(TransferItem{{GiveItem = {SACK}, Amount = 1, Flag = Give}})"
    ))
    .unwrap();
    api.eval(r#"t:AddAction(QuestBegin{QuestId = 131})"#)
        .unwrap();
    for _ in 0..40 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let count = |w: &World| {
        w.loot
            .inventory(sf_game::avatar::HERO_OWNER)
            .map_or(0, |b| b.count(SACK))
    };
    assert_eq!(count(&world), 1, "the sack is in the backpack");

    api.dialog_event(SUNDER, DialogEvent::Begin);
    for _ in 0..400 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
        for o in api.take_dialog() {
            match o {
                DialogOut::End { .. } => api.dialog_event(SUNDER, DialogEvent::End),
                DialogOut::Talk { talk, .. } => {
                    eprintln!(
                        "Sunder: {} -> {:?}",
                        talk.message.tag,
                        talk.answers.iter().map(|a| a.id).collect::<Vec<_>>()
                    );
                    if let Some(a) = talk
                        .answers
                        .iter()
                        .find(|a| a.id == 2)
                        .or_else(|| talk.answers.first())
                    {
                        api.dialog_event(SUNDER, DialogEvent::Answer(a.id));
                    }
                }
            }
        }
    }
    assert_eq!(count(&world), 0, "Sunder took the sack of fish");
}

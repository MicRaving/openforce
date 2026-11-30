// SPDX-License-Identifier: GPL-3.0-or-later
//! Playtest T11: Joshua's last answer on the tutorial map (`script/p78/n3325.lua`, answer 10:
//! `QuestSolve` x2, `TransferItem{Take}`, `TransferXP{XP = 2222, Flag = Give}`, `EndDialog`) gave
//! the avatar no experience. The dialog is played through the real script path on the real
//! tutorial map with its shipped scripts; nothing is set by hand but the starting state (the
//! rune in the bag, the avatar at level 5).
//!
//! Skips when the install or the corpus map is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::figure::{Cell, Figure};
use sf_game::{GridPlanner, MapGrid, World};
use sf_scriptapi::dialog::{DialogEvent, DialogOut};
use sf_scriptapi::ScriptApi;

const JOSHUA: u32 = 3325;
const RUNE: u16 = 3240;

struct Rig {
    world: World,
    api: ScriptApi,
    avatar: u16,
}

fn start() -> Option<Rig> {
    let install = common::install_root()?;
    common::corpus_root()?;
    let path = common::corpus_map("map/campaign/tutorial.map")?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let doc = sf_map::MapDocument::load(&path).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(&install));
    let platform = sf_game::CampaignTables::from_database(&db)
        .platform_of_map(&path.to_string_lossy())
        .unwrap_or(0);
    assert_eq!(platform, 78, "the tutorial is platform 78");
    world.platform = platform;
    world.footprints = Some(Arc::new(footprints));
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.loot.catalog = Some(sf_game::LootCatalog::from_database(&db));
    world.xp.catalog = Some(Arc::new(sf_game::experience::XpCatalog::from_database(&db)));
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.set_battle_rules(sf_game::BattleRules::from_database(&db));
    world.populate_from_map(&doc, &units);
    let mut avatar: Figure = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        Cell::new(300, 300),
    );
    avatar.level = 5;
    let slot = world.free_slot()?;
    world.insert(slot, avatar);
    world.start_idle(slot);
    let mut api = ScriptApi::new(&install, platform).ok()?;
    api.load_with(
        &sf_scriptapi::loader::figures_of(&world),
        &sf_scriptapi::loader::object_scripts_of(&world),
    );
    Some(Rig {
        world,
        api,
        avatar: slot,
    })
}

fn step(rig: &mut Rig, ticks: u64) {
    let end = rig.world.tick + ticks;
    while rig.world.tick < end {
        rig.world.step(&mut GridPlanner);
        rig.api.pump(&mut rig.world);
        rig.api.take_cutscene_events();
    }
}

/// T11: the reward of the dialog's last answer reaches the avatar - experience and the level-up it
/// brings.
#[test]
fn joshua_s_last_answer_hands_over_the_experience() {
    joshua(false);
}

/// T11 as the playtester met it: the game was loaded first (`mid1.sav`), so the machines are the
/// ones the save's script chunks rebuild. The restored `TransferXP` must still give.
#[test]
fn joshua_s_last_answer_hands_over_the_experience_after_a_load() {
    joshua(true);
}

fn joshua(reload: bool) {
    let Some(mut rig) = start() else {
        return;
    };
    step(&mut rig, 20);
    if reload {
        let chunks = rig.api.export_chunks().unwrap();
        let install = common::install_root().unwrap();
        let mut api = ScriptApi::new(&install, 78).unwrap();
        api.load_with(&[], &[]);
        api.import_chunks(&chunks).unwrap();
        rig.api = api;
        step(&mut rig, 5);
    }
    // The rune of the orc leader is in the bag, as the quest leaves it.
    let owner = rig.world.figure(rig.avatar).unwrap().owner;
    // (given by a script action, as the orc leader's drop would put it there).
    {
        let install = common::install_root().unwrap();
        let mut giver = ScriptApi::new(&install, 63).unwrap();
        giver.load(&[]);
        for line in [
            r#"m = GdsMain:CreateStateMachine("_NPC_1", 63, 1, 0, 0)"#,
            r#"a = m:CreateState("a")"#,
            r#"t = a:CreateTransition("t", a)"#,
            &format!("t:AddAction(TransferItem{{GiveItem = {RUNE}, Amount = 1, Flag = Give}})"),
        ] {
            giver.eval(line).unwrap();
        }
        // A transition without a condition fires on every cycle (fire, commit, fire ...), so the
        // harness stops at the first give instead of counting ticks (the cycle's length is the
        // pump's, not this test's subject).
        for _ in 0..12 {
            rig.world.step(&mut GridPlanner);
            giver.pump(&mut rig.world);
            if rig
                .world
                .loot
                .inventory(owner)
                .is_some_and(|b| b.count(RUNE) > 0)
            {
                break;
            }
        }
    }
    assert_eq!(
        rig.world.loot.inventory(owner).map_or(0, |b| b.count(RUNE)),
        1,
        "the rune is in the bag"
    );
    let hero = |rig: &Rig| rig.world.xp.hero(owner);
    let before = hero(&rig).map_or(0, |h| h.xp);
    let level_before = rig.world.figure(rig.avatar).unwrap().level;

    rig.api.dialog_event(JOSHUA, DialogEvent::Begin);
    for _ in 0..200 {
        step(&mut rig, 1);
        for out in rig.api.take_dialog() {
            match out {
                DialogOut::End { .. } => rig.api.dialog_event(JOSHUA, DialogEvent::End),
                DialogOut::Talk { talk, .. } => {
                    if let Some(a) = talk.answers.first() {
                        rig.api.dialog_event(JOSHUA, DialogEvent::Answer(a.id));
                    }
                }
            }
        }
    }
    assert!(rig.api.errors().is_empty(), "{:?}", rig.api.errors());
    assert_eq!(
        rig.world.loot.inventory(owner).map_or(0, |b| b.count(RUNE)),
        0,
        "the rune was taken, so the answer's action list ran"
    );
    let after = hero(&rig).map_or(0, |h| h.xp);
    println!(
        "xp {before} -> {after}, level {level_before} -> {}",
        rig.world.figure(rig.avatar).unwrap().level
    );
    assert!(after >= before + 2222, "xp {before} -> {after}");
    assert!(
        rig.world.figure(rig.avatar).unwrap().level > level_before,
        "2222 experience is a level"
    );
}

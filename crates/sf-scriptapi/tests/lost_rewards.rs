// SPDX-License-Identifier: GPL-3.0-or-later
//! IMPROVE-B / RESTORE-02-36: the shipped scripts' misspelled reward flags pay nothing.
//!
//! The proof, in the running engine, on the real Blazing Stones map (platform 208) with its
//! shipped scripts: the platform's own wolf-camp event raises the reward flag under the name
//! `"Wolfcamp1Zerstoert "` - with a trailing space - and the platform's reward system
//! (`GdsQuestRewards.lua`, `QuestRewardsP208`, one `OnOneTimeEvent` per row:
//! `IsRewardFlagTrue{Name}` -> `TransferXP`) compares the name exactly, so the row
//! `Wolfcamp1Zerstoert` (2,500 XP) never pays. The control raises the correctly spelled flag and
//! the same row pays exactly once.
//!
//! How the name is compared (the rule the layer below rests on): both sides go through the
//! shipped Lua helpers, which build the variable name by plain concatenation -
//! `CreateRewardFlagName(Name)` returns `"gr" .. Name` (`GdsVariables.lua:17-19`; the write at
//! `:151`, the read at `:1241`), no trim, no case folding - and the engine keys a script
//! variable by its exact name (`CGdsDbVariable` 0x008DDBA0, KB SCRIPT-01-T3; ours:
//! `crates/sf-scriptapi/src/vars.rs`, a `BTreeMap<(Scope, String), _>`). A trailing space is
//! therefore a different variable.
//!
//! Skips when the install or the corpus map is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::Path;
use std::sync::Arc;

use sf_game::{Cell, GridPlanner, World};
use sf_scriptapi::ScriptApi;

/// The repository's own mod folder: the tests mount it, so they prove the file the mod ships.
fn mod_folder() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/mods/restored-content")
}

/// A flag-level host for `platform` (the Greyfell grid, no figures: the alias rules read and
/// write flags only), with `addons` mounted or not.
fn host_on(install: &Path, platform: u32, addons: &[&str]) -> Option<(ScriptApi, World)> {
    let grid = common::greyfell_grid(install)?;
    let mut world = World::new(grid, common::job_table(install));
    let overlay = mod_folder();
    let mut api = ScriptApi::new_overlaid(install, Some(&overlay), platform).ok()?;
    api.set_addon_scripts(
        addons
            .iter()
            .enumerate()
            .map(|(i, k)| (u32::try_from(i).unwrap_or(0), (*k).to_string()))
            .collect(),
    );
    api.load_with(&[], &[]);
    api.pump(&mut world);
    Some((api, world))
}

fn pump_on(api: &mut ScriptApi, world: &mut World, ticks: u64) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
        api.pump(world);
    }
}

/// The full P208 rig with the layer's add-on scripts named.
fn start_with_addons(install: &Path, platform: u32, addons: &[&str]) -> Option<Rig> {
    let mut rig = start()?;
    debug_assert_eq!(platform, 208);
    let overlay = mod_folder();
    let mut api = ScriptApi::new_overlaid(install, Some(&overlay), platform).ok()?;
    api.set_addon_scripts(
        addons
            .iter()
            .enumerate()
            .map(|(i, k)| (u32::try_from(i).unwrap_or(0), (*k).to_string()))
            .collect(),
    );
    api.load_with(
        &sf_scriptapi::loader::figures_of(&rig.world),
        &sf_scriptapi::loader::object_scripts_of(&rig.world),
    );
    rig.api = api;
    Some(rig)
}

/// The reward row the test exercises (`QuestRewardsP208`, `GdsQuestRewards.lua:693`).
const WOLFCAMP_ROW: u32 = 2500;
/// The camp flag's variable (`SetGlobalFlagTrue` composes `"gf" .. Name`,
/// `GdsVariables.lua:24-26`; the condition at `script/p208/n0.lua:376`).
const CAMP_FLAG: &str = "gfg_P208_EinsWereWolfCamp";

struct Rig {
    world: World,
    api: ScriptApi,
    owner: u16,
}

fn start() -> Option<Rig> {
    let install = common::install_root()?;
    common::corpus_root()?;
    let path = common::corpus_map("map/campaign3/P208_Blazing_Stones.map")?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let doc = sf_map::MapDocument::load(&path).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(&install));
    let platform = sf_game::CampaignTables::from_database(&db)
        .platform_of_map(&path.to_string_lossy())
        .unwrap_or(0);
    assert_eq!(platform, 208, "Blazing Stones is platform 208");
    world.platform = platform;
    world.footprints = Some(Arc::new(footprints));
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.loot.catalog = Some(sf_game::LootCatalog::from_database(&db));
    world.xp.catalog = Some(Arc::new(sf_game::experience::XpCatalog::from_database(&db)));
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.set_battle_rules(sf_game::BattleRules::from_database(&db));
    // The map is populated: the shipped reward events read `FigureDead` (Surt's, npc 9659,
    // `script/p208/n0.lua:500`), and a figure the map never placed reads as dead, which would
    // pay the 10,000 XP of "KopfloserTodVernichtet" beside the point. The idle avatar at the
    // monument earns no kill XP in the pumped window (measured: the gains below are the
    // harness's alone).
    world.populate_from_map(&doc, &units);
    let mut avatar: sf_game::figure::Figure = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        Cell::new(114, 282),
    );
    avatar.level = 5;
    let slot = world.free_slot()?;
    let owner = avatar.owner;
    world.insert(slot, avatar);
    world.start_idle(slot);
    let mut api = ScriptApi::new(&install, platform).ok()?;
    api.load_with(
        &sf_scriptapi::loader::figures_of(&world),
        &sf_scriptapi::loader::object_scripts_of(&world),
    );
    let _ = slot;
    Some(Rig { world, api, owner })
}

fn step(rig: &mut Rig, ticks: u64) {
    let end = rig.world.tick + ticks;
    while rig.world.tick < end {
        rig.world.step(&mut GridPlanner);
        rig.api.pump(&mut rig.world);
    }
}

/// A harness machine on the rig's own platform state whose transition's action is `src`: the
/// same pattern `script_xp_award.rs` uses, so the shipped Lua helper runs and the action reaches
/// the command bus through the pump. `npc` keeps the machine off the map's own ids.
fn run_action(rig: &mut Rig, npc: u32, src: &str) {
    for line in [
        &format!(r#"m = GdsMain:CreateStateMachine("_NPC_{npc}", 208, {npc}, 0, 0)"#),
        &format!("a = m:CreateState(\"a{npc}\")"),
        &format!("t = a:CreateTransition(\"t{npc}\", a)"),
        &format!("t:AddAction({src})"),
    ] {
        rig.api.eval(line).unwrap();
    }
}

/// How often the rig's hero gained the tested row's 2,500 XP since the last drain
/// (`XpEvent::Gained`). The window's other gains (the shipped game's own; Surt's
/// `FigureDead` event reads true on a map whose Surt is only script-spawned later and pays
/// "KopfloserTodVernichtet", 10,000) are the reward machinery working, not the tested row.
fn drain_row_payments(rig: &mut Rig) -> usize {
    rig.world
        .xp
        .take_events()
        .iter()
        .filter_map(|e| match e {
            sf_game::experience::XpEvent::Gained { owner, amount, .. } if *owner == rig.owner => {
                Some(*amount)
            }
            _ => None,
        })
        .filter(|amount| *amount == WOLFCAMP_ROW)
        .count()
}

/// The proof: the misspelled flag is written, the reward row stays unpaid; the correctly
/// spelled flag pays the row's 2,500 XP exactly once.
#[test]
fn the_misspelled_reward_flag_is_written_and_pays_nothing() {
    let Some(mut rig) = start() else {
        return;
    };
    step(&mut rig, 20);
    let _ = drain_row_payments(&mut rig);

    // The shipped event's own action, byte for byte (`script/p208/n0.lua:375`).
    run_action(
        &mut rig,
        29001,
        r#"SetRewardFlagTrue { Name = "Wolfcamp1Zerstoert " }"#,
    );
    step(&mut rig, 200);
    let paid = drain_row_payments(&mut rig);

    // The write landed, under the misspelled name, and only under it.
    let vars = rig.api.global_vars();
    assert_eq!(
        vars.get("grWolfcamp1Zerstoert "),
        Some(&1),
        "the shipped event wrote the trailing-space name"
    );
    assert_eq!(
        vars.get("grWolfcamp1Zerstoert"),
        None,
        "the correctly spelled variable does not exist: the names are exact keys"
    );
    assert_eq!(
        paid, 0,
        "the reward row never fired: the row's 2,500 XP are not paid"
    );

    // The control: the correctly spelled flag pays the row, once.
    run_action(
        &mut rig,
        29002,
        r#"SetRewardFlagTrue { Name = "Wolfcamp1Zerstoert" }"#,
    );
    step(&mut rig, 200);
    let paid = paid + drain_row_payments(&mut rig);
    assert_eq!(
        paid, 1,
        "the same reward row pays its 2,500 XP under the correct name"
    );

    // Once: raising either name again pays nothing more.
    run_action(
        &mut rig,
        29003,
        r#"SetRewardFlagTrue { Name = "Wolfcamp1Zerstoert" }"#,
    );
    run_action(
        &mut rig,
        29004,
        r#"SetRewardFlagTrue { Name = "Wolfcamp1Zerstoert " }"#,
    );
    step(&mut rig, 200);
    let paid = paid + drain_row_payments(&mut rig);
    assert_eq!(
        paid, 1,
        "the reward row pays once, however often the flag is raised"
    );
    assert!(rig.api.errors().is_empty(), "{:?}", rig.api.errors());
}

/// The camp event itself: the platform's own script (not the harness) raises the misspelled
/// flag when the camp's global flag goes up, and the reward still does not pay.
#[test]
fn the_shipped_wolfcamp_event_raises_the_misspelled_name_and_pays_nothing() {
    let Some(mut rig) = start() else {
        return;
    };
    step(&mut rig, 20);
    let _ = drain_row_payments(&mut rig);

    // The event's condition, as the platform script tests it: `IsGlobalFlagTrue{Name =
    // "g_P208_EinsWereWolfCamp"}` (`script/p208/n0.lua:376`). The harness setter writes the
    // same global variable the condition polls.
    rig.api.set_global_flag(CAMP_FLAG, true);
    step(&mut rig, 300);

    let vars = rig.api.global_vars();
    assert_eq!(
        vars.get("grWolfcamp1Zerstoert "),
        Some(&1),
        "the shipped event ran and raised its trailing-space reward flag"
    );
    assert_eq!(
        vars.get("grWolfcamp1Zerstoert"),
        None,
        "the reward row's own flag stays unset"
    );
    let paid = drain_row_payments(&mut rig);
    assert_eq!(
        paid, 0,
        "the camp's 2,500 XP reward is not paid, as in the shipped game"
    );
    // The quest step the same event carries did run: the loss is the reward's alone.
    let quests: std::collections::BTreeMap<u32, u32> = rig
        .api
        .quest_rows()
        .into_iter()
        .map(|r| (r.quest, r.state))
        .collect();
    assert_eq!(
        quests.get(&856).copied(),
        Some(4),
        "quest 856 was begun and solved by the same event"
    );
    assert!(rig.api.errors().is_empty(), "{:?}", rig.api.errors());
}

/// The name rule itself, at the variable layer: a trailing space and a case difference are
/// different variables (the write and the read compose the name by concatenation on both
/// sides, so the comparison is the variable map's exact key).
#[test]
fn the_reward_name_is_an_exact_variable_key() {
    let Some(mut rig) = start() else {
        return;
    };
    step(&mut rig, 5);
    run_action(&mut rig, 29011, r#"SetRewardFlagTrue { Name = "Exact" }"#);
    run_action(&mut rig, 29012, r#"SetRewardFlagTrue { Name = "Exact " }"#);
    run_action(&mut rig, 29013, r#"SetRewardFlagTrue { Name = "exact" }"#);
    step(&mut rig, 60);
    let vars = rig.api.global_vars();
    assert_eq!(vars.get("grExact"), Some(&1));
    assert_eq!(
        vars.get("grExact "),
        Some(&1),
        "the trailing space is its own key"
    );
    assert_eq!(
        vars.get("grexact"),
        Some(&1),
        "a case difference is its own key"
    );
    assert!(rig.api.errors().is_empty(), "{:?}", rig.api.errors());
}

/// The layer's file on platform 208 (RESTORE-02-37): with the alias mounted, the shipped camp
/// event's misspelled raise ends in the row's 2,500 XP, exactly once, and a save written in
/// between does not pay a second time.
#[test]
fn the_lost_rewards_layer_pays_the_wolfcamp_once_across_a_save() {
    let Some(install) = common::install_root() else {
        return;
    };
    let Some(mut rig) = start_with_addons(&install, 208, &["script/p208/restore_rewards.lua"])
    else {
        return;
    };
    step(&mut rig, 20);
    let _ = drain_row_payments(&mut rig);

    // The shipped event raises the misspelled name; the alias raises the row's name.
    rig.api.set_global_flag(CAMP_FLAG, true);
    step(&mut rig, 300);
    let paid = drain_row_payments(&mut rig);
    let vars = rig.api.global_vars();
    assert_eq!(
        vars.get("grWolfcamp1Zerstoert"),
        Some(&1),
        "the alias raised the row's correctly spelled flag"
    );
    assert_eq!(
        paid, 1,
        "the reward row paid its 2,500 XP through the alias, once"
    );

    // Twice: another raise of either spelling pays nothing more.
    run_action(
        &mut rig,
        29005,
        r#"SetRewardFlagTrue { Name = "Wolfcamp1Zerstoert " }"#,
    );
    step(&mut rig, 120);
    let paid = paid + drain_row_payments(&mut rig);
    assert_eq!(
        paid, 1,
        "the reward row latched: the second raise pays nothing"
    );

    // Save and load in the middle: the flags ride the script chunks, the add-on machine is not
    // saved and runs again on the load (RESTORE-01-2); the latched reward event does not fire
    // twice.
    let chunks = rig.api.export_chunks().unwrap();
    let mut api = ScriptApi::new_overlaid(&install, Some(&mod_folder()), 208).unwrap();
    api.set_addon_scripts(vec![(0, "script/p208/restore_rewards.lua".to_string())]);
    api.import_chunks(&chunks).expect("the saved state imports");
    api.run_addon_scripts();
    rig.api = api;
    step(&mut rig, 120);
    let paid = paid + drain_row_payments(&mut rig);
    assert_eq!(
        paid, 1,
        "the load pays nothing again: the reward row's event came back latched"
    );
    assert!(rig.api.errors().is_empty(), "{:?}", rig.api.errors());
}

/// The layer's flag aliases on the other four platforms, on the flag-level host: the
/// misspelled name raised, the row's name comes on; without the layer it never does.
#[test]
fn the_layer_aliases_the_misspelled_names_on_whisper_mulandir_farlorn_and_sharrow() {
    let install = match common::install_root() {
        Some(i) => i,
        None => return,
    };
    let cases: [(&str, &str, &str, &str); 4] = [
        (
            "script/p16/restore_rewards.lua",
            "grFluesterndeStadt1Item2",
            "grFluesterndeStadt2Item2",
            "script/p16/restore_rewards.lua",
        ),
        (
            "script/p19/restore_rewards.lua",
            "grDerPhoenix2Splitter2",
            "grDerPhoenix3Splitter2",
            "script/p19/restore_rewards.lua",
        ),
        (
            "script/p21/restore_rewards.lua",
            "grShardAutum",
            "grShardAutumn",
            "script/p21/restore_rewards.lua",
        ),
        (
            "script/p32/restore_rewards.lua",
            "grKreisSchluss2Tor3",
            "grKreisSchluss3Tor3",
            "script/p32/restore_rewards.lua",
        ),
    ];
    let platforms = [16u32, 19, 21, 32];
    for (case, platform) in cases.iter().zip(platforms) {
        // Without the layer: the misspelled flag comes on, the row's flag never does.
        let Some((mut off, mut world_off)) = host_on(&install, platform, &[]) else {
            continue;
        };
        off.set_global_flag(case.1, true);
        pump_on(&mut off, &mut world_off, 120);
        assert_eq!(
            off.global_vars().get(case.2).copied(),
            None,
            "{}: the row's flag is never raised without the layer",
            case.2
        );

        // With the layer: the alias raises the row's flag, once.
        let Some((mut on, mut world_on)) = host_on(&install, platform, &[case.0]) else {
            continue;
        };
        on.set_global_flag(case.1, true);
        pump_on(&mut on, &mut world_on, 120);
        assert_eq!(
            on.global_vars().get(case.2).copied(),
            Some(1),
            "{}: the alias raised the row's flag",
            case.2
        );
        on.set_global_flag(case.1, true);
        pump_on(&mut on, &mut world_on, 120);
        assert_eq!(
            on.global_vars().get(case.2).copied(),
            Some(1),
            "{}: the alias latched, the second raise changes nothing",
            case.2
        );
        assert!(on.errors().is_empty(), "{:?}", on.errors());
    }
}

/// The XP the reward rows pay on `platform` when the reward flags `raise` come on one after the
/// other, with a save and load after the last one. The hero stands on the flag-level host; other
/// rows of the platform that are true there (their figures are missing) pay in every run alike,
/// so only differences between runs mean something.
fn xp_of_flags(install: &Path, platform: u32, addon: &[&str], raise: &[&str]) -> Option<u64> {
    let (mut api, mut world) = host_on(install, platform, addon)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    world.platform = platform;
    world.xp.catalog = Some(Arc::new(sf_game::experience::XpCatalog::from_database(&db)));
    let units = sf_game::units::UnitCatalog::from_database(&db);
    let avatar = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        Cell::new(40, 40),
    );
    let owner = avatar.owner;
    let slot = world.free_slot()?;
    world.insert(slot, avatar);
    let mut total = 0u64;
    let mut drain = |world: &mut World| {
        for event in world.xp.take_events() {
            if let sf_game::experience::XpEvent::Gained {
                owner: to, amount, ..
            } = event
            {
                if to == owner {
                    total += u64::from(amount);
                }
            }
        }
    };
    pump_on(&mut api, &mut world, 120);
    for name in raise {
        api.set_global_flag(name, true);
        pump_on(&mut api, &mut world, 120);
        drain(&mut world);
    }
    let chunks = api.export_chunks().ok()?;
    let mut loaded = ScriptApi::new_overlaid(install, Some(&mod_folder()), platform).ok()?;
    loaded.set_addon_scripts(
        addon
            .iter()
            .enumerate()
            .map(|(i, k)| (u32::try_from(i).unwrap_or(0), (*k).to_string()))
            .collect(),
    );
    loaded.import_chunks(&chunks).ok()?;
    loaded.run_addon_scripts();
    pump_on(&mut loaded, &mut world, 240);
    drain(&mut world);
    Some(total)
}

/// A platform, its (raised, row) flag names and the rows' XP sum.
type Case<'a> = (u32, Vec<(&'a str, &'a str)>, u64);

/// All 19 pairs, by the XP paid: with the layer the misspelled flags pay their rows' sum, once;
/// raising the correctly spelled flags too, before or after, and a save and load, add nothing.
#[test]
fn the_nineteen_aliases_pay_their_rows_exactly_once() {
    let Some(install) = common::install_root() else {
        return;
    };
    let pairs = |names: &[(&str, &str)]| -> (Vec<String>, Vec<String>) {
        names
            .iter()
            .map(|(wrong, row)| (format!("gr{wrong}"), format!("gr{row}")))
            .unzip()
    };
    let mut p208: Vec<(String, String)> = (1..=5)
        .map(|i| format!("Prinzessin{i}Befreit"))
        .chain((1..=7).map(|i| format!("Wolfcamp{i}Zerstoert")))
        .map(|row| (format!("{row} "), row))
        .collect();
    let p208: Vec<(&str, &str)> = p208
        .iter_mut()
        .map(|(wrong, row)| (wrong.as_str(), row.as_str()))
        .collect();
    let cases: [Case; 5] = [
        (208, p208, 32_500),
        (
            16,
            vec![
                ("FluesterndeStadt1Item2", "FluesterndeStadt2Item2"),
                ("FluesterndeStadt1Item3", "FluesterndeStadt3Item3"),
            ],
            500,
        ),
        (
            19,
            vec![
                ("DerPhoenix2Splitter2", "DerPhoenix3Splitter2"),
                ("DerPhoenix2Splitter3", "DerPhoenix4Splitter3"),
                ("DerPhoenix2Splitter4", "DerPhoenix5Splitter4"),
            ],
            2_400,
        ),
        (21, vec![("ShardAutum", "ShardAutumn")], 400),
        (32, vec![("KreisSchluss2Tor3", "KreisSchluss3Tor3")], 2_000),
    ];
    assert_eq!(cases.iter().map(|c| c.1.len()).sum::<usize>(), 19);
    for (platform, names, sum) in cases {
        let script = format!("script/p{platform}/restore_rewards.lua");
        let addon = [script.as_str()];
        let (wrong, right) = pairs(&names);
        let wrong: Vec<&str> = wrong.iter().map(String::as_str).collect();
        let right: Vec<&str> = right.iter().map(String::as_str).collect();
        let run = |addon: &[&str], raise: &[&str]| {
            xp_of_flags(&install, platform, addon, raise).expect("the host runs")
        };
        let base = run(&[], &wrong);
        assert_eq!(run(&addon, &wrong), base + sum, "platform {platform}");
        let wrong_first: Vec<&str> = wrong.iter().chain(&right).copied().collect();
        let right_first: Vec<&str> = right.iter().chain(&wrong).copied().collect();
        assert_eq!(run(&addon, &wrong_first), base + sum, "platform {platform}");
        assert_eq!(run(&addon, &right_first), base + sum, "platform {platform}");
    }
}

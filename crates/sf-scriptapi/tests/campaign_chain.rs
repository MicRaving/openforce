// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign chain past Liannon (CAMPAIGN-CHAIN): Eloni, Leafshade and the Shiel load as their
//! table-2052 platforms, run their own scripts without a gap, play their opening, save and reload,
//! and the next map reads what the previous one set.
//!
//! Corpus tests: they skip when the install or the unpacked corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::Path;
use std::sync::Arc;

use sf_game::{Cell, Figure, GridPlanner, MapGrid, World};
use sf_scriptapi::cutscene::CutsceneEvent;
use sf_scriptapi::ScriptApi;

fn database(install: &Path) -> sf_data::Database {
    sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap()
}

fn world_of(install: &Path, map: &Path) -> Option<(World, u32, sf_data::Database)> {
    let doc = sf_map::MapDocument::load(map).ok()?;
    let db = database(install);
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(install));
    let platform = sf_game::CampaignTables::from_database(&db)
        .platform_of_map(&map.to_string_lossy())
        .unwrap_or(0);
    world.platform = platform;
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.init_rts(
        &doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db))),
        None,
    );
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    Some((world, platform, db))
}

/// A place for the avatar the scripts wait on (`FigureAlive{Avatar}`, `FigureInRange`): the map
/// has no player yet in a headless test, so a plain avatar figure is put at `at`.
fn avatar_at(world: &mut World, at: Cell) {
    match world.avatar() {
        Some(avatar) => {
            if let Some(f) = world.figure_mut(avatar) {
                f.cell = at;
                f.destination = at;
            }
        }
        None => {
            let slot = world.free_slot().expect("a free figure slot");
            let mut figure = Figure {
                owner: 1,
                cell: at,
                ..Figure::default()
            };
            figure.job.task = sf_game::figure::KIND_AVATAR;
            world.insert(slot, figure);
        }
    }
}

fn load_host(install: &Path, platform: u32, world: &World) -> ScriptApi {
    let mut api = ScriptApi::new(install, platform).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(world));
    assert!(
        api.errors().is_empty(),
        "platform {platform} load errors: {:?}",
        api.errors()
    );
    assert!(
        api.coverage().unbound.is_empty(),
        "platform {platform} unbound names: {:?}",
        api.coverage().unbound
    );
    api
}

/// Tables 2053/2052 and the three maps' chunk-`0x23` portals: Liannon's 1127 leads to Eloni
/// (360,48), Eloni's 1141 to Leafshade (91,142) and Leafshade's 1170 to the Shiel (153,418).
#[test]
fn the_chain_names_eloni_leafshade_and_the_shiel() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let tables = sf_game::CampaignTables::from_database(&database(&install));
    for (portal, platform, cell, path) in [
        (1127u16, 2u32, (360u16, 48u16), "Campaign/002_eloni"),
        (1141, 4, (91, 142), "Campaign/003_leafshade"),
        (1170, 5, (153, 418), "Campaign/004_the_shiel"),
    ] {
        let target = tables.target(portal).expect("a portal row");
        assert_eq!(
            (target.platform, target.x, target.y),
            (platform, cell.0, cell.1),
            "portal {portal}"
        );
        assert_eq!(
            tables.map_file(platform).unwrap().replace('\\', "/"),
            path,
            "platform {platform}"
        );
    }
    // The map file's own platform and its portals, as the shipped bytes name them.
    for (relative, platform, portals) in [
        (
            "map/campaign/002_eloni.map",
            2u32,
            vec![(363u16, 48u16, 90u16, 1140u16), (442, 427, 180, 1141)],
        ),
        (
            "map/campaign/003_leafshade.map",
            4,
            vec![(91, 139, 0, 1142), (463, 235, 90, 1170)],
        ),
        (
            "map/campaign/004_the_shiel.map",
            5,
            vec![
                (472, 301, 270, 1129),
                (156, 418, 90, 1144),
                (60, 275, 90, 1171),
            ],
        ),
    ] {
        let Some(map) = common::corpus_map(relative) else {
            eprintln!("skipped: {relative} not in the corpus");
            continue;
        };
        let (world, found, _) = world_of(&install, &map).expect("the map builds");
        assert_eq!(found, platform, "{relative}'s table-2052 platform");
        let cells: Vec<(u16, u16, u16, u16)> = world
            .portals
            .iter()
            .map(|p| (p.cell.x, p.cell.y, p.angle, p.portal_id))
            .collect();
        assert_eq!(cells, portals, "{relative}'s chunk 0x23");
    }
}

/// Eloni loads as platform 2 with its 152 figures, its scripts run without a gap and its opening
/// quests (26 and 448, p2/n0.lua) begin; the whole machine table exports and imports back.
#[test]
fn eloni_loads_and_runs_its_opening() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/002_eloni.map") else {
        eprintln!("skipped: no corpus");
        return;
    };
    let (mut world, platform, _) = world_of(&install, &map).expect("Eloni builds");
    assert_eq!(platform, 2);
    let placed = map_placements(&world);
    assert_eq!(placed, 152, "002_eloni.map's figure placements");
    avatar_at(&mut world, Cell::new(360, 48));
    let mut api = load_host(&install, platform, &world);
    for _ in 0..400 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    assert!(api.errors().is_empty(), "pump errors: {:?}", api.errors());
    assert!(
        api.warnings().is_empty(),
        "script warnings: {:?}",
        api.warnings()
    );
    let cov = api.coverage();
    assert!(cov.unbound.is_empty(), "unbound: {:?}", cov.unbound);
    assert!(
        cov.unevaluated.is_empty(),
        "unevaluated classes: {:?}",
        cov.unevaluated
    );
    // p2/n0.lua's first one-time event: quest 26 and its subquest 448 become Active.
    assert_eq!(
        api.quest_rows()
            .iter()
            .find(|q| q.quest == 26)
            .map(|q| q.state),
        Some(3)
    );
    assert_eq!(
        api.quest_rows()
            .iter()
            .find(|q| q.quest == 448)
            .map(|q| q.state),
        Some(3)
    );
    assert!(api.fired().len() > 100, "the opening moved machines");

    // A save on Eloni writes its whole machine table and reads it back (SCRIPT-01-T2).
    assert!(
        api.unmapped_classes().is_empty(),
        "{:?}",
        api.unmapped_classes()
    );
    let chunks = api.export_chunks().expect("Eloni exports its script state");
    let mut restored = ScriptApi::new(&install, platform).expect("a fresh host");
    restored.import_chunks(&chunks).expect("Eloni imports");
    assert_eq!(
        restored.model().machines.len(),
        api.model().machines.len(),
        "Eloni's restored machine table"
    );
}

/// Leafshade loads as platform 4; its map script begins, and the lookout-goblin scene (a player
/// figure within 8 of (171,214), CUTSCENE-01-13) plays its lines and camera flights.
/// The figures the map placed: every live figure except the tower crews the engine adds for
/// the map's towers at start (RTS-01-40; the start save holds them from the first tick).
fn map_placements(world: &World) -> usize {
    world
        .figures()
        .filter(|(_, f)| !f.is_free() && f.flags & sf_game::figure::figure_flags::TOWER == 0)
        .count()
}

#[test]
fn leafshade_loads_and_plays_its_lookout_scene() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/003_leafshade.map") else {
        eprintln!("skipped: no corpus");
        return;
    };
    let (mut world, platform, _) = world_of(&install, &map).expect("Leafshade builds");
    assert_eq!(platform, 4);
    let placed = map_placements(&world);
    assert_eq!(placed, 222, "003_leafshade.map's figure placements");
    avatar_at(&mut world, Cell::new(171, 214));
    let mut api = load_host(&install, platform, &world);
    let mut begins = 0;
    let mut ends = 0;
    let mut lines = 0;
    for _ in 0..1600 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
        for e in api.take_cutscene_events() {
            match e {
                CutsceneEvent::Begin { .. } => begins += 1,
                CutsceneEvent::End { .. } => ends += 1,
                CutsceneEvent::Line(_) => lines += 1,
                CutsceneEvent::Camera(_) => {}
            }
        }
        if begins > 0 && ends > 0 {
            break;
        }
    }
    assert!(begins >= 1, "the lookout-goblin scene began");
    assert!(ends >= 1, "and ended");
    assert!(lines >= 2, "its two lines played: {lines}");
    assert!(api.errors().is_empty(), "{:?}", api.errors());
    assert!(
        api.coverage().unbound.is_empty(),
        "{:?}",
        api.coverage().unbound
    );
    assert!(
        api.unmapped_classes().is_empty(),
        "{:?}",
        api.unmapped_classes()
    );
    api.export_chunks()
        .expect("Leafshade exports its script state");
}

/// The Shiel loads as platform 5 with 260 figures; its scripts run, and its whole machine table
/// saves and loads. The map's classes (`PlayerHasResource`, `SetObject`, `ChangeBuildingOwner`,
/// `SetMinimapAlert`, `FigureHoldPosition`, `TransferResource`) have save layouts.
#[test]
fn the_shiel_loads_and_its_script_state_round_trips() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/004_the_shiel.map") else {
        eprintln!("skipped: no corpus");
        return;
    };
    let (mut world, platform, _) = world_of(&install, &map).expect("the Shiel builds");
    assert_eq!(platform, 5);
    let placed = map_placements(&world);
    assert_eq!(placed, 260, "004_the_shiel.map's figure placements");
    avatar_at(&mut world, Cell::new(153, 418));
    let mut api = load_host(&install, platform, &world);
    for _ in 0..1400 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    assert!(api.errors().is_empty(), "pump errors: {:?}", api.errors());
    assert!(
        api.coverage().unbound.is_empty(),
        "{:?}",
        api.coverage().unbound
    );
    assert!(
        api.coverage().unevaluated.is_empty(),
        "{:?}",
        api.coverage().unevaluated
    );
    // Before the save layouts the export failed at CGdsSetObject (CAMPAIGN-CHAIN's gap table).
    assert!(
        api.unmapped_classes().is_empty(),
        "classes without a save layout: {:?}",
        api.unmapped_classes()
    );
    let chunks = api
        .export_chunks()
        .expect("the Shiel exports its script state");
    let mut restored = ScriptApi::new(&install, platform).expect("a fresh host");
    restored.import_chunks(&chunks).expect("the Shiel imports");
    assert_eq!(
        restored.model().machines.len(),
        api.model().machines.len(),
        "the Shiel's restored machine table"
    );
    // The player database that crosses the map change carries the same state.
    let player = api.export_player_state();
    assert!(!player.quests.rows.is_empty(), "the quest book travels");
    assert!(!player.vars.rows.is_empty(), "the variables travel");
}

/// A global flag set on Liannon is read on Eloni: the carried variable table goes into the new
/// platform before its scripts run, and the map's own `Liannon solven` event reads the carried
/// quest book (p2/n0.lua: quest 262 Active -> solve 262 and 14). Without the carry neither is
/// there.
#[test]
fn a_flag_set_on_liannon_is_read_on_eloni() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let (Some(liannon), Some(eloni)) = (
        common::corpus_map("map/campaign/001_liannon.map"),
        common::corpus_map("map/campaign/002_eloni.map"),
    ) else {
        eprintln!("skipped: no corpus");
        return;
    };
    // Liannon's portal quest sets `Q16PortalGoblinsDead` (p1/n0.lua); the helper writes `gf` +
    // the name. Set it as the script would, after the map is running.
    let (mut liannon_world, _, _) = world_of(&install, &liannon).expect("Liannon builds");
    let mut liannon_api = load_host(&install, 1, &liannon_world);
    for _ in 0..20 {
        liannon_world.step(&mut GridPlanner);
        liannon_api.pump(&mut liannon_world);
    }
    liannon_api.set_global_flag("gfQ16PortalGoblinsDead", true);
    let mut player = liannon_api.export_player_state();
    assert!(player
        .vars
        .rows
        .iter()
        .any(|r| r.name == "gfQ16PortalGoblinsDead"));
    // Liannon's main quest 262 is Active when the player leaves (p1/n0.lua begins it); the
    // carried quest book names it, as a save would.
    player.quests.rows.push(sf_gamesave::scripts::QuestRow {
        player: 1,
        quest: 262,
        state: 3,
        counter: 0,
        order: player.quests.head as u16,
        spare: 0,
    });
    player.quests.head += 1;

    // The new platform: import the player database before the map's scripts run, as
    // `Shell::begin_travel`/`build_game` do (CAMPAIGN-01-12).
    let (mut world, platform, _) = world_of(&install, &eloni).expect("Eloni builds");
    avatar_at(&mut world, Cell::new(360, 48));
    let mut api = load_host(&install, platform, &world);
    api.import_player_state(&player);
    assert_eq!(
        api.global_flag("gfQ16PortalGoblinsDead"),
        Some(1),
        "the carried flag is in Eloni's variable table before its scripts run"
    );
    for _ in 0..200 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    assert!(api.errors().is_empty(), "{:?}", api.errors());
    assert_eq!(
        api.global_flag("gfQ16PortalGoblinsDead"),
        Some(1),
        "Eloni's opening kept the carried flag"
    );
    // p2/n0.lua's `Liannon solven`: quest 262 was Active, so Eloni solves it (state 4).
    assert_eq!(
        api.quest_rows()
            .iter()
            .find(|q| q.quest == 262)
            .map(|q| q.state),
        Some(4),
        "Eloni's own event read the carried quest"
    );

    // Control: a fresh Eloni host without the carried state has neither.
    let (mut plain_world, plain_platform, _) = world_of(&install, &eloni).expect("Eloni builds");
    avatar_at(&mut plain_world, Cell::new(360, 48));
    let mut plain = load_host(&install, plain_platform, &plain_world);
    for _ in 0..200 {
        plain_world.step(&mut GridPlanner);
        plain.pump(&mut plain_world);
    }
    assert_eq!(plain.global_flag("gfQ16PortalGoblinsDead"), None);
    assert_ne!(
        plain
            .quest_rows()
            .iter()
            .find(|q| q.quest == 262)
            .map(|q| q.state),
        Some(4)
    );
}

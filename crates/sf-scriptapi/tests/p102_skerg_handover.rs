// SPDX-License-Identifier: GPL-3.0-or-later
//! Stormcleaver Rocks (p102): when Hulu's dialog ends the Skerg village is handed to the player.
//!
//! `script/P102/n0.lua` (the "Übergabe der Orkgebäude" block) waits for the global flag
//! `DialogHuluEnded` and then runs seven `ChangeBuildingOwner{X, Y}` calls. The cells it names are
//! the editor objects' rotation points, which need not be the cell our building table keeps, so
//! the action finds the building at the cell and, when that cell is free, walks out to five cells
//! (SCRIPT-01-62). Skips when the install or the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::figure::Figure;
use sf_game::{Cell, GridPlanner, MapGrid, World};
use sf_scriptapi::ScriptApi;

/// The cells `n0.lua` names, in its order.
const NAMED: [Cell; 7] = [
    Cell::new(352, 106),
    Cell::new(350, 115),
    Cell::new(360, 115),
    Cell::new(362, 105),
    Cell::new(364, 127),
    Cell::new(351, 127),
    Cell::new(353, 143),
];

/// The building the player must own after the hand-over: one per named cell.
const EXPECTED: [Cell; 7] = [
    Cell::new(352, 109),
    Cell::new(353, 114),
    Cell::new(360, 113),
    Cell::new(360, 106),
    Cell::new(363, 122),
    Cell::new(353, 125),
    Cell::new(352, 145),
];

fn start() -> Option<(World, ScriptApi)> {
    start_with_avatar(false)
}

/// The same world, optionally with the avatar the campaign app creates: the framework's
/// `OnPlatformOneTimeEvent` starts its conditions with `FigureAlive{NpcId = Avatar}`
/// (`GdsGlobalEventSystem.lua`), so an event of that kind needs one.
fn start_with_avatar(with_avatar: bool) -> Option<(World, ScriptApi)> {
    let install = common::install_root()?;
    let map = common::corpus_map("map/campaign2/P102_Stormcleaver_Rocks.map")?;
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(&install));
    let platform = sf_game::CampaignTables::from_database(&db)
        .platform_of_map(&map.to_string_lossy())
        .unwrap_or(0);
    assert_eq!(platform, 102, "the campaign table names this map");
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
    if with_avatar {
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
    }
    let mut api = ScriptApi::new(&install, platform).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    Some((world, api))
}

fn owner_at(world: &World, cell: Cell) -> Option<u16> {
    world
        .rts
        .records
        .values()
        .find(|r| r.cell == cell)
        .map(|r| r.owner)
        .or_else(|| {
            world
                .buildings
                .iter()
                .find(|(_, b)| b.cell == cell)
                .map(|(_, b)| b.owner)
        })
}

fn run(world: &mut World, api: &mut ScriptApi, ticks: u64) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
        api.pump(world);
        api.take_cutscene_events();
    }
}

/// The hand-over: Hulu's dialog ends, the seven named cells find their buildings.
#[test]
fn hulus_dialog_hands_the_skerg_village_to_the_player() {
    let Some((mut world, mut api)) = start() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    run(&mut world, &mut api, 40);
    let before: Vec<_> = EXPECTED.iter().map(|&c| owner_at(&world, c)).collect();
    eprintln!("before: {before:?}");
    for cell in NAMED {
        eprintln!(
            "named {cell:?} -> building at {:?}",
            world
                .rts
                .records
                .values()
                .filter(|r| { r.cell.x.abs_diff(cell.x).max(r.cell.y.abs_diff(cell.y)) <= 5 })
                .map(|r| (r.cell, r.owner, r.kind))
                .collect::<Vec<_>>()
        );
    }
    assert!(
        before.iter().all(|o| *o == Some(0)),
        "the village starts neutral: {before:?}"
    );

    // The village's orks: map-placed clan-8 figures of race 193 (units 781/1535), members of no
    // hut's crew list, so the hand-over leaves them as they are (SCRIPT-01-71: 0x006D8B00 moves
    // only the crew figure with the tower's flag 0x20000).
    let orks: Vec<(u16, Figure)> = world
        .figures()
        .filter(|(_, f)| {
            f.clan == 8 && f.cell.x.abs_diff(355) <= 10 && f.cell.y.abs_diff(118) <= 12
        })
        .map(|(slot, f)| (slot, f.clone()))
        .collect();
    assert_eq!(orks.len(), 7, "the Skerg village holds seven clan-8 orks");
    let figure_owners: std::collections::BTreeMap<u16, u16> = world
        .figures()
        .filter(|(_, f)| !f.is_free())
        .map(|(slot, f)| (slot, f.owner))
        .collect();

    // Hulu's dialog (`script/P102/n5461.lua`) sets this flag when it ends.
    api.set_global_flag("gfDialogHuluEnded", true);
    run(&mut world, &mut api, 250);

    let after: Vec<_> = EXPECTED.iter().map(|&c| owner_at(&world, c)).collect();
    eprintln!("after: {after:?}");
    assert!(
        after.iter().all(|o| *o == Some(1)),
        "n0.lua's seven ChangeBuildingOwner calls hand every village building to the player: \
         {after:?}"
    );
    // The orks keep their owner - and every figure that lives through the hand-over keeps the
    // owner it had: none of the seven huts is a tower kind, so the handler finds no shooter to
    // move (SCRIPT-01-71).
    for (slot, owner) in &figure_owners {
        if let Some(f) = world.figure(*slot) {
            if f.is_free() {
                continue;
            }
            assert_eq!(
                f.owner, *owner,
                "the hand-over changes no figure's owner (slot {slot})"
            );
        }
    }
    for (slot, before) in &orks {
        let after = world.figure(*slot).expect("the ork is still there");
        assert_eq!(after.owner, 0, "a village ork keeps owner 0");
        assert_eq!(
            (
                after.clan,
                after.race,
                after.building,
                after.master,
                after.flags,
                after.job.id,
                after.job.task,
            ),
            (
                before.clan,
                before.race,
                before.building,
                before.master,
                before.flags,
                before.job.id,
                before.job.task,
            ),
            "the hand-over changes nothing about the ork's side or job"
        );
        assert_eq!(&after.hate, &before.hate, "nor about its fights");
    }
    // The five-cell walk does not reach further: every other building of the map stays neutral.
    let strangers: Vec<_> = world
        .rts
        .records
        .values()
        .filter(|r| !EXPECTED.contains(&r.cell) && r.owner != 0)
        .map(|r| (r.cell, r.owner))
        .collect();
    assert!(
        strangers.is_empty(),
        "a building outside the named cells took a new owner: {strangers:?}"
    );
}

/// The way a village's figures *do* change hands: `ChangeFigureOwner` (`GdsActions.lua:186-199`,
/// command 0xFD0 -> 0x006FCB0F). P102 `n0.lua:140-154` gives the two Skergs (npc 5567, 5568) to
/// the player when `DialogStartEnded` fires - the action a map uses when it wants figures to join,
/// as opposed to the building hand-over, which moves none (the row above).
#[test]
fn the_scripts_two_skergs_join_the_player_through_change_figure_owner() {
    let Some((mut world, mut api)) = start_with_avatar(true) else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    run(&mut world, &mut api, 40);
    let npcs = [5567u32, 5568];
    let before: Vec<(u16, Figure)> = npcs
        .iter()
        .filter_map(|&npc| {
            world
                .figures()
                .find(|(_, f)| f.npc_id == npc)
                .map(|(slot, f)| (slot, f.clone()))
        })
        .collect();
    assert_eq!(before.len(), 2, "the map places both Skergs");
    assert!(
        before.iter().all(|(_, f)| f.owner == 0),
        "they start neutral"
    );
    assert!(
        before.iter().all(|(_, f)| f.clan == 0),
        "and belong to no clan yet"
    );

    // The arena cutscene's end (`n0.lua:141-153`: `IsGlobalFlagTrue{DialogStartEnded}`). The
    // platform machine plays the `HelpSkergs` cutscene first (t27-t897 with the avatar present);
    // the event is evaluated after it, so the run must outlast the cutscene.
    api.set_global_flag("gfDialogStartEnded", true);
    run(&mut world, &mut api, 1200);

    for (slot, before) in &before {
        let after = world.figure(*slot).expect("the Skerg is still there");
        assert_eq!(
            after.owner, 1,
            "ChangeFigureOwner gives the figure to the player"
        );
        assert_ne!(
            after.clan, 0,
            "and the player's clan (0x006FCB0F's 0x1C write)"
        );
        assert_eq!(
            (after.race, after.unit_id),
            (before.race, before.unit_id),
            "the owner change does not change what the figure is"
        );
    }
}

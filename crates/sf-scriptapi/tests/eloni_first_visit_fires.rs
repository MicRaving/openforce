// SPDX-License-Identifier: GPL-3.0-or-later
//! D4 (OWNER-3): the spawn machine's fires on Eloni's first visit against the original's trace
//! (`GDS-L.jsonl`, arrival record 28569): per spawn group the number of fires and the tick of the
//! first one. Heavy: `cargo test -p sf-scriptapi --test eloni_first_visit_fires -- --ignored
//! --nocapture`. The numbers of the original are read by `tools/trace/gds_decode.py`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use sf_game::figure::figure_flags;
use sf_game::{Cell, GridPlanner, MapGrid, World};
use sf_scriptapi::ScriptApi;

fn world_of(install: &std::path::Path, map: &std::path::Path) -> Option<(World, u32)> {
    let doc = sf_map::MapDocument::load(map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(install));
    let platform = sf_game::CampaignTables::from_database(&db)
        .platform_of_map(&map.to_string_lossy())
        .unwrap_or(0);
    world.platform = platform;
    world.footprints = Some(Arc::new(footprints.clone()));
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.init_rts(
        &doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db))),
        Some(Arc::new(footprints)),
    );
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    Some((world, platform))
}

fn avatar_at(world: &mut World, at: Cell) {
    let slot = world.free_slot().expect("a free figure slot");
    let units = world.units.clone().unwrap();
    let mut hero = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        at,
    );
    hero.cell = at;
    hero.destination = at;
    hero.owner = 1;
    world.insert(slot, hero);
    world.start_idle(slot);
}

fn hostile(world: &World) -> BTreeMap<u8, u32> {
    let mut out = BTreeMap::new();
    for (_, f) in world.figures() {
        if !f.is_free() && !f.has_flag(figure_flags::DEAD) && f.owner != 1 {
            *out.entry(f.clan).or_insert(0) += 1;
        }
    }
    out
}

#[test]
#[ignore = "heavy: Eloni, 40 game minutes"]
fn eloni_spawn_fires_per_group_on_a_first_visit() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install absent");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/002_eloni.map") else {
        eprintln!("skipped: Eloni absent");
        return;
    };
    let (mut world, platform) = world_of(&install, &map).expect("Eloni builds");
    avatar_at(&mut world, Cell::new(360, 48));
    let mut api = ScriptApi::new(&install, platform).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    let span: u32 = std::env::var("ELONI_TICKS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3200);
    // CLAIM_AT: stamp the monument claim's timer n ticks in (the original: +2720 against the
    // platform init at +1695 = 1025 after the load), as the claim script does.
    let claim: Option<u32> = std::env::var("CLAIM_AT").ok().and_then(|v| v.parse().ok());
    for t in 0..span {
        if claim == Some(t) {
            api.set_global_flag("gtEloniMonumentClaimedTimer", true);
        }
        world.step(&mut GridPlanner);
        api.pump(&mut world);
        if t % 2000 == 0 {
            println!("t{t} hostile per clan {:?}", hostile(&world));
        }
    }
    // The platform machine (`GdsStateSystem.lua:154-185`): the flag is seen, the timer stamped,
    // 20 ticks later the init actions run and the flag is cleared. The original on Eloni's first
    // visit (GDS-L): timer stamp at +1697, flag cleared +1717, the fire one tick later; ours.
    for f in api.fired() {
        if f.transition.contains("DeferredPlatformInit") || f.transition.contains("Transition_1 ") {
            println!("PLATFORM fire t{} npc {} {}", f.tick, f.npc, f.transition);
        }
    }
    let mut per: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for f in api.fired() {
        if f.transition.to_uppercase().contains("SPAWNGROUP") {
            per.entry(f.transition.clone()).or_default().push(f.tick);
        }
    }
    for (name, ticks) in per.iter().filter(|(n, _)| n.contains("SpawnUnit")) {
        println!(
            "SUCCESS {name}: {} {:?}",
            ticks.len(),
            &ticks[..ticks.len().min(6)]
        );
    }
    for (name, ticks) in &per {
        println!(
            "{name}: {} first {:?}",
            ticks.len(),
            &ticks[..ticks.len().min(4)]
        );
    }
    println!("total {}", per.values().map(Vec::len).sum::<usize>());
    println!("hostile at end {:?}", hostile(&world));

    // The original (GDS-L record 28569, Eloni's first visit; the timers `ntRtsSpawnTimer<g>_<j>`
    // are stamped at +1695 and the groups' first entries come after): the first entry of a
    // group's `IDLE -> SpawnGroup` transition and the gap to the next one, in ticks.
    // group: (first, gap) - the original's 1999 - 1695 = 304 and 304; 2299 - 1695 and 603; ...
    let original: [(u32, u64, u64); 5] = [
        (16, 304, 304),
        (15, 604, 603),
        (13, 902, 919),
        (7, 1503, 1502),
        (8, 1506, 1502),
    ];
    for (group, first, gap) in original {
        let name =
            format!("RtsSpawnSystem - Transition - ToSpawnGroup{group}_1 - IDLE - SpawnGroup");
        let ticks = per
            .get(&name)
            .unwrap_or_else(|| panic!("{name} never fired"));
        assert!(
            ticks[0].abs_diff(first) <= 4,
            "group {group}: first {} vs the original's {first}",
            ticks[0]
        );
        assert!(
            ticks[1].abs_diff(ticks[0]).abs_diff(gap) <= 6,
            "group {group}: gap {} vs the original's {gap}",
            ticks[1].abs_diff(ticks[0])
        );
    }
}

#[test]
#[ignore = "probe: which races of Eloni's neutral and clan figures carry the enemy-building bit"]
fn eloni_creep_races_and_the_enemy_building_bit() {
    let Some(install) = common::install_root() else {
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/002_eloni.map") else {
        return;
    };
    let (world, _) = world_of(&install, &map).expect("Eloni builds");
    let mut seen: BTreeMap<(u8, u8), u32> = BTreeMap::new();
    for (_, f) in world.figures() {
        if f.is_free() || f.owner == 1 {
            continue;
        }
        let flags = world.units.as_ref().map_or(0, |u| u.race_flags(f.race));
        *seen
            .entry((f.race, flags & sf_game::race::flags::ATTACKS_BUILDINGS))
            .or_default() += 1;
    }
    println!("(race, attacks-buildings bit) -> figures: {seen:?}");
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The headless world test (`SF2-WORLD-TEST`): `p300_westguard` of the Gold install is loaded, its
//! entity counts are checked against the map's own chunks, 600 steps (one minute) run with no
//! commands and the world must not change; a second run must hash identically at every checkpoint.
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf2_data::layers::LayerStack;
use sf2_game::{
    Command, EntityClass, Layer, LoadError, PathOutcome, Product, World, NODE_FREE, TICK_MS,
};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

pub(crate) struct Fixture {
    pub(crate) image: Vec<u8>,
    pub(crate) stack: LayerStack,
}

/// Shadow Wars plays on Gold: the stack is Gold's own (base and Dragon Storm's layer), not the
/// newest release's (`SF2-PRODUCTS-CAMPAIGNS`, owner decision 2026-12-02).
pub(crate) fn fixture() -> Option<Fixture> {
    let install = install()?;
    let installs = Installs::with_roots(Some(install), None, None);
    let mount = installs
        .open_campaign(Campaign::ShadowWars)
        .expect("the Gold install mounts");
    let key = mount
        .mount()
        .keys()
        .into_iter()
        .find(|key| {
            key.to_ascii_lowercase()
                .replace('\\', "/")
                .ends_with("/p300_westguard.map")
        })?
        .to_owned();
    let image = mount.read(&key).expect("the map image");
    let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
    Some(Fixture { image, stack })
}

pub(crate) fn load(fixture: &Fixture) -> World {
    let map = sf2_map::Map::parse(&fixture.image).expect("the map parses");
    World::load(&map, &fixture.stack, Product::Gold).expect("the world loads")
}

#[test]
fn a_world_loads_on_its_own_products_stack_and_refuses_a_foreign_one() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let world = load(&fixture);
    assert_eq!(world.product(), Product::Gold);
    assert_eq!(world.layers(), [Layer::Base, Layer::Addon1]);
    assert_eq!(world.db_records(), fixture.stack.len());
    let map = sf2_map::Map::parse(&fixture.image).unwrap();
    // Faith in Destiny's stack holds layers Gold does not mount (`SF2-PRODUCTS-PRODUCTS`).
    if let Ok(fid) = Installs::from_env().open(Product::FaithInDestiny) {
        let stack = LayerStack::from_mount(&fid).expect("the FiD layers stack");
        let wrong = World::load(&map, &stack, Product::Gold);
        assert!(matches!(wrong, Err(LoadError::Stack(_))), "{wrong:?}");
    }
    let bare = World::load_bare(&map, Product::Gold).unwrap();
    assert!(bare.layers().is_empty());
    assert_eq!(bare.entities().len(), world.entities().len());
}

#[test]
fn a_vanished_entity_leaves_the_world_and_a_tag_finds_only_the_living() {
    let Some(fixture) = fixture() else {
        return;
    };
    let mut world = load(&fixture);
    let tagged = world
        .entities()
        .iter()
        .find(|e| e.tag.is_some())
        .expect("a tagged entity");
    let tag = tagged.tag.clone().unwrap();
    let before = world.entities_tagged(&tag).count();
    assert!(before >= 1);
    assert_eq!(world.living_tagged(&tag).count(), before);
    let hash = world.state_hash();
    assert_eq!(world.remove_tagged(&tag), before);
    assert_eq!(world.living_tagged(&tag).count(), 0);
    assert_eq!(world.entities_tagged(&tag).count(), before, "records stay");
    assert_eq!(world.remove_tagged(&tag), 0, "a second vanish does nothing");
    assert_eq!(world.remove_tagged("no such tag"), 0);
    assert_ne!(world.state_hash(), hash, "a removal is simulation state");
    for (index, entity) in world.entities().iter().enumerate() {
        assert_eq!(entity.id.0 as usize, index, "ids never shift");
    }
}

#[test]
fn the_worlds_entities_equal_the_maps_chunks() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let map = sf2_map::Map::parse(&fixture.image).unwrap();
    let world = load(&fixture);
    let count = |id: u16| -> usize {
        map.chunk(id).map_or(0, |chunk| match id {
            1001 => sf2_map::Objects::parse(chunk.raw())
                .unwrap()
                .objects()
                .len(),
            1007 => sf2_map::Figures::parse(chunk.raw())
                .unwrap()
                .figures()
                .len(),
            1006 => sf2_map::Buildings::parse(chunk.raw())
                .unwrap()
                .buildings()
                .len(),
            1012 => sf2_map::Portals::parse(chunk.raw())
                .unwrap()
                .portals()
                .len(),
            _ => 0,
        })
    };
    assert_eq!(world.count(EntityClass::Object), count(1001));
    assert_eq!(world.count(EntityClass::Figure), count(1007));
    assert_eq!(world.count(EntityClass::Building), count(1006));
    assert_eq!(world.count(EntityClass::Portal), count(1012));
    assert_eq!(
        world.entities().len(),
        count(1001) + count(1007) + count(1006) + count(1012)
    );
    assert!(world.count(EntityClass::Object) > 1000, "a populated map");
    // Ids are the position in the list.
    for (index, entity) in world.entities().iter().enumerate() {
        assert_eq!(entity.id.0 as usize, index);
    }
    let players = sf2_map::Players::parse(map.chunk(3000).unwrap().raw()).unwrap();
    assert_eq!(world.players().len(), players.players().len());
    let teams = sf2_map::Teams::parse(map.chunk(9000).unwrap().raw()).unwrap();
    let clan = &teams.teams()[0];
    assert_eq!(world.clan(), clan.name());
    assert_eq!(world.teams().len(), clan.entries().len());
    assert!(!world.teams().is_empty());
    let record = sf2_map::WorldRecord::parse(map.chunk(1000).unwrap().raw()).unwrap();
    assert_eq!(world.width(), u32::from(record.width()));
    assert_eq!(world.height(), u32::from(record.height()));
    assert!(world.db_records() > 0);
}

#[test]
fn objects_stand_at_the_ground_plus_their_offset() {
    let Some(fixture) = fixture() else {
        return;
    };
    let world = load(&fixture);
    let mut checked = 0usize;
    let mut near = 0usize;
    for entity in world
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Object)
    {
        let ground = entity.ground.expect("a finite position");
        checked += 1;
        // y = height + offset: the offset is what the record keeps above the ground.
        assert!((entity.position[1] - (ground + entity.offset)).abs() < 1e-3);
        if entity.offset.abs() < 200.0 {
            near += 1;
        }
    }
    assert!(checked > 0);
    assert_eq!(
        near, checked,
        "no object floats absurdly far from the ground"
    );
}

#[test]
fn the_derived_blocking_grid_matches_the_stored_one() {
    let Some(fixture) = fixture() else {
        return;
    };
    let world = load(&fixture);
    let (same, total) = world.blocking_agreement();
    assert_eq!(total, (world.width() * world.height()) as usize);
    // 106 of 112 maps agree exactly (`SF2-WORLD-BLOCK`); the rest differ on 774 cells in all.
    assert!(same + 800 >= total, "{same} of {total} cells agree");
    assert!(world.blocking().blocked_count() > 0);
    let nodes = world.nodes();
    assert_eq!(nodes.width(), world.width() * 2);
    assert_eq!(nodes.height(), world.height() * 2);
    // A blocked cell's four nodes are blocked.
    let cell = (0..world.height())
        .flat_map(|y| (0..world.width()).map(move |x| (x, y)))
        .find(|(x, y)| world.blocking().is_blocked(*x, *y) == Some(true))
        .unwrap();
    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        assert_eq!(
            nodes.state(cell.0 * 2 + dx, cell.1 * 2 + dy),
            Some(sf2_game::NODE_BLOCKED)
        );
    }
}

#[test]
fn flying_height_never_lies_below_the_ground() {
    let Some(fixture) = fixture() else {
        return;
    };
    let world = load(&fixture);
    let terrain = world.terrain().unwrap();
    for (x, y) in [
        (0, 0),
        (100, 100),
        (255, 255),
        (world.width() - 1, world.height() - 1),
    ] {
        let ground = terrain.sample(x, y).unwrap();
        let flying = world.flying_height(x, y).unwrap();
        assert!(flying >= ground, "({x},{y}) {flying} < {ground}");
    }
}

#[test]
fn six_hundred_empty_steps_change_nothing_and_replay_identically() {
    let Some(fixture) = fixture() else {
        return;
    };
    let mut first = load(&fixture);
    let mut second = load(&fixture);
    assert_eq!(first.state_hash(), second.state_hash());
    let content = first.content_hash();
    let start_state = first.state_hash();
    assert_eq!(first.tick(), 0);
    for step in 1..=600u64 {
        first.step();
        second.step();
        if step % 100 == 0 {
            assert_eq!(first.state_hash(), second.state_hash(), "step {step}");
        }
    }
    assert_eq!(first.tick(), 600);
    assert_eq!(first.time_ms(), 600 * u64::from(TICK_MS));
    assert_eq!(first.time_ms(), 60_000);
    // Nothing but the counter moved.
    assert_eq!(first.content_hash(), content);
    assert_ne!(
        first.state_hash(),
        start_state,
        "the tick counter is part of the state"
    );
    assert_eq!(first.rng(), second.rng());
    assert_eq!(first.applied_commands(), 0);
    assert!(first.path_results().is_empty());
}

#[test]
fn a_path_request_is_answered_through_the_command_queue() {
    let Some(fixture) = fixture() else {
        return;
    };
    let mut world = load(&fixture);
    // Find a run of 12 free nodes in one row: a straight path of 12 nodes must come back.
    let nodes = world.nodes();
    let mut found = None;
    'rows: for y in 0..nodes.height() {
        let mut run = 0u32;
        for x in 0..nodes.width() {
            if nodes.state(x, y) == Some(NODE_FREE) {
                run += 1;
                if run == 12 {
                    found = Some((x - 11, y));
                    break 'rows;
                }
            } else {
                run = 0;
            }
        }
    }
    let (x, y) = found.expect("a free run");
    world.push_command(Command::Nop);
    world.push_command(Command::RequestPath {
        start: (x, y),
        goal: (x + 11, y),
        min_state: NODE_FREE,
    });
    assert_eq!(world.queued_commands(), 2);
    world.step();
    assert_eq!(world.queued_commands(), 0);
    assert_eq!(world.applied_commands(), 2);
    let result = world.path_results().get(&0).expect("answered in one tick");
    let PathOutcome::Found(path) = result else {
        panic!("a path");
    };
    assert_eq!(path.len(), 12);
    assert_eq!(world.pending_paths(), 0);
}

// ---- placed figures become real units (sf2worldload2) --------------------------------------------

/// Every map of the Gold install: `(key, bytes)`.
fn all_maps() -> Option<Vec<(String, Vec<u8>)>> {
    let install = install()?;
    let installs = Installs::with_roots(Some(install), None, None);
    let mount = installs
        .open_campaign(Campaign::ShadowWars)
        .expect("the Gold install mounts");
    let mut out = Vec::new();
    for key in mount.mount().keys() {
        if key.to_ascii_lowercase().ends_with(".map") {
            if let Ok(image) = mount.read(key) {
                out.push((key.to_owned(), image));
            }
        }
    }
    Some(out)
}

#[test]
fn every_team_byte_of_a_figure_and_a_building_is_a_team_of_its_own_map() {
    // SF2-MAP-FIGURES / SF2-MAP-BUILDINGS: the figure tail's byte at +0xc9 and the building's
    // variant are `kind`s of the map's clan table; all 21,040 and 2,174 records of all 112 maps.
    let Some(maps) = all_maps() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let (mut figures, mut buildings, mut maps_seen) = (0usize, 0usize, 0usize);
    for (key, image) in &maps {
        let Ok(map) = sf2_map::Map::parse(image) else {
            continue;
        };
        let Some(teams) = map.chunk(9000) else {
            continue;
        };
        let teams = sf2_map::Teams::parse(teams.raw()).expect("teams");
        let kinds: std::collections::BTreeSet<u8> = teams.teams()[0]
            .entries()
            .iter()
            .map(sf2_map::TeamEntry::kind)
            .collect();
        maps_seen += 1;
        if let Some(chunk) = map.chunk(1007) {
            for figure in sf2_map::Figures::parse(chunk.raw())
                .expect("figures")
                .figures()
            {
                assert!(
                    kinds.contains(&figure.tail().team()),
                    "{key}: figure team {} is not in {kinds:?}",
                    figure.tail().team()
                );
                figures += 1;
            }
        }
        if let Some(chunk) = map.chunk(1006) {
            for building in sf2_map::Buildings::parse(chunk.raw())
                .expect("buildings")
                .buildings()
            {
                assert!(
                    kinds.contains(&building.team()),
                    "{key}: building team {} is not in {kinds:?}",
                    building.team()
                );
                buildings += 1;
            }
        }
    }
    eprintln!("{maps_seen} map files: {figures} figures, {buildings} buildings, all teams known");
    assert!(figures >= 21_040 && buildings >= 2_174);
}

#[test]
fn every_campaign_map_links_its_human_as_slot_one_and_names_one_human_player() {
    // SF2-WORLD-AVATAR: HUMAN_SLOT. Counted on the campaign maps only (the skirmish and arena
    // maps carry their own rosters).
    let Some(maps) = all_maps() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mut campaign = 0usize;
    for (key, image) in &maps {
        let lower = key.to_ascii_lowercase().replace('\\', "/");
        if !lower.contains("/campaign/p3") {
            continue;
        }
        let map = sf2_map::Map::parse(image).expect("map");
        let world = World::load_bare(&map, Product::Gold).expect("world");
        let humans = world.human_players();
        assert_eq!(humans, vec!["pl_Human"], "{key}: {humans:?}");
        campaign += 1;
    }
    assert!(campaign >= 10, "{campaign} campaign maps");
}

#[test]
fn placed_figures_carry_unit_level_team_owner_and_stats() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let world = load(&fixture);
    let by_tag = |tag: &str| {
        world
            .entities_tagged(tag)
            .next()
            .unwrap_or_else(|| panic!("no entity tagged {tag}"))
    };
    // A Siebenburg guard: unit 311 of the NPC table, level 12, team 5 -> the player tm_Siebenburg
    // links (the clan table of chunk 9000).
    let guard = by_tag("WacheSiebenburg68");
    assert_eq!(
        guard.unit,
        Some(sf2_game::UnitRef {
            id: 311,
            category: 1
        })
    );
    assert_eq!((guard.kind, guard.level, guard.team), (311, 12, Some(5)));
    assert_eq!(guard.owner.as_deref(), Some("pl_Siebenburg"));
    assert_eq!(guard.stats.as_ref().expect("stats").level, 12);
    // A creep wolf is on tm_Creep, which links no player: no owner, but the same stats rule.
    let wolf = by_tag("LVL15Wolf02");
    assert_eq!(
        (wolf.level, wolf.team, wolf.owner.as_deref()),
        (15, Some(3), None)
    );
    assert_eq!(wolf.stats.as_ref().expect("stats").level, 15);
    // An RTS worker (category 2) is class two: health is level x the record's health.
    let worker = by_tag("Worker10");
    assert_eq!(worker.unit.expect("unit").category, 2);
    let stats = worker.stats.as_ref().expect("stats");
    assert_eq!(stats.class, sf2_game::stats::FigureClass::ClassTwo);
    // Every placed figure whose unit the database holds got stats; the share is the whole map
    // but the units the stack lacks.
    let figures: Vec<_> = world
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Figure)
        .collect();
    let with_stats = figures.iter().filter(|e| e.stats.is_some()).count();
    eprintln!("p300: {with_stats} of {} figures have stats", figures.len());
    assert!(
        with_stats * 100 >= figures.len() * 99,
        "{with_stats}/{}",
        figures.len()
    );
    // Buildings take their owner from the same team table.
    let owned_buildings = world
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Building && e.owner.is_some())
        .count();
    assert!(owned_buildings > 0);
    // Counts are real numbers now.
    let expected = figures
        .iter()
        .filter(|e| e.owner.as_deref() == Some("pl_Siebenburg"))
        .count();
    assert!(expected > 20);
    assert_eq!(
        world.owned_count("pl_Siebenburg", EntityClass::Figure),
        expected
    );
    assert_eq!(world.team_player(5), Some("pl_Siebenburg"));
    assert_eq!(world.team_player(3), None);
}

#[test]
fn a_bare_world_places_the_same_figures_without_stats() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let map = sf2_map::Map::parse(&fixture.image).expect("map");
    let bare = World::load_bare(&map, Product::Gold).expect("bare world");
    let full = load(&fixture);
    assert!(bare.entities().iter().all(|e| e.stats.is_none()));
    // Owners and units do not need the database; only stats do.
    for (a, b) in bare.entities().iter().zip(full.entities()) {
        assert_eq!(
            (&a.owner, a.unit, a.level, a.team),
            (&b.owner, b.unit, b.level, b.team)
        );
    }
}

#[test]
fn a_new_campaign_starts_with_the_avatar_tagged_for_the_human_player() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mut world = load(&fixture);
    assert!(world.living_tagged("pl_HumanAvatar").next().is_none());
    let made = world.start_campaign(&fixture.stack, 26, Some([100.0, 100.0]));
    assert_eq!(made.len(), 1);
    let avatar = world
        .living_tagged("pl_HumanAvatar")
        .next()
        .expect("avatar");
    assert_eq!(avatar.owner.as_deref(), Some("pl_Human"));
    assert_eq!(avatar.team, Some(4), "tm_Team1 links pl_Human");
    assert_eq!(avatar.unit.expect("unit").category, 4);
    let stats = avatar.stats.as_ref().expect("avatar stats");
    assert_eq!(stats.class, sf2_game::stats::FigureClass::Hero);
    assert!(avatar.ground.is_some());
    let id = avatar.id;
    // A second start changes nothing.
    assert!(world
        .start_campaign(&fixture.stack, 26, Some([100.0, 100.0]))
        .is_empty());
    assert_eq!(world.owned_count("pl_Human", EntityClass::Figure), 1);
    // The spawn is part of the state hash and replays identically.
    let mut again = load(&fixture);
    again.start_campaign(&fixture.stack, 26, Some([100.0, 100.0]));
    assert_eq!(world.state_hash(), again.state_hash());
    assert_ne!(world.state_hash(), load(&fixture).state_hash());
    // Dying takes it out of the tag walk (what FigureIsDead reads).
    world.change_health(id, -1.0e9);
    assert!(world.living_tagged("pl_HumanAvatar").next().is_none());
}

#[test]
fn a_spawn_with_an_unknown_unit_creates_nothing() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mut world = load(&fixture);
    let before = world.entities().len();
    let spawn = sf2_game::Spawn {
        unit: sf2_game::UnitRef {
            id: 9_999_999,
            category: 1,
        },
        level: 1,
        tag: Some("ghost"),
        owner: None,
        at: [10.0, 10.0],
    };
    assert!(world.spawn_figure(&fixture.stack, spawn).is_none());
    assert_eq!(world.entities().len(), before);
    assert!(world.entities_tagged("ghost").next().is_none());
}

#[test]
fn the_blocking_grid_of_the_map_rule_equals_the_old_derivation() {
    // Item 4: `BlockGrid::from_record` goes through `WorldRecord::blocks_walking`; the world's
    // own flag-and-palette derivation (`BlockGrid::derive`) must agree on every cell.
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let world = load(&fixture);
    let derived = sf2_game::BlockGrid::derive(
        world.width(),
        world.height(),
        |x, y| world.material_at(x, y).unwrap_or(0),
        |x, y| world.flag_at(x, y).unwrap_or(0),
        |material| world.palette_flag(material),
    );
    assert_eq!(&derived, world.blocking());
}

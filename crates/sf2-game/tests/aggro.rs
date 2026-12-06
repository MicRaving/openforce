// SPDX-License-Identifier: GPL-3.0-or-later
//! The aggro loop on the Gold stack (`SF2-WORLD-AGGRO`, `SF2-RULES-B-HATE`): `p301`'s team grid
//! reads as the data says, a creep group and a player group placed in range fight with no order
//! until one side is dead (twice the same), a figure ignores a neutral, drops a dead target and
//! takes the next, and the auto-attack flag holds a figure back. Without `SPELLFORCE2_INSTALL`
//! the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf2_data::layers::LayerStack;
use sf2_data::UnitBase;
use sf2_game::combat::AttackEntry;
use sf2_game::grid::NODE_FREE;
use sf2_game::stats::FigureStats;
use sf2_game::{
    ChainTag, CombatValues, EntityClass, EntityId, JobEvent, Product, Relation, Rng, World,
};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};

const NODE: f32 = 0.7;
const CREEP: u8 = 3;
const PLAYER_TEAM: u8 = 4;
const ANIMAL: u8 = 2;

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

struct Fixture {
    mount: ProductMount,
    image: Vec<u8>,
    stack: LayerStack,
}

fn fixture() -> Option<Fixture> {
    let install = install()?;
    let installs = Installs::with_roots(Some(install), None, None);
    let mount = installs.open_campaign(Campaign::ShadowWars).ok()?;
    let key = mount
        .mount()
        .keys()
        .into_iter()
        .find(|key| {
            let k = key.to_ascii_lowercase().replace('\\', "/");
            k.ends_with(".map") && k.contains("/p301_")
        })?
        .to_owned();
    let image = mount.read(&key).expect("the map image");
    let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
    Some(Fixture {
        mount,
        image,
        stack,
    })
}

fn world(fixture: &Fixture) -> World {
    let map = sf2_map::Map::parse(&fixture.image).expect("the map parses");
    let mut world = World::load(&map, &fixture.stack, Product::Gold).expect("the world loads");
    world.seed_rng(Rng::from_words(0x1234, 0x5678, 0x9abc));
    world
}

fn place(world: &mut World, id: EntityId, to: [f32; 2]) {
    let e = world.entity_mut(id).unwrap();
    e.position[0] = to[0];
    e.position[2] = to[1];
}

/// Two melee unit records of chunk 9005: stats and first melee attack of each.
fn templates(fixture: &Fixture) -> Vec<(FigureStats, AttackEntry)> {
    let mut out = Vec::new();
    for resolved in fixture.stack.iter_chunk(9005) {
        let Some(base) = UnitBase::of(resolved.record) else {
            continue;
        };
        let list = AttackEntry::list_of(resolved.record);
        let Some(melee) = AttackEntry::first_melee(&list, true) else {
            continue;
        };
        out.push((
            FigureStats::from_unit(&base, 1).expect("unit numbers"),
            melee.clone(),
        ));
        if out.len() == 2 {
            break;
        }
    }
    out
}

/// A free square of path nodes, 16 nodes a side, with no building within 15 units: its centre.
fn open_ground(world: &World) -> [f32; 2] {
    let grid = world.nodes();
    for y in (10..grid.height().saturating_sub(10)).step_by(4) {
        'next: for x in (10..grid.width().saturating_sub(10)).step_by(4) {
            for dy in 0..16 {
                for dx in 0..16 {
                    if grid.state(x + dx, y + dy) != Some(NODE_FREE) {
                        continue 'next;
                    }
                }
            }
            let centre = [(x as f32 + 8.0) * NODE, (y as f32 + 8.0) * NODE];
            let crowded = world.entities().iter().any(|e| {
                e.alive
                    && e.class == EntityClass::Building
                    && (e.position[0] - centre[0]).hypot(e.position[2] - centre[1]) < 15.0
            });
            if !crowded {
                return centre;
            }
        }
    }
    panic!("p301 has no open ground");
}

/// The figures of p301 reduced to the ones the test names: the first `n` figures stay, every
/// other figure leaves the world. Returns the kept ids.
fn keep_figures(world: &mut World, n: usize) -> Vec<EntityId> {
    let ids: Vec<EntityId> = world
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Figure)
        .map(|e| e.id)
        .collect();
    assert!(ids.len() >= n, "p301 places at least {n} figures");
    for id in &ids[n..] {
        world.remove_entity(*id);
    }
    ids[..n].to_vec()
}

fn equip(world: &mut World, id: EntityId, template: &(FigureStats, AttackEntry), team: u8) {
    assert!(world.attach_stats(id, template.0.clone()));
    world.attach_attack(id, template.1.clone());
    let e = world.entity_mut(id).unwrap();
    e.team = Some(team);
    e.owner = (team == PLAYER_TEAM).then(|| "pl_Human".to_owned());
}

fn alive(world: &World, ids: &[EntityId]) -> usize {
    ids.iter()
        .filter(|id| world.entity(**id).unwrap().alive)
        .count()
}

#[test]
fn the_p301_team_grid_reads_as_the_data_says() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let world = world(&fixture);
    let grid = world.team_grid();
    // The human team is aggressive toward the creeps and back; animals have no relation to it;
    // every team is on its own side.
    assert_eq!(grid.value(PLAYER_TEAM, CREEP), Some(255));
    assert_eq!(grid.value(CREEP, PLAYER_TEAM), Some(255));
    assert_eq!(grid.value(PLAYER_TEAM, PLAYER_TEAM), Some(1));
    assert_eq!(grid.value(ANIMAL, ANIMAL), Some(1));
    assert_eq!(grid.relation(PLAYER_TEAM, CREEP), Relation::Hostile);
    assert_eq!(grid.relation(PLAYER_TEAM, ANIMAL), Relation::Neutral);
    assert_eq!(grid.relation(ANIMAL, PLAYER_TEAM), Relation::Neutral);
    assert_eq!(grid.relation(PLAYER_TEAM, PLAYER_TEAM), Relation::Same);
}

#[test]
fn the_shipped_combat_values_equal_the_file() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let key = fixture
        .mount
        .mount()
        .keys()
        .into_iter()
        .find(|k| {
            k.to_ascii_lowercase()
                .replace('\\', "/")
                .ends_with("data/ai/aicombatvalues.xml")
        })
        .expect("aicombatvalues.xml is in the Gold mount")
        .to_owned();
    let text = String::from_utf8_lossy(&fixture.mount.read(&key).unwrap()).into_owned();
    assert_eq!(CombatValues::parse(&text), Some(CombatValues::shipped()));
}

/// A creep group and a player group, three each, in range of each other and given no order.
fn arena(fixture: &Fixture) -> (World, Vec<EntityId>, Vec<EntityId>) {
    let mut world = world(fixture);
    let ids = keep_figures(&mut world, 6);
    let t = templates(fixture);
    assert_eq!(t.len(), 2);
    let centre = open_ground(&world);
    let (creeps, players) = ids.split_at(3);
    for (k, id) in creeps.iter().enumerate() {
        equip(&mut world, *id, &t[0], CREEP);
        place(
            &mut world,
            *id,
            [centre[0] - 4.0, centre[1] + (k as f32 - 1.0) * 2.5],
        );
    }
    for (k, id) in players.iter().enumerate() {
        equip(&mut world, *id, &t[1], PLAYER_TEAM);
        place(
            &mut world,
            *id,
            [centre[0] + 4.0, centre[1] + (k as f32 - 1.0) * 2.5],
        );
    }
    (world, creeps.to_vec(), players.to_vec())
}

fn brawl(fixture: &Fixture) -> (u64, Vec<JobEvent>, usize, usize) {
    let (mut world, creeps, players) = arena(fixture);
    assert_eq!(world.applied_commands(), 0, "no order is ever given");
    let mut log = Vec::new();
    for _ in 0..20_000 {
        world.step();
        log.extend(world.take_job_events());
        if alive(&world, &creeps) == 0 || alive(&world, &players) == 0 {
            break;
        }
    }
    assert_eq!(world.applied_commands(), 0, "no order was given");
    (
        world.state_hash(),
        log,
        alive(&world, &creeps),
        alive(&world, &players),
    )
}

#[test]
fn a_creep_group_and_a_player_group_fight_unordered_until_one_side_is_dead() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let (hash_a, log_a, creeps_a, players_a) = brawl(&fixture);
    assert!(
        creeps_a == 0 || players_a == 0,
        "one side must be dead: {creeps_a} creeps and {players_a} players are left"
    );
    let blows: Vec<_> = log_a
        .iter()
        .filter_map(|e| match e {
            JobEvent::Blow {
                attacker, victim, ..
            } => Some((*attacker, *victim)),
            _ => None,
        })
        .collect();
    assert!(blows.len() >= 6, "a fight of six figures has blows");
    // Both sides struck: the creeps' figures are ids below the players' (the first six figures).
    let ids: Vec<u32> = blows.iter().flat_map(|(a, _)| [a.0]).collect();
    let lowest = ids.iter().min().unwrap();
    let highest = ids.iter().max().unwrap();
    assert!(lowest < highest);
    // The loop kept the winners going: someone struck more than one victim.
    let mut victims_of: std::collections::BTreeMap<u32, std::collections::BTreeSet<u32>> =
        std::collections::BTreeMap::new();
    for (a, v) in &blows {
        victims_of.entry(a.0).or_default().insert(v.0);
    }
    assert!(
        victims_of.values().any(|v| v.len() >= 2),
        "a dead target is dropped and the next one is taken: {victims_of:?}"
    );
    // Deterministic: the same run, the same hash, the same events.
    let (hash_b, log_b, creeps_b, players_b) = brawl(&fixture);
    assert_eq!((hash_a, creeps_a, players_a), (hash_b, creeps_b, players_b));
    assert_eq!(log_a, log_b);
}

#[test]
fn a_figure_ignores_a_neutral_and_fights_a_creep() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let t = templates(&fixture);
    let mut world = world(&fixture);
    let ids = keep_figures(&mut world, 3);
    let centre = open_ground(&world);
    equip(&mut world, ids[0], &t[1], PLAYER_TEAM);
    equip(&mut world, ids[1], &t[0], ANIMAL);
    place(&mut world, ids[0], centre);
    place(&mut world, ids[1], [centre[0] + 4.0, centre[1]]);
    // The third figure leaves: only the player and the animal remain.
    world.remove_entity(ids[2]);
    for _ in 0..600 {
        world.step();
    }
    let events = world.take_job_events();
    assert!(
        !events.iter().any(|e| matches!(e, JobEvent::Blow { .. })),
        "a player and an animal never fight"
    );
    assert_eq!(world.aggro_target(ids[0]), None);
    assert_eq!(world.aggro_target(ids[1]), None);
    assert!(world.chains_of(ids[0]).iter().all(|c| *c == ChainTag::Idle));
    assert!(world.entity(ids[0]).unwrap().alive && world.entity(ids[1]).unwrap().alive);

    // The same pair with the animal turned into a creep does fight.
    world.entity_mut(ids[1]).unwrap().team = Some(CREEP);
    for _ in 0..600 {
        world.step();
    }
    let events = world.take_job_events();
    assert!(
        events.iter().any(|e| matches!(e, JobEvent::Blow { .. })),
        "a player and a creep fight"
    );
}

#[test]
fn the_nearer_target_is_chosen_and_a_dead_one_is_dropped_for_the_next() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let t = templates(&fixture);
    let mut world = world(&fixture);
    let ids = keep_figures(&mut world, 3);
    let centre = open_ground(&world);
    equip(&mut world, ids[0], &t[1], PLAYER_TEAM);
    equip(&mut world, ids[1], &t[0], CREEP);
    equip(&mut world, ids[2], &t[0], CREEP);
    // The two creeps stand and take it: neither scans.
    world.set_auto_attack(ids[1], false);
    world.set_auto_attack(ids[2], false);
    place(&mut world, ids[0], centre);
    place(&mut world, ids[1], [centre[0] + 12.0, centre[1]]);
    place(&mut world, ids[2], [centre[0] - 5.0, centre[1] + 1.0]);
    assert_eq!(world.choose_target(ids[0]), Some(ids[2]), "the nearer one");
    // Out of range (above 20 units) nobody is chosen.
    place(&mut world, ids[2], [centre[0] - 30.0, centre[1]]);
    place(&mut world, ids[1], [centre[0] + 25.0, centre[1]]);
    assert_eq!(
        world.choose_target(ids[0]),
        None,
        "beyond the search radius"
    );
    place(&mut world, ids[1], [centre[0] + 12.0, centre[1]]);
    place(&mut world, ids[2], [centre[0] - 5.0, centre[1] + 1.0]);

    for _ in 0..200 {
        world.step();
        if world.aggro_target(ids[0]).is_some() {
            break;
        }
    }
    assert_eq!(world.aggro_target(ids[0]), Some(ids[2]));
    // The target dies at once; the figure takes the other creep.
    world.change_health(ids[2], -1.0e9);
    assert!(!world.entity(ids[2]).unwrap().alive);
    for _ in 0..300 {
        world.step();
        if world.aggro_target(ids[0]) == Some(ids[1]) {
            break;
        }
    }
    assert_eq!(world.aggro_target(ids[0]), Some(ids[1]));
    assert!(world.chains_of(ids[0]).contains(&ChainTag::AttackMelee));
}

#[test]
fn a_banned_target_is_skipped_until_the_ban_ends() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let t = templates(&fixture);
    let mut world = world(&fixture);
    let ids = keep_figures(&mut world, 3);
    let centre = open_ground(&world);
    equip(&mut world, ids[0], &t[1], PLAYER_TEAM);
    equip(&mut world, ids[1], &t[0], CREEP);
    equip(&mut world, ids[2], &t[0], CREEP);
    place(&mut world, ids[0], centre);
    // Only the choice is under test: nobody walks.
    world.set_aggro_enabled(false);
    place(&mut world, ids[0], centre);
    place(&mut world, ids[1], [centre[0] + 6.0, centre[1]]);
    place(&mut world, ids[2], [centre[0] - 14.0, centre[1]]);
    assert_eq!(world.choose_target(ids[0]), Some(ids[1]));
    world.ban_target(ids[0], ids[1], 50);
    assert_eq!(world.choose_target(ids[0]), Some(ids[2]), "the next best");
    for _ in 0..50 {
        world.step();
    }
    assert_eq!(world.choose_target(ids[0]), Some(ids[1]), "the ban ended");
}

#[test]
fn the_auto_attack_flag_holds_a_figure_back() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let t = templates(&fixture);
    let mut world = world(&fixture);
    let ids = keep_figures(&mut world, 2);
    let centre = open_ground(&world);
    equip(&mut world, ids[0], &t[1], PLAYER_TEAM);
    equip(&mut world, ids[1], &t[0], CREEP);
    place(&mut world, ids[0], centre);
    place(&mut world, ids[1], [centre[0] + 3.0, centre[1]]);
    assert!(world.is_player_unit(ids[0]));
    assert!(!world.is_player_unit(ids[1]));
    assert!(world.auto_attack(ids[0]), "on by default");
    world.set_auto_attack(ids[0], false);
    world.set_auto_attack(ids[1], false);
    for _ in 0..300 {
        world.step();
    }
    assert!(
        !world
            .take_job_events()
            .iter()
            .any(|e| matches!(e, JobEvent::Blow { .. })),
        "two figures with the flag off stand"
    );
    world.set_auto_attack(ids[0], true);
    for _ in 0..300 {
        world.step();
    }
    assert!(
        world
            .take_job_events()
            .iter()
            .any(|e| matches!(e, JobEvent::Blow { attacker, .. } if *attacker == ids[0])),
        "the player's figure attacks on its own"
    );
}

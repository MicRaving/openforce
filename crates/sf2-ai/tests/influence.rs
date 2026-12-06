// SPDX-License-Identifier: GPL-3.0-or-later
//! The influence maps (`SF2-AI-INFLUENCE`): the grid, the two spreads on hand-computed lines, the
//! cycle on a fake world, the queries, and a computer seat on the Gold PvP map `p321`.
//!
//! Without `SPELLFORCE2_INSTALL` the `p321` test reports that it skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf2_ai::influence::{blur, spread, GOODS_GATE};
use sf2_ai::{ClanView, InfluenceGrid, InfluenceView, NoopSteps, Seats, SeenEntity};
use sf2_data::layers::LayerStack;
use sf2_game::{Deposit, EntityClass, EntityId, Population, Product, Rng, UnitRef, World};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;

/// A line of five cells along `x`: 56 x 12 world units.
const LINE: [f32; 2] = [56.0, 12.0];
/// One cell's edge.
const CELL: f32 = 11.2;

/// The world position of the middle of cell `x` of the line.
fn cell(x: u32) -> [f32; 2] {
    [(x as f32 + 0.5) * CELL, 5.0]
}

#[derive(Debug, Clone, Default)]
struct Fake {
    tick: u64,
    entities: Vec<SeenEntity>,
    deposits: Vec<Deposit>,
    enemies: Vec<u32>,
    /// Walk nodes along `x` that nobody can stand on.
    blocked: Option<(u32, u32)>,
    /// The clan state the view keeps, as the world does (`SF2-AI-CLAN`).
    clans: std::collections::BTreeMap<String, sf2_ai::Clan>,
}

impl ClanView for Fake {
    fn tick(&self) -> u64 {
        self.tick
    }
    fn map_size(&self) -> (u32, u32) {
        (40, 9)
    }
    fn extent(&self) -> [f32; 2] {
        LINE
    }
    fn entities(&self) -> Vec<SeenEntity> {
        self.entities.clone()
    }
    fn goods(&self, _player: &str, _kind: u8) -> i64 {
        0
    }
    fn population(&self, _player: &str) -> Population {
        Population::default()
    }
    fn queued_units(&self, _building: EntityId) -> Vec<u32> {
        Vec::new()
    }
    fn deposits(&self) -> Vec<Deposit> {
        self.deposits.clone()
    }
    fn node_blocked(&self, x: u32, _z: u32) -> bool {
        self.blocked.is_some_and(|(lo, hi)| (lo..hi).contains(&x))
    }
    fn hostile(&self, _player: &str, id: EntityId) -> bool {
        self.enemies.contains(&id.0)
    }
    fn clan(&self, player: &str) -> Option<sf2_ai::Clan> {
        self.clans.get(player).cloned()
    }
    fn set_clan(&mut self, player: &str, clan: sf2_ai::Clan) {
        self.clans.insert(player.to_string(), clan);
    }
}

fn entity(id: u32, owner: &str, class: EntityClass, unit: Option<u32>, x: u32) -> SeenEntity {
    SeenEntity {
        id: EntityId(id),
        class,
        kind: 0,
        unit: unit.map(|id| UnitRef { id, category: 2 }),
        position: cell(x),
        alive: true,
        owner: Some(owner.to_string()),
        complete: class == EntityClass::Building,
    }
}

/// A soldier (unit 70) or a worker (unit 69).
fn figure(id: u32, owner: &str, unit: u32, x: u32) -> SeenEntity {
    entity(id, owner, EntityClass::Figure, Some(unit), x)
}

fn deposit(x: u32, goods: u8, remaining: u16) -> Deposit {
    Deposit {
        at: cell(x),
        goods,
        amount: remaining,
        resource: 1,
        remaining,
    }
}

/// A seat for `pl_AI`, decided every ten ticks from tick 10.
fn seats(view: &mut Fake) -> Seats {
    let mut seats = Seats::new();
    seats.add("pl_AI");
    seats.activate(view, "pl_AI", 0);
    seats
}

/// The clan state the fake view holds for `pl_AI`.
fn clan(view: &Fake) -> &sf2_ai::Clan {
    view.clans.get("pl_AI").expect("the seat's clan")
}

fn decide(seats: &mut Seats, view: &mut Fake, decisions: u32) {
    for _ in 0..decisions {
        view.tick += 10;
        seats.before_tick(view, &mut NoopSteps);
    }
}

#[test]
fn a_cell_covers_sixteen_nodes_and_a_position_truncates_into_it() {
    let grid = InfluenceGrid::from_extent([358.4, 89.6]);
    // 256 x 64 terrain cells of 1.4: trunc(358) / 11.2 = 31.9, trunc(89) / 11.2 = 7.9.
    assert_eq!((grid.width(), grid.height()), (31, 7));
    assert_eq!(grid.cell_of([0.0, 0.0]), Some((0, 0)));
    assert_eq!(grid.cell_of([11.5, 12.7]), Some((0, 0)));
    assert_eq!(grid.cell_of([11.6, 12.9]), Some((1, 1)));
    assert_eq!(grid.cell_of([358.4, 89.6]), Some((30, 6)), "the far edge");
    assert_eq!(grid.index(2, 3), Some(17));
    let centre = grid.centre(1, 1);
    assert_eq!(grid.cell_of(centre), Some((1, 1)));
    assert!(InfluenceGrid::from_extent([0.0, 0.0]).is_empty());
    assert_eq!(
        InfluenceGrid::from_extent([5.0, 5.0]).cell_of([1.0, 1.0]),
        None
    );
}

#[test]
fn a_blob_on_one_cell_spreads_to_the_hand_computed_values() {
    let grid = InfluenceGrid::from_extent(LINE);
    assert_eq!((grid.width(), grid.height()), (5, 1));
    // One iteration of (target[n] + 100 source[n]) x 0.4 gives 35 91 132 93 42; the second:
    let mut target = [9; 5];
    spread(&grid, &[0, 0, 1, 0, 0], &[0; 5], &mut target);
    assert_eq!(target, [301, 515, 651, 530, 336]);
    // The goods blur, in place with factor 0.2; after one iteration 58 298 1498 300 68.
    let mut layer = [0, 0, 1000, 0, 0];
    blur(&grid, &mut layer);
    assert_eq!(layer, [356, 948, 2437, 945, 327]);
}

#[test]
fn the_cycle_spreads_enemy_army_and_economy_and_the_queries_read_them() {
    let mut view = Fake {
        entities: vec![
            figure(1, "pl_Foe", 70, 2),
            figure(2, "pl_AI", 69, 0),
            entity(3, "pl_AI", EntityClass::Building, None, 0),
            figure(4, "pl_Other", 70, 4),
            figure(5, "pl_Foe", 69, 4),
        ],
        enemies: vec![1, 5],
        ..Fake::default()
    };
    let mut seats = seats(&mut view);
    decide(&mut seats, &mut view, 1);
    let maps = &clan(&view).influence;
    assert_eq!(maps.cells(), (5, 1));
    // Raw layers: own worker and building are economy, the enemy soldier army, the enemy worker
    // economy, the neutral soldier nowhere.
    assert_eq!(maps.friendly.layer(1), [2, 0, 0, 0, 0]);
    assert_eq!(maps.friendly.layer(0), [0; 5]);
    assert_eq!(maps.hostile.layer(0), [0, 0, 1, 0, 0]);
    assert_eq!(maps.hostile.layer(2), [0, 0, 0, 0, 1]);
    // Phase 0 spreads both: the army exactly as on the hand-computed line.
    assert_eq!(maps.hostile.layer(1), [301, 515, 651, 530, 336]);
    assert_eq!(maps.threat_at(cell(2)), 651);
    assert_eq!(maps.enemy_army_at(cell(2)), 1);
    assert_eq!(maps.enemy_economy_at(cell(4)), 1);
    assert!(maps.own_base_at(cell(1)) > maps.own_base_at(cell(4)));
    let strongest = maps.strongest_enemy_cell().expect("an enemy base");
    assert!(
        strongest.cell.0 >= 3,
        "beside the enemy worker: {strongest:?}"
    );
    assert_eq!(strongest.strength, maps.enemy_base_at(strongest.centre));
    assert!(maps.target_weight(cell(2)) > 1.6);
    assert!(!maps.target_open(cell(2)), "army stands there");
    assert!(!maps.quiet(cell(2)));
    // Area danger: (0 fights x 10 + 0.1 x (301 + 515)) / 2.
    assert!((maps.threat_in_area(cell(0), cell(1)) - 40.8).abs() < 1e-3);
    view.clans
        .get_mut("pl_AI")
        .unwrap()
        .influence
        .mark_worker_fight(cell(1));
    let maps = &clan(&view).influence;
    assert!((maps.threat_in_area(cell(1), cell(0)) - 45.8).abs() < 1e-3);
}

#[test]
fn hostile_spreads_on_phases_zero_and_two_friendly_on_zero_and_four() {
    let mut view = Fake::default();
    let mut seats = seats(&mut view);
    let mut stamps = Vec::new();
    for _ in 0..22 {
        decide(&mut seats, &mut view, 1);
        let maps = &clan(&view).influence;
        stamps.push((maps.hostile.stamp(), maps.friendly.stamp()));
    }
    // Decisions at tick 10, 20, ...: phase 0, 1, 2, 3, 4, ...; then 1 again at tick 120.
    assert_eq!(stamps[0], (Some(10), Some(10)));
    assert_eq!(stamps[1], (Some(10), Some(10)));
    assert_eq!(stamps[2], (Some(30), Some(10)));
    assert_eq!(stamps[4], (Some(30), Some(50)));
    assert_eq!(stamps[11], (Some(30), Some(50)), "phase 0 does not return");
    assert_eq!(stamps[12], (Some(130), Some(50)));
    assert_eq!(stamps[14], (Some(130), Some(150)));
}

#[test]
fn a_goods_layer_is_rebuilt_only_after_more_than_thirty_seconds() {
    let mut view = Fake {
        deposits: vec![deposit(2, 1, 1000), deposit(0, 5, 10)],
        ..Fake::default()
    };
    let mut seats = seats(&mut view);
    decide(&mut seats, &mut view, 1);
    let read = |view: &Fake| {
        let maps = &clan(view).influence;
        let goods = maps.goods.as_ref().unwrap();
        (
            goods.layer(1).to_vec(),
            goods.stamp(1).unwrap(),
            goods.stamp(4).unwrap(),
        )
    };
    let (first, stamp, _) = read(&view);
    assert_eq!(first, [356, 948, 2437, 945, 327]);
    assert_eq!(stamp, 10);
    view.deposits[0].remaining = 0;
    // Phase 6 comes at decisions 7, 17, 27, 37: ticks 70, 170, 270, 370. Only 370 - 10 > 300.
    decide(&mut seats, &mut view, 35);
    assert_eq!(read(&view).1, 10);
    assert_eq!(GOODS_GATE, 300);
    decide(&mut seats, &mut view, 1);
    let (after, stamp, other) = read(&view);
    assert_eq!(stamp, 370);
    assert_eq!(after, [0; 5]);
    assert_eq!(other, 10, "kind 4 waits for phase 8");
    decide(&mut seats, &mut view, 2);
    assert_eq!(read(&view).2, 390);
}

#[test]
fn a_mostly_blocked_cell_passes_nothing_on() {
    let mut view = Fake {
        entities: vec![figure(1, "pl_Foe", 70, 1)],
        enemies: vec![1],
        // Nodes 16..32 are exactly cell 1.
        blocked: Some((16, 32)),
        ..Fake::default()
    };
    let mut seats = seats(&mut view);
    decide(&mut seats, &mut view, 1);
    let maps = &clan(&view).influence;
    assert_eq!(maps.goods.as_ref().unwrap().blocked(), [0, 1, 0, 0, 0]);
    assert_eq!(maps.hostile.layer(1), [0; 5]);
}

#[test]
fn two_runs_of_the_cycle_are_identical_and_the_cycle_is_ten_ticks() {
    let run = || {
        let mut view = Fake {
            entities: vec![figure(1, "pl_Foe", 70, 3), figure(2, "pl_AI", 69, 1)],
            deposits: vec![deposit(4, 4, 500)],
            enemies: vec![1],
            ..Fake::default()
        };
        let mut seats = seats(&mut view);
        decide(&mut seats, &mut view, 1);
        assert_eq!(clan(&view).influence.phase(), 1);
        decide(&mut seats, &mut view, 10);
        assert_eq!(clan(&view).influence.phase(), 1);
        decide(&mut seats, &mut view, 50);
        clan(&view).influence.clone()
    };
    assert_eq!(run(), run());
}

// ---------------------------------------------------------------------------------------------
// p321, headless
// ---------------------------------------------------------------------------------------------

fn p321() -> Option<(Vec<u8>, LayerStack)> {
    let root = PathBuf::from(std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty())?);
    if !root.is_dir() {
        return None;
    }
    let mount = Installs::with_roots(Some(root), None, None)
        .open_campaign(Campaign::ShadowWars)
        .ok()?;
    let key = mount
        .mount()
        .keys()
        .into_iter()
        .find(|key| {
            let k = key.to_ascii_lowercase().replace('\\', "/");
            k.ends_with(".map") && k.contains("/p321_")
        })?
        .to_owned();
    let image = mount.read(&key).ok()?;
    let stack = LayerStack::from_mount(&mount).ok()?;
    Some((image, stack))
}

#[test]
fn p321_a_seats_map_shows_the_enemy_base_as_the_strongest_enemy_cell() {
    let Some((image, stack)) = p321() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let map = sf2_map::Map::parse(&image).expect("the map parses");
    let mut world = World::load(&map, &stack, Product::Gold).expect("the world loads");
    world.seed_rng(Rng::from_words(1, 2, 3));
    world.set_aggro_enabled(false);
    let kits: Vec<(String, String)> = world
        .teams()
        .iter()
        .flat_map(|team| team.links.iter())
        .filter(|link| !link.kit.is_empty())
        .map(|link| (link.player.clone(), link.kit.clone()))
        .collect();
    assert!(kits.len() >= 2, "{kits:?}");
    for (player, kit) in &kits {
        world.transfer_kit(Some(&stack), player, kit);
    }
    let seat = kits[0].0.clone();
    let bases: Vec<[f32; 2]> = world
        .entities()
        .iter()
        .filter(|e| {
            e.alive
                && e.class == EntityClass::Building
                && e.owner.as_deref() != Some(&seat)
                && ClanView::hostile(&world, &seat, e.id)
        })
        .map(|e| [e.position[0], e.position[2]])
        .collect();
    assert!(!bases.is_empty(), "no enemy building for {seat}: {kits:?}");
    let mut seats = Seats::new();
    seats.add(seat.clone());
    let now = world.tick();
    seats.activate(&mut world, &seat, now);
    for _ in 0..200 {
        for command in seats.before_tick(&mut world, &mut NoopSteps) {
            world.push_command(command);
        }
        world.step();
    }
    let maps = &world.clan_state(&seat).expect("the clan").influence;
    let strongest = maps.strongest_enemy_cell().expect("an enemy base");
    let grid = maps.grid();
    let near = bases.iter().any(|at| {
        let (x, z) = grid.cell_of(*at).unwrap();
        x.abs_diff(strongest.cell.0) <= 1 && z.abs_diff(strongest.cell.1) <= 1
    });
    eprintln!(
        "p321 {seat}: grid {:?}, strongest {strongest:?}, enemy buildings {bases:?}",
        maps.cells()
    );
    assert!(near, "{strongest:?} is not beside an enemy base {bases:?}");
    let home: Vec<[f32; 2]> = world
        .entities()
        .iter()
        .filter(|e| {
            e.alive && e.class == EntityClass::Building && e.owner.as_deref() == Some(&seat)
        })
        .map(|e| [e.position[0], e.position[2]])
        .collect();
    for at in &home {
        assert!(maps.own_base_at(*at) > 0, "own base at {at:?}");
        assert_eq!(maps.enemy_base_at(*at), 0, "no enemy at home {at:?}");
    }
}

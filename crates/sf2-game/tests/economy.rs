// SPDX-License-Identifier: GPL-3.0-or-later
//! The RTS economy on `p321`, the 1v1 PvP map of the Gold stack (`SF2-WORLD-ECONOMY`, `SF2-RTS`):
//! an empty stock at start (a map load pays no kit), a worker that gathers and delivers, a building that is placed paid and
//! built, upgrades, a unit that is trained, the population counters and the gates that refuse at
//! the caps - and the same run twice gives the same state hash. Without `SPELLFORCE2_INSTALL`
//! the tests report that they skipped.
//!
//! **Test setup, not a rule:** the PvP hall (`LANPlaceHolderHQ`, building 184) gives no unit limit
//! and trains nothing, and the world starts with no goods, so the runs that build add goods to the
//! stock through the script inventory first (a headquarter costs 500 stone).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf2_data::layers::LayerStack;
use sf2_game::goods::{self, LENYA, SILVER, STONE};
use sf2_game::{
    Command, EconomyEvent, EntityClass, EntityId, Product, Refusal, Rng, Spawn, UnitRef, World,
    NODE_FREE,
};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};

const NODE: f32 = 0.7;
const REALM_HEADQUARTER: u16 = 131;
const REALM_FARM: u16 = 130;
const REALM_BLACKSMITH: u16 = 128;
const REALM_CASTLE: u16 = 119;
const REALM_ORDER_STRONGHOLD: u16 = 124;
const REALM_CRAFTSMAN: u32 = 69;
const REALM_PALADIN: u32 = 71;
const REALM_SOLDIER: u32 = 81;
const HALL: u32 = 184;

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

struct Fixture {
    _mount: ProductMount,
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
            k.ends_with(".map") && k.contains("/p321_")
        })?
        .to_owned();
    let image = mount.read(&key).expect("the map image");
    let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
    Some(Fixture {
        _mount: mount,
        image,
        stack,
    })
}

/// The 1v1 PvP world with the economy on.
struct Run {
    world: World,
    players: Vec<String>,
}

fn start(fixture: &Fixture) -> Run {
    let map = sf2_map::Map::parse(&fixture.image).expect("the map parses");
    let mut world = World::load(&map, &fixture.stack, Product::Gold).expect("the world loads");
    world.seed_rng(Rng::from_words(0x1234, 0x5678, 0x9abc));
    world.set_aggro_enabled(false);
    let players = world
        .teams()
        .iter()
        .flat_map(|team| team.links.iter())
        .filter(|link| !link.kit.is_empty())
        .map(|link| link.player.clone())
        .collect();
    Run { world, players }
}

fn hall_of(world: &World, player: &str) -> EntityId {
    world
        .entities()
        .iter()
        .find(|e| {
            e.class == EntityClass::Building && e.kind == HALL && e.owner.as_deref() == Some(player)
        })
        .map(|e| e.id)
        .expect("the player's hall")
}

fn xz(world: &World, id: EntityId) -> [f32; 2] {
    let e = world.entity(id).unwrap();
    [e.position[0], e.position[2]]
}

/// A free node near `centre`, at least `from` units away, on a ring scan.
fn free_near(world: &World, centre: [f32; 2], from: f32) -> [f32; 2] {
    let grid = world.nodes();
    let mut r = from;
    while r < from + 40.0 {
        for k in 0..16 {
            let a = k as f32 * std::f32::consts::TAU / 16.0;
            let at = [centre[0] + r * a.cos(), centre[1] + r * a.sin()];
            let (x, y) = ((at[0] / NODE) as u32, (at[1] / NODE) as u32);
            let clear = (0..3).all(|d| (0..3).all(|e| grid.state(x + d, y + e) == Some(NODE_FREE)));
            if at[0] > 0.0 && at[1] > 0.0 && clear {
                return at;
            }
        }
        r += 2.0;
    }
    panic!("no free ground near the hall");
}

fn spawn_worker(run: &mut Run, fixture: &Fixture, player: &str, near: [f32; 2]) -> EntityId {
    let at = free_near(&run.world, near, 6.0);
    run.world
        .spawn_figure(
            &fixture.stack,
            Spawn {
                unit: UnitRef {
                    id: REALM_CRAFTSMAN,
                    category: 2,
                },
                level: 1,
                tag: None,
                owner: Some(player),
                at,
            },
        )
        .expect("the worker is built from its record")
}

fn give(world: &mut World, player: &str, stone: i32, silver: i32, lenya: i32) {
    for (kind, amount) in [(STONE, stone), (SILVER, silver), (LENYA, lenya)] {
        world
            .inventory_mut()
            .transfer_good(player, i32::from(kind), amount);
    }
}

fn run_ticks(world: &mut World, ticks: u32, mut stop: impl FnMut(&World) -> bool) -> bool {
    for _ in 0..ticks {
        world.step();
        if stop(world) {
            return true;
        }
    }
    false
}

/// Place a building by trying points on rings around `near` until one is accepted; the new
/// building entity.
fn place(
    world: &mut World,
    player: &str,
    building: u16,
    near: [f32; 2],
    builder: EntityId,
) -> EntityId {
    let count = world.entities().len();
    for ring in 0..6 {
        for k in 0..8 {
            let a = k as f32 * std::f32::consts::TAU / 8.0;
            let r = 12.0 + ring as f32 * 6.0;
            let at = [near[0] + r * a.cos(), near[1] + r * a.sin()];
            world.push_command(Command::PlaceBuilding {
                player: player.to_owned(),
                building,
                at,
                builder: Some(builder),
            });
            world.step();
            if world.entities().len() > count {
                return EntityId(count as u32);
            }
        }
    }
    panic!("no site accepted: {:?}", world.economy_refusals());
}

/// Was `the_kit_pays_each_player_at_map_start`: that payout was a stand-in for a payer nobody
/// found, and the only payer read is the kit transfer (lead decision after `sf2kits`,
/// `SF2-WORLD-ECONOMY`), so the expectation is retired openly.
#[test]
fn a_map_load_pays_no_kit() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let run = start(&fixture);
    assert_eq!(run.players.len(), 2, "the 1v1 map links two players");
    for player in &run.players {
        // Both map kits hold stone and silver (`SF2-SKIRMISH-MAPDATA`); loading pays neither.
        assert_eq!(run.world.goods(player, STONE), 0, "{player}");
        assert_eq!(run.world.goods(player, SILVER), 0, "{player}");
        assert_eq!(run.world.goods(player, LENYA), 0, "{player}");
    }
    assert!(
        !run.world.deposits().is_empty(),
        "the map's object resources give deposits"
    );
    let tables = run.world.rts_tables().unwrap();
    assert!(tables.unit_count() >= 68 && tables.building_count() >= 66);
}

#[test]
fn a_worker_gathers_and_the_stock_rises() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let mut run = start(&fixture);
    let player = run.players[0].clone();
    let hall = hall_of(&run.world, &player);
    let hall_at = xz(&run.world, hall);
    let worker = spawn_worker(&mut run, &fixture, &player, hall_at);
    // The closest deposit the worker can walk to (wood nodes accept no worker,
    // `SF2-WORLD-ECONOMY`).
    let mut order: Vec<usize> = (0..run.world.deposits().len())
        .filter(|index| goods::LABELLED.contains(&run.world.deposits()[*index].goods))
        .collect();
    order.sort_by(|a, b| {
        let d = |i: &usize| {
            let at = run.world.deposits()[*i].at;
            (at[0] - hall_at[0]).hypot(at[1] - hall_at[1])
        };
        d(a).total_cmp(&d(b))
    });
    let deposit = order[0];
    let spot = run.world.deposits()[deposit];
    let before = run.world.goods(&player, spot.goods);
    run.world.push_command(Command::Gather { worker, deposit });
    let mut deliveries = 0;
    run_ticks(&mut run.world, 6000, |_| false);
    for event in run.world.take_economy_events() {
        if let EconomyEvent::Delivered { goods, amount, .. } = event {
            assert_eq!(goods, spot.goods);
            assert_eq!(amount, run.world.economy_params().carry);
            deliveries += 1;
        }
    }
    eprintln!(
        "gather: {} deposits on the map, nearest at {:.1} units gives goods {} ({}); {deliveries} deliveries in 6000 ticks",
        run.world.deposits().len(),
        (spot.at[0] - hall_at[0]).hypot(spot.at[1] - hall_at[1]),
        spot.goods,
        spot.amount,
    );
    assert!(
        deliveries >= 2,
        "{deliveries} deliveries; {:?}",
        run.world.economy_refusals()
    );
    assert_eq!(
        run.world.goods(&player, spot.goods),
        before + i64::from(deliveries) * i64::from(run.world.economy_params().carry)
    );
}

#[test]
fn a_collect_takes_ten_off_its_node_and_an_emptied_node_is_gone() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let mut run = start(&fixture);
    let player = run.players[0].clone();
    let hall_at = xz(&run.world, hall_of(&run.world, &player));
    let worker = spawn_worker(&mut run, &fixture, &player, hall_at);
    let deposit = (0..run.world.deposits().len())
        .filter(|i| goods::LABELLED.contains(&run.world.deposits()[*i].goods))
        .min_by(|a, b| {
            let d = |i: &usize| {
                let at = run.world.deposits()[*i].at;
                (at[0] - hall_at[0]).hypot(at[1] - hall_at[1])
            };
            d(a).total_cmp(&d(b))
        })
        .unwrap();
    let spot = run.world.deposits()[deposit];
    assert_eq!(
        spot.remaining, spot.amount,
        "a node starts with its row's amount"
    );
    assert_eq!(run.world.economy_params().carry, 10);
    // A trip of the whole amount empties the node in one collect.
    run.world
        .set_economy_params(sf2_game::EconomyParams { carry: spot.amount });
    run.world.push_command(Command::Gather { worker, deposit });
    assert!(run_ticks(&mut run.world, 3000, |w| w
        .goods(&player, spot.goods)
        > 0));
    assert_eq!(run.world.goods(&player, spot.goods), i64::from(spot.amount));
    assert_eq!(run.world.deposits()[deposit].remaining, 0);
    // The emptied node takes no further order.
    run.world.push_command(Command::Gather { worker, deposit });
    run.world.step();
    assert_eq!(
        run.world.economy_refusals().get(&Refusal::BadDeposit),
        Some(&1)
    );
}

#[test]
fn a_player_fields_sixty_workers_and_no_more() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let mut run = start(&fixture);
    let player = run.players[0].clone();
    let hall_at = xz(&run.world, hall_of(&run.world, &player));
    give(&mut run.world, &player, 5000, 5000, 5000);
    let builder = spawn_worker(&mut run, &fixture, &player, hall_at);
    let hq = place(&mut run.world, &player, REALM_HEADQUARTER, hall_at, builder);
    assert!(run_ticks(&mut run.world, 4000, |w| w.building_complete(hq)));
    for _ in 1..sf2_game::production::WORKER_CAP - 1 {
        spawn_worker(&mut run, &fixture, &player, hall_at);
    }
    // 59 living: one more may be queued, the next is the 61st.
    assert_eq!(run.world.population(&player).workers, 59);
    for _ in 0..2 {
        run.world.push_command(Command::Train {
            building: hq,
            unit: REALM_CRAFTSMAN,
        });
    }
    run.world.step();
    assert_eq!(run.world.queued_units(hq).len(), 1);
    assert_eq!(
        run.world.economy_refusals().get(&Refusal::WorkerCap),
        Some(&1)
    );
}

/// The whole economy run: a headquarter and a blacksmith are built, an upgrade runs, units are
/// queued and trained and the gates refuse at the caps. Returns what the tests assert on and the
/// final state hash.
struct Outcome {
    stone_before_hq: i64,
    stone_after_hq_placed: i64,
    limit_without: u32,
    limit_with_hq: u32,
    limit_with_upgrade: u32,
    upgrade_bonus: u32,
    trained: usize,
    used_after: u32,
    queued_after: u32,
    queue_full: u32,
    population_cap: u32,
    worker_trained: bool,
    hash: u64,
}

fn full_run(fixture: &Fixture) -> Outcome {
    let mut run = start(fixture);
    let player = run.players[0].clone();
    let hall = hall_of(&run.world, &player);
    let hall_at = xz(&run.world, hall);
    let worker = spawn_worker(&mut run, fixture, &player, hall_at);
    // Setup: a map load pays nothing.
    give(&mut run.world, &player, 5000, 20_000, 20_000);
    let limit_without = run.world.population(&player).limit;
    let tables = run.world.rts_tables().unwrap().clone();

    // A headquarter, built by the worker.
    let stone_before_hq = run.world.goods(&player, STONE);
    let hq = place(&mut run.world, &player, REALM_HEADQUARTER, hall_at, worker);
    let stone_after_hq_placed = run.world.goods(&player, STONE);
    assert!(!run.world.building_complete(hq));
    assert!(run.world.construction_progress(hq).is_some());
    // A building that is not finished trains nothing.
    run.world.push_command(Command::Train {
        building: hq,
        unit: REALM_CRAFTSMAN,
    });
    run.world.step();
    assert_eq!(
        run.world.economy_refusals().get(&Refusal::NotComplete),
        Some(&1)
    );
    let built = run_ticks(&mut run.world, 4000, |w| w.building_complete(hq));
    assert!(
        built,
        "the headquarter is finished: {:?}",
        run.world.construction_progress(hq)
    );
    let limit_with_hq = run.world.population(&player).limit;

    // A worker from the headquarter.
    run.world.push_command(Command::Train {
        building: hq,
        unit: REALM_CRAFTSMAN,
    });
    run.world.step();
    assert_eq!(run.world.queued_units(hq), vec![REALM_CRAFTSMAN]);
    let worker_ticks = tables.unit(REALM_CRAFTSMAN).unwrap().time_ms / 100;
    let worker_trained = run_ticks(&mut run.world, worker_ticks + 5, |w| {
        w.queued_units(hq).is_empty()
    });

    // A blacksmith, built by the same worker: the requirement of the soldier (its row names 128).
    let blacksmith = place(&mut run.world, &player, REALM_BLACKSMITH, hall_at, worker);
    assert!(run_ticks(&mut run.world, 4000, |w| w.building_complete(blacksmith)));

    // The castle, whose menu trains the soldier (the row's `trained_units` list, `src: 0x00A52300
    // [decomp]`).
    let castle = place(&mut run.world, &player, REALM_CASTLE, hall_at, worker);
    assert!(run_ticks(&mut run.world, 4000, |w| w.building_complete(castle)));
    assert!(tables
        .building(REALM_CASTLE)
        .is_some_and(|row| row.trained_units.contains(&REALM_SOLDIER)));
    assert_eq!(
        tables
            .unit(REALM_SOLDIER)
            .map(|row| row.building_ids.clone()),
        Some(vec![REALM_BLACKSMITH]),
        "the soldier's row names the blacksmith as its requirement"
    );

    // Units the castle trains: the soldier (population 1, requirement the blacksmith 128).
    let soldier = REALM_SOLDIER;
    let titan = tables_titan(&tables, REALM_HEADQUARTER);
    for _ in 0..10 {
        run.world.push_command(Command::Train {
            building: castle,
            unit: soldier,
        });
    }
    run.world.step();
    assert_eq!(run.world.queued_units(castle).len(), 10);
    let pop = run.world.population(&player);
    // limit 10 (headquarter) + the upgrade's bonus; ten units of cost 1 queued.
    assert_eq!(pop.queued, 10);
    // The eleventh unit: the queue is full.
    run.world.push_command(Command::Train {
        building: castle,
        unit: soldier,
    });
    run.world.step();
    // A Titan (population 5) while ten are queued: `limit < used + queued + cost`.
    run.world.push_command(Command::Train {
        building: hq,
        unit: titan,
    });
    run.world.step();
    let soldier_ticks = tables.unit(soldier).unwrap().time_ms / 100;
    run_ticks(&mut run.world, soldier_ticks * 3 + 5, |_| false);
    let trained = run
        .world
        .take_economy_events()
        .iter()
        .filter(|e| matches!(e, EconomyEvent::UnitTrained { unit, .. } if *unit == soldier))
        .count();
    let pop = run.world.population(&player);
    let refusals = run.world.economy_refusals().clone();

    // An upgrade of the headquarter: time, cost and the unit-limit bonus.
    let hq_info = tables.building(REALM_HEADQUARTER).unwrap();
    let upgrade = hq_info.upgrades[0].clone();
    let stone = run.world.goods(&player, STONE);
    run.world.push_command(Command::Upgrade {
        building: hq,
        upgrade: upgrade.id,
    });
    run.world.step();
    let paid: i64 = goods::totals(&upgrade.costs)
        .get(&STONE)
        .copied()
        .unwrap_or(0);
    assert_eq!(run.world.goods(&player, STONE), stone - paid);
    assert!(run.world.upgrades_done(hq).is_empty(), "not yet");
    let ticks = upgrade.time_ms / 100;
    run_ticks(&mut run.world, ticks + 5, |_| false);
    assert_eq!(run.world.upgrades_done(hq), vec![upgrade.id]);
    let limit_with_upgrade = run.world.population(&player).limit;
    Outcome {
        stone_before_hq,
        stone_after_hq_placed,
        limit_without,
        limit_with_hq,
        limit_with_upgrade,
        upgrade_bonus: u32::from(upgrade.limit_bonus),
        trained,
        used_after: pop.used,
        queued_after: pop.queued,
        queue_full: refusals.get(&Refusal::QueueFull).copied().unwrap_or(0),
        population_cap: refusals.get(&Refusal::PopulationCap).copied().unwrap_or(0),
        worker_trained,
        hash: run.world.state_hash(),
    }
}

/// The Titan that the headquarter trains.
fn tables_titan(tables: &goods::RtsTables, building: u16) -> u32 {
    (0..400u32)
        .filter_map(|id| tables.unit(id))
        .find(|u| u.pop_cost == 5 && u.building_ids.contains(&building))
        .map(|u| u.id)
        .expect("a Titan")
}

#[test]
fn buildings_upgrades_and_units_run_through_the_economy() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let o = full_run(&fixture);
    // The headquarter's own cost list (500 stone; the 3 x 300 the probe once added to it are its
    // upgrades' costs) left the stock when the site was placed.
    assert_eq!(o.stone_before_hq - o.stone_after_hq_placed, 500);
    // The hall of the map gives no limit; the finished headquarter 10; the upgrade adds its bonus.
    assert_eq!(o.limit_without, 0);
    assert_eq!(o.limit_with_hq, 10);
    assert_eq!(o.limit_with_upgrade, 10 + o.upgrade_bonus);
    assert!(o.worker_trained, "the worker left the headquarter's queue");
    // Ten soldiers were queued (population 10 of the limit); the eleventh found the queue full.
    assert_eq!(o.queue_full, 1);
    // Trained ones count as used and leave the queued counter.
    assert_eq!(o.trained, 3, "three 50-tick units in 155 ticks");
    assert_eq!(o.used_after, o.trained as u32);
    assert_eq!(o.queued_after, 10 - o.trained as u32);
    // The limit was 10 with ten queued: the Titan (5) was refused by the population gate.
    assert_eq!(o.population_cap, 1);
}

#[test]
fn the_same_run_twice_gives_the_same_state() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let a = full_run(&fixture);
    let b = full_run(&fixture);
    assert_eq!(a.hash, b.hash);
    assert_eq!(a.trained, b.trained);
}

#[test]
fn a_castle_trains_the_paladin_only_with_the_order_stronghold() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let mut run = start(&fixture);
    let player = run.players[0].clone();
    let hall_at = xz(&run.world, hall_of(&run.world, &player));
    give(&mut run.world, &player, 20_000, 20_000, 20_000);
    let worker = spawn_worker(&mut run, &fixture, &player, hall_at);
    let hq = place(&mut run.world, &player, REALM_HEADQUARTER, hall_at, worker);
    assert!(run_ticks(&mut run.world, 4000, |w| w.building_complete(hq)));
    let castle = place(&mut run.world, &player, REALM_CASTLE, hall_at, worker);
    assert!(run_ticks(&mut run.world, 4000, |w| {
        w.building_complete(castle)
    }));
    let tables = run.world.rts_tables().unwrap().clone();
    // `[data]`: the Castle 119's list trains the paladin 71; the paladin's row requires the Order
    // Stronghold 124 (`src: 0x00A52300 [decomp]`, `src: 0x007E1EA0 [decomp]`).
    assert!(tables
        .building(REALM_CASTLE)
        .is_some_and(|row| row.trained_units.contains(&REALM_PALADIN)));
    assert_eq!(
        tables
            .unit(REALM_PALADIN)
            .map(|row| row.building_ids.clone()),
        Some(vec![REALM_ORDER_STRONGHOLD])
    );

    // No Order Stronghold: the requirement refuses the order, and nothing is paid.
    let silver_before = run.world.goods(&player, SILVER);
    run.world.push_command(Command::Train {
        building: castle,
        unit: REALM_PALADIN,
    });
    run.world.step();
    assert!(run.world.queued_units(castle).is_empty());
    assert_eq!(
        run.world
            .economy_refusals()
            .get(&Refusal::MissingRequirement),
        Some(&1)
    );
    assert_eq!(run.world.goods(&player, SILVER), silver_before);

    // The Order Stronghold stands: the same order queues.
    let stronghold = place(
        &mut run.world,
        &player,
        REALM_ORDER_STRONGHOLD,
        hall_at,
        worker,
    );
    assert!(run_ticks(&mut run.world, 4000, |w| {
        w.building_complete(stronghold)
    }));
    run.world.push_command(Command::Train {
        building: castle,
        unit: REALM_PALADIN,
    });
    run.world.step();
    assert_eq!(run.world.queued_units(castle), vec![REALM_PALADIN]);

    // A worker still trains at the headquarter, whose own list names it.
    run.world.push_command(Command::Train {
        building: hq,
        unit: REALM_CRAFTSMAN,
    });
    run.world.step();
    assert_eq!(run.world.queued_units(hq), vec![REALM_CRAFTSMAN]);
}

#[test]
fn the_gates_refuse_without_a_building_or_goods() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let mut run = start(&fixture);
    let player = run.players[0].clone();
    let hall = hall_of(&run.world, &player);
    // The placeholder hall trains nothing: a worker needs a building of unit limit 10.
    run.world.push_command(Command::Train {
        building: hall,
        unit: REALM_CRAFTSMAN,
    });
    // A headquarter costs 500 stone and the player holds none.
    let hall_at = xz(&run.world, hall);
    let worker = spawn_worker(&mut run, &fixture, &player, hall_at);
    let at = free_near(&run.world, hall_at, 12.0);
    run.world.push_command(Command::PlaceBuilding {
        player: player.clone(),
        building: REALM_HEADQUARTER,
        at,
        builder: Some(worker),
    });
    // An unknown building row.
    run.world.push_command(Command::PlaceBuilding {
        player: player.clone(),
        building: 9999,
        at,
        builder: None,
    });
    run.world.step();
    let refusals = run.world.economy_refusals();
    assert_eq!(refusals.get(&Refusal::NotTrainedHere), Some(&1));
    assert_eq!(refusals.get(&Refusal::CannotAfford), Some(&1));
    assert_eq!(refusals.get(&Refusal::NoSuchBuilding), Some(&1));
    // Nothing was paid.
    assert_eq!(run.world.goods(&player, STONE), 0);
    let _ = REALM_FARM;
}

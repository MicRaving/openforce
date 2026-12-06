// SPDX-License-Identifier: GPL-3.0-or-later
//! The RTS part of `p301_iron_fields` played headless (`SF2-WORLD-ECONOMY`, `SF2-RTS-*`): the
//! tutorial's own steps 16-22 (`tutorial.lua` blocks 24-34), each answered by the script classes
//! the tutorial polls. The headquarter arrives by its kit, two craftsmen gather silver, the
//! headquarter trains up to ten workers, a blacksmith is placed and finished, five soldiers are
//! trained, the workshop upgrade unlocks the crossbowman, a farm raises the limit and five
//! crossbowmen are trained. Placement is refused in a no-build area and on a building.
//!
//! The orders a player's clicks would give are world commands; the goods the mission script grants
//! (`_p301_iron_fields.lua`: 300 lenya, silver and stone) are given by the script class, after the
//! gathering step so that step is proven by the workers alone.
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::rc::Rc;

use sf2_data::layers::LayerStack;
use sf2_game::goods::{LENYA, SILVER, STONE};
use sf2_game::{Command, EntityClass, EntityId, Product, Refusal, Rng, World};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;
use sf2_script::{Arg, GameWorld, ScriptWorld};

const HUMAN: &str = "pl_Human";
const HEADQUARTER: u16 = 131;
const BLACKSMITH: u16 = 128;
const FARM: u16 = 130;
const WORKSHOP: u16 = 10;
const CRAFTSMAN: u32 = 69;
const CROSSBOWMAN: u32 = 70;
const SOLDIER: u32 = 81;

fn p301() -> Option<GameWorld> {
    let root = PathBuf::from(std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty())?);
    if !root.is_dir() {
        return None;
    }
    let mount = Installs::with_roots(Some(root), None, None)
        .open_campaign(Campaign::ShadowWars)
        .expect("the Gold install mounts");
    let key = mount
        .mount()
        .keys()
        .into_iter()
        .find(|k| {
            k.to_ascii_lowercase()
                .replace('\\', "/")
                .ends_with("p301_iron_fields.map")
        })?
        .to_owned();
    let image = mount.read(&key).expect("p301");
    let stack = Rc::new(LayerStack::from_mount(&mount).expect("the Gold layers stack"));
    let map = sf2_map::Map::parse(&image).expect("the map parses");
    let mut world = World::load(&map, &stack, Product::Gold).expect("the world loads");
    world.seed_rng(Rng::from_words(0x1234, 0x5678, 0x9abc));
    world.set_aggro_enabled(false);
    Some(GameWorld::with_stack(world, stack))
}

fn text(s: &str) -> Arg {
    Arg::str(s)
}

/// `PlayerHasBuilding{BuildingId, UpgradeId, OnlyCompleted, Amount}`.
fn has_building(game: &mut GameWorld, id: u16, upgrade: u16, completed: bool) -> bool {
    game.condition(
        "CScriptConditionPlayerBuildingExists",
        &[
            text(HUMAN),
            Arg::Int(2),
            Arg::Int(i32::from(id)),
            Arg::Int(i32::from(upgrade)),
            Arg::Int(1),
            Arg::Int(i32::from(completed)),
        ],
    )
}

/// `PlayerHasUnitAmount{UnitId, Amount}`.
fn has_units(game: &mut GameWorld, unit: u32, amount: i32) -> bool {
    game.condition(
        "CScriptConditionPlayerUnitExists",
        &[
            text(HUMAN),
            Arg::Int(i32::try_from(unit).unwrap()),
            Arg::Int(amount),
        ],
    )
}

fn has_silver(game: &mut GameWorld, amount: i32) -> bool {
    game.condition(
        "CScriptConditionPlayerHasGood",
        &[text(HUMAN), Arg::Int(i32::from(SILVER)), Arg::Int(amount)],
    )
}

fn xz(world: &World, id: EntityId) -> [f32; 2] {
    let e = world.entity(id).unwrap();
    [e.position[0], e.position[2]]
}

fn owned(world: &World, class: EntityClass, kind: u32) -> Vec<EntityId> {
    world
        .entities()
        .iter()
        .filter(|e| {
            e.alive && e.class == class && e.kind == kind && e.owner.as_deref() == Some(HUMAN)
        })
        .map(|e| e.id)
        .collect()
}

fn run(game: &mut GameWorld, ticks: u32, mut done: impl FnMut(&mut GameWorld) -> bool) -> bool {
    for _ in 0..ticks {
        if done(game) {
            return true;
        }
        game.world_mut().step();
    }
    done(game)
}

/// The nearest live deposit of `goods` to `from`, with enough left for the whole run.
fn deposit(world: &World, goods: u8, from: [f32; 2], skip: &[usize]) -> usize {
    (0..world.deposits().len())
        .filter(|i| {
            let d = world.deposits()[*i];
            d.goods == goods && d.remaining >= 100 && !skip.contains(i)
        })
        .min_by(|a, b| {
            let d = |i: &usize| {
                let at = world.deposits()[*i].at;
                (at[0] - from[0]).hypot(at[1] - from[1])
            };
            d(a).total_cmp(&d(b))
        })
        .expect("a deposit")
}

/// Send `worker` to the nearest node of `goods`, trying further ones if it cannot walk there.
fn gather(game: &mut GameWorld, worker: EntityId, goods: u8, from: [f32; 2]) -> usize {
    let node = deposit(game.world(), goods, from, &[]);
    game.world_mut().push_command(Command::Gather {
        worker,
        deposit: node,
    });
    node
}

/// Place a building on the first ring point around `near` the world accepts.
fn place(game: &mut GameWorld, building: u16, near: [f32; 2], builder: EntityId) -> EntityId {
    let footprint = game
        .world()
        .rts_tables()
        .unwrap()
        .building(building)
        .unwrap()
        .footprint;
    for ring in 0..12 {
        for k in 0..16 {
            let a = k as f32 * std::f32::consts::TAU / 16.0;
            let r = 10.0 + ring as f32 * 3.0;
            let at = [near[0] + r * a.cos(), near[1] + r * a.sin()];
            if game.world().site_refusal(HUMAN, at, footprint).is_some() {
                continue;
            }
            let count = game.world().entities().len();
            game.world_mut().push_command(Command::PlaceBuilding {
                player: HUMAN.to_owned(),
                building,
                at,
                builder: Some(builder),
            });
            game.world_mut().step();
            assert!(
                game.world().entities().len() > count,
                "{building} at {at:?}: {:?}",
                game.world().economy_refusals()
            );
            return EntityId(u32::try_from(count).unwrap());
        }
    }
    panic!("no site for {building} around {near:?}");
}

/// Wait until the player can pay `costs` (the gatherers earn them).
fn afford(game: &mut GameWorld, costs: &[(u8, u16)]) {
    let totals = sf2_game::goods::totals(costs);
    let ok = run(game, 200_000, |g| {
        totals
            .iter()
            .all(|(kind, amount)| g.world().goods(HUMAN, *kind) >= *amount)
    });
    let w = game.world();
    assert!(
        ok,
        "cannot pay {totals:?}: stone {} silver {} lenya {}; {:?}",
        w.goods(HUMAN, STONE),
        w.goods(HUMAN, SILVER),
        w.goods(HUMAN, LENYA),
        w.economy_refusals()
    );
}

fn train(game: &mut GameWorld, building: EntityId, unit: u32, times: u32) {
    let costs = game
        .world()
        .rts_tables()
        .unwrap()
        .unit(unit)
        .unwrap()
        .costs
        .clone();
    for _ in 0..times {
        afford(game, &costs);
        game.world_mut()
            .push_command(Command::Train { building, unit });
        game.world_mut().step();
    }
}

struct Played {
    hash: u64,
    ticks: u64,
    silver_node_taken: u16,
}

fn play() -> Option<Played> {
    let mut game = p301()?;
    assert_eq!(game.world().goods(HUMAN, SILVER), 0, "a load pays nothing");
    // Block 18-ish: `transfer('pl_Human','pk_GiveTutorialHQ')`.
    game.action(
        "CScriptActionTransferPlayerkit",
        &[text(HUMAN), text("pk_GiveTutorialHQ")],
    );
    let hq = owned(game.world(), EntityClass::Building, u32::from(HEADQUARTER))[0];
    let hq_at = xz(game.world(), hq);
    assert!(has_units(&mut game, CRAFTSMAN, 5));
    assert!(!has_units(&mut game, CRAFTSMAN, 6));
    let workers = owned(game.world(), EntityClass::Figure, CRAFTSMAN);
    assert_eq!(workers.len(), 5);

    // Step 16 (`Block24`): two workers on silver, then fifty silver.
    assert!(!has_silver(&mut game, 50));
    let node = gather(&mut game, workers[0], SILVER, hq_at);
    gather(&mut game, workers[1], SILVER, hq_at);
    game.world_mut().step();
    assert!(game.condition("CScriptConditionWorkerHaveJob", &[Arg::Int(2), Arg::Int(1)]));
    assert!(
        run(&mut game, 6000, |g| has_silver(g, 50)),
        "{:?}",
        game.world().economy_refusals()
    );
    let spot = game.world().deposits()[node];
    let silver_node_taken = spot.amount - spot.remaining;
    // Each collect took ten off a node; the stock holds what was delivered.
    assert!(silver_node_taken >= 10 && silver_node_taken % 10 == 0);

    // The mission's grant, and the other workers on stone and silver and lenya.
    for kind in [STONE, SILVER, LENYA] {
        game.action(
            "CScriptActionPlayerTransferGood",
            &[text(HUMAN), Arg::Int(i32::from(kind)), Arg::Int(300)],
        );
    }
    gather(&mut game, workers[2], STONE, hq_at);
    gather(&mut game, workers[3], LENYA, hq_at);

    // Step 17 (`Block25`): the headquarter trains up to ten workers.
    train(&mut game, hq, CRAFTSMAN, 5);
    assert!(
        run(&mut game, 2000, |g| has_units(g, CRAFTSMAN, 10)),
        "{:?}",
        game.world().economy_refusals()
    );
    let workers = owned(game.world(), EntityClass::Figure, CRAFTSMAN);
    for (index, worker) in workers.iter().enumerate().skip(5) {
        gather(&mut game, *worker, [SILVER, STONE][index % 2], hq_at);
    }
    let builder = workers[4];

    // Step 18 (`Block26`): a blacksmith, about to be built, then finished.
    let costs = game
        .world()
        .rts_tables()
        .unwrap()
        .building(BLACKSMITH)
        .unwrap()
        .costs
        .clone();
    afford(&mut game, &costs);
    assert!(!has_building(&mut game, BLACKSMITH, 0, false));
    let smith = place(&mut game, BLACKSMITH, hq_at, builder);
    assert!(game.condition(
        "CScriptConditionTutorialGetBuildHouseMouseToolActive",
        &[Arg::Int(i32::from(BLACKSMITH))]
    ));
    assert!(has_building(&mut game, BLACKSMITH, 0, false));
    assert!(!has_building(&mut game, BLACKSMITH, 0, true));
    assert!(
        run(&mut game, 5000, |g| has_building(g, BLACKSMITH, 0, true)),
        "{:?}",
        game.world().economy_refusals()
    );

    // A second building on the first is refused, and nothing is paid.
    let smith_at = xz(game.world(), smith);
    let footprint = game
        .world()
        .rts_tables()
        .unwrap()
        .building(FARM)
        .unwrap()
        .footprint;
    assert_eq!(
        game.world().site_refusal(HUMAN, smith_at, footprint),
        Some(Refusal::SiteOccupied)
    );

    // The crossbowman needs the workshop upgrade; the headquarter's list trains it.
    game.world_mut().push_command(Command::Train {
        building: hq,
        unit: CROSSBOWMAN,
    });
    afford(&mut game, &[(SILVER, 100), (STONE, 100)]);
    game.world_mut().step();
    assert!(!has_units(&mut game, CROSSBOWMAN, 1));

    // Step 19 (`Block28`): five soldiers, trained at the headquarter's menu; the blacksmith
    // stands as their requirement (the soldier row names 128).
    train(&mut game, hq, SOLDIER, 5);
    assert!(
        run(&mut game, 3000, |g| has_units(g, SOLDIER, 5)),
        "{:?}",
        game.world().economy_refusals()
    );

    // Step 21 (`Block30`): upgrade the blacksmith to the workshop.
    assert!(!has_building(&mut game, BLACKSMITH, WORKSHOP, false));
    let upgrade = game
        .world()
        .rts_tables()
        .unwrap()
        .building(BLACKSMITH)
        .unwrap()
        .upgrades
        .iter()
        .find(|u| u.id == WORKSHOP)
        .expect("the blacksmith has the workshop upgrade")
        .clone();
    afford(&mut game, &upgrade.costs);
    game.world_mut().push_command(Command::Upgrade {
        building: smith,
        upgrade: WORKSHOP,
    });
    assert!(
        run(&mut game, 3000, |g| has_building(
            g, BLACKSMITH, WORKSHOP, false
        )),
        "{:?}",
        game.world().economy_refusals()
    );

    // Step 22 (`Block34`): a farm, then five crossbowmen from the headquarter's menu.
    let costs = game
        .world()
        .rts_tables()
        .unwrap()
        .building(FARM)
        .unwrap()
        .costs
        .clone();
    afford(&mut game, &costs);
    assert_eq!(game.world().population(HUMAN).limit, 10);
    place(&mut game, FARM, hq_at, builder);
    assert!(has_building(&mut game, FARM, 0, false));
    assert!(
        run(&mut game, 5000, |g| has_building(g, FARM, 0, true)),
        "{:?}",
        game.world().economy_refusals()
    );
    assert_eq!(game.world().population(HUMAN).limit, 15);
    train(&mut game, hq, CROSSBOWMAN, 5);
    assert!(
        run(&mut game, 3000, |g| has_units(g, CROSSBOWMAN, 5)),
        "{:?}",
        game.world().economy_refusals()
    );
    let pop = game.world().population(HUMAN);
    assert_eq!(pop.used, 10, "{pop:?}");
    let refusals = game.world().economy_refusals();
    assert_eq!(
        refusals.get(&Refusal::MissingRequirement),
        Some(&1),
        "{refusals:?}"
    );
    Some(Played {
        hash: game.world().state_hash(),
        ticks: game.world().tick(),
        silver_node_taken,
    })
}

#[test]
fn the_tutorials_rts_part_of_iron_fields_plays_and_repeats() {
    let Some(first) = play() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    eprintln!(
        "p301 RTS: {} ticks; the first silver node gave {}",
        first.ticks, first.silver_node_taken
    );
    let second = play().expect("the install was there a moment ago");
    assert_eq!(
        first.hash, second.hash,
        "the same orders give the same state"
    );
    assert_eq!(first.ticks, second.ticks);
}

#[test]
fn a_no_build_area_refuses_a_building_and_nothing_is_paid() {
    let Some(mut game) = p301() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // `p301_iron_fields` holds two no-build areas (chunk 1021), extent 20.
    let areas = game.world().no_build_areas().to_vec();
    assert_eq!(areas.len(), 2);
    assert!(areas.iter().all(|a| (a.extent - 20.0).abs() < 0.01));
    let footprint = game
        .world()
        .rts_tables()
        .unwrap()
        .building(BLACKSMITH)
        .unwrap()
        .footprint;
    for kind in [STONE, SILVER, LENYA] {
        game.action(
            "CScriptActionPlayerTransferGood",
            &[text(HUMAN), Arg::Int(i32::from(kind)), Arg::Int(5000)],
        );
    }
    for area in areas {
        // A dry point inside the area.
        let at = (0..400)
            .map(|k| {
                let a = k as f32 * 0.37;
                let r = (k % 18) as f32;
                [area.at[0] + r * a.cos(), area.at[1] + r * a.sin()]
            })
            .find(|at| {
                game.world().site_refusal(HUMAN, *at, footprint) == Some(Refusal::NoBuildArea)
            })
            .expect("a dry site inside the area");
        let count = game.world().entities().len();
        let stone = game.world().goods(HUMAN, STONE);
        let before = game
            .world()
            .economy_refusals()
            .get(&Refusal::NoBuildArea)
            .copied()
            .unwrap_or(0);
        game.world_mut().push_command(Command::PlaceBuilding {
            player: HUMAN.to_owned(),
            building: BLACKSMITH,
            at,
            builder: None,
        });
        game.world_mut().step();
        assert_eq!(game.world().entities().len(), count);
        assert_eq!(game.world().goods(HUMAN, STONE), stone);
        assert_eq!(
            game.world().economy_refusals().get(&Refusal::NoBuildArea),
            Some(&(before + 1))
        );
    }
}

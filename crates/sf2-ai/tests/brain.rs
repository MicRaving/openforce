// SPDX-License-Identifier: GPL-3.0-or-later
//! The construction side (`SF2-AI-PLANNER`, `-WORKERS`, `-TRAIN`, `-BRANCHES`, `-TECHWALK`):
//! the worker numbers, the branch walk with three and four slots at parameter 3 = 50/51, the
//! builders' priority, the roster pick and its gates, the blacklist and the build order on a fake
//! view, and a computer seat on the Gold PvP map `p321` for twenty-five minutes, twice over.
//!
//! Without `SPELLFORCE2_INSTALL` the `p321` test reports that it skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use sf2_ai::brain::economy::{house_cap, house_pressure};
use sf2_ai::brain::production::{
    roster_pick, worker_chances, worker_floor_met, worker_want, Pick, Trainable, WorkerWant,
};
use sf2_ai::brain::tech::{
    branch_slots, needs_met, next_branch, BuildingDef, Needs, UnitDef, UpgradeDef, WalkState,
};
use sf2_ai::brain::{choose, roll_strategy, Candidate, Facts, Plan, Race, Step};
use sf2_ai::{
    ActivationState, Brain, ClanParameter, ClanView, GameMode, Seats, SeenEntity, TechBook,
};
use sf2_data::ai::{AiData, Roster};
use sf2_data::factions::Faction;
use sf2_data::layers::LayerStack;
use sf2_game::{Command, Deposit, EntityClass, EntityId, Population, Product, Rng, UnitRef, World};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;

// ---------------------------------------------------------------------------------------------
// The numbers
// ---------------------------------------------------------------------------------------------

#[test]
fn the_worker_floor_is_even_and_at_least_four_or_twice_the_goods_kinds() {
    assert!(!worker_floor_met(2, 1));
    assert!(worker_floor_met(4, 1));
    assert!(!worker_floor_met(5, 1), "an odd number asks for one more");
    assert!(!worker_floor_met(4, 3), "three kinds want six");
    assert!(worker_floor_met(6, 3));
}

#[test]
fn the_worker_want_and_its_chances() {
    // 12 wanted places, one hall: 4 places, stretched to 6.
    assert_eq!(worker_want(2, 12, 1, 60), WorkerWant::Urgent);
    assert_eq!(worker_want(4, 12, 1, 60), WorkerWant::Normal);
    assert_eq!(worker_want(6, 12, 1, 60), WorkerWant::None);
    // The urgent band ends at sixteen workers.
    assert_eq!(worker_want(16, 40, 20, 60), WorkerWant::Normal);
    assert_eq!(worker_chances(GameMode::Skirmish, 0, 0, false), (50, 20));
    assert_eq!(worker_chances(GameMode::Skirmish, 2, 5, false), (40, 20));
    assert_eq!(worker_chances(GameMode::Campaign, 2, 20, false), (45, 15));
    assert_eq!(worker_chances(GameMode::Coop, 9, 20, true), (10, 0));
}

#[test]
fn a_house_is_wanted_without_a_limit_or_above_six_tenths_of_it() {
    assert!(house_pressure(0, 0, 0));
    assert!(!house_pressure(6, 0, 10));
    assert!(house_pressure(6, 1, 10));
    assert!(
        !house_pressure(99, 0, 100),
        "no more houses at a limit of 100"
    );
    assert_eq!(house_cap(GameMode::Campaign), 5);
    assert_eq!(house_cap(GameMode::Skirmish), 6);
}

#[test]
fn the_defence_wins_only_on_its_roll_and_the_resource_builder_first() {
    let (r, d, m) = (
        Some(Plan::Building(1)),
        Some(Plan::Building(2)),
        Some(Plan::Building(3)),
    );
    assert_eq!(choose(r, d, m, 50, false, 100), r);
    assert_eq!(choose(None, d, m, 50, false, 49), m);
    assert_eq!(choose(None, d, m, 50, false, 50), d);
    assert_eq!(choose(None, d, m, 10, false, 39), m, "never below 40");
    assert_eq!(choose(None, d, m, 100, false, 100), m, "p3 100: no defence");
    assert_eq!(
        choose(None, d, m, 50, true, 100),
        m,
        "a weak army comes first"
    );
    assert_eq!(choose(None, d, None, 50, true, 100), d);
    assert_eq!(roll_strategy(GameMode::Skirmish, 79), 1);
    assert_eq!(roll_strategy(GameMode::Skirmish, 80), 2);
    assert_eq!(roll_strategy(GameMode::Campaign, 49), 1);
    assert_eq!(roll_strategy(GameMode::Campaign, 74), 3);
    assert_eq!(roll_strategy(GameMode::Campaign, 75), 2);
}

fn walk(p3: u32, trainable: usize) -> WalkState {
    WalkState {
        construction_offensive: p3,
        trainable,
        flag7: false,
        flag9_or_10: false,
    }
}

#[test]
fn the_branch_walk_needs_three_or_four_slots_and_splits_at_fifty_and_fifty_one() {
    assert_eq!(branch_slots(49), 3);
    assert_eq!(branch_slots(50), 4);
    let both: Vec<Candidate> = [9, 10]
        .iter()
        .map(|id| Candidate { id: *id, note: 0 })
        .collect();
    let mut rng = Rng::stand_in();
    assert_eq!(next_branch(&both, &walk(49, 2), &mut rng), None);
    assert_eq!(next_branch(&both, &walk(49, 3), &mut rng), Some(9));
    assert_eq!(next_branch(&both, &walk(50, 3), &mut rng), None);
    assert_eq!(next_branch(&both, &walk(50, 4), &mut rng), Some(9));
    // At 51 the first pair's entry (9) does not name side 10.
    assert_eq!(next_branch(&both, &walk(51, 4), &mut rng), None);
    let ten = [Candidate { id: 10, note: 0 }];
    assert_eq!(next_branch(&ten, &walk(51, 4), &mut rng), Some(10));
    assert_eq!(next_branch(&ten, &walk(50, 4), &mut rng), None);
}

#[test]
fn the_later_pairs_follow_their_flags_and_an_excluded_dependency_wins_at_once() {
    let mut rng = Rng::stand_in();
    let pair = [Candidate { id: 14, note: 0 }];
    assert_eq!(next_branch(&pair, &walk(0, 3), &mut rng), None);
    let mut seen = walk(0, 3);
    seen.flag7 = true;
    assert_eq!(next_branch(&pair, &seen, &mut rng), Some(14));
    let excluded = [Candidate { id: 16, note: -1 }];
    assert_eq!(next_branch(&excluded, &walk(0, 3), &mut rng), Some(16));
    // The 11/12 roll picks one side; the other side's candidate then answers nothing.
    let human = [Candidate { id: 11, note: 0 }];
    let mut one = Rng::stand_in();
    let mut two = Rng::stand_in();
    assert_eq!(
        next_branch(&human, &walk(0, 3), &mut one),
        next_branch(&human, &walk(0, 3), &mut two)
    );
}

// ---------------------------------------------------------------------------------------------
// A fake book and a fake world
// ---------------------------------------------------------------------------------------------

const HQ: u16 = 131;
const FARM: u16 = 130;
const QUARRY: u16 = 115;
const CASTLE: u16 = 119;
const SHRINE: u16 = 124;
const HERO_HALL: u16 = 185;
const WORKER: u32 = 69;
const SPEAR: u32 = 70;
// The castle's units name it as a requirement (the castle row's list is their trainer).
const KNIGHT: u32 = 71;

fn building(id: u16, needs: &[u16], upgrades: &[u16], trains: &[u32]) -> BuildingDef {
    BuildingDef {
        id,
        faction: "Realm".into(),
        footprint: (3.0, 3.0),
        costs: vec![(1, 50)],
        needs: Needs {
            buildings: needs.to_vec(),
            upgrades: upgrades.to_vec(),
        },
        trains: trains.to_vec(),
        upgrades: Vec::new(),
        tower: false,
    }
}

fn unit(id: u32, pop: u8) -> UnitDef {
    UnitDef {
        id,
        pop,
        costs: vec![(1, 20)],
        needs: Needs::default(),
    }
}

fn book() -> TechBook {
    let mut book = TechBook::default();
    let mut hq = building(HQ, &[], &[], &[WORKER]);
    hq.upgrades.push(UpgradeDef {
        id: 11,
        time_ms: 30_000,
        costs: vec![(1, 30)],
        needs: Needs::default(),
    });
    for def in [
        hq,
        building(FARM, &[], &[], &[]),
        building(QUARRY, &[], &[], &[]),
        building(CASTLE, &[HQ], &[11], &[SPEAR, KNIGHT]),
        building(SHRINE, &[CASTLE], &[], &[]),
        building(HERO_HALL, &[HQ], &[11], &[]),
    ] {
        book.buildings.insert(def.id, def);
    }
    let mut spear = unit(SPEAR, 1);
    spear.needs.buildings = vec![CASTLE];
    let mut knight = unit(KNIGHT, 2);
    knight.needs.buildings = vec![CASTLE];
    for row in [unit(WORKER, 1), spear, knight] {
        book.units.insert(row.id, row);
    }
    book.blacklist.insert(HERO_HALL);
    book.rosters = vec![Roster::parse(
        Faction::Realm,
        "test",
        br#"<List Name="Valid"><Unit Id="70" Weight="3"/><Unit Id="71" Weight="1"/></List>"#,
    )
    .unwrap()];
    book
}

#[derive(Debug, Clone, Default)]
struct Fake {
    tick: u64,
    entities: Vec<SeenEntity>,
    stock: i64,
    population: Population,
    deposits: Vec<Deposit>,
    upgrades: BTreeMap<u32, Vec<u16>>,
}

impl ClanView for Fake {
    fn tick(&self) -> u64 {
        self.tick
    }
    fn map_size(&self) -> (u32, u32) {
        (128, 128)
    }
    fn entities(&self) -> Vec<SeenEntity> {
        self.entities.clone()
    }
    fn goods(&self, _player: &str, _kind: u8) -> i64 {
        self.stock
    }
    fn population(&self, _player: &str) -> Population {
        self.population
    }
    fn queued_units(&self, _building: EntityId) -> Vec<u32> {
        Vec::new()
    }
    fn deposits(&self) -> Vec<Deposit> {
        self.deposits.clone()
    }
    fn upgrades_done(&self, building: EntityId) -> Vec<u16> {
        self.upgrades.get(&building.0).cloned().unwrap_or_default()
    }
}

impl Fake {
    fn add_building(&mut self, kind: u16, complete: bool) -> EntityId {
        let id = EntityId(u32::try_from(self.entities.len()).unwrap());
        self.entities.push(SeenEntity {
            id,
            class: EntityClass::Building,
            kind: u32::from(kind),
            unit: None,
            position: [64.0, 64.0],
            alive: true,
            owner: Some("pl_AI".into()),
            complete,
        });
        id
    }
    fn add_figure(&mut self, unit: u32) {
        let id = EntityId(u32::try_from(self.entities.len()).unwrap());
        self.entities.push(SeenEntity {
            id,
            class: EntityClass::Figure,
            kind: unit,
            unit: Some(UnitRef {
                id: unit,
                category: 2,
            }),
            position: [60.0, 60.0],
            alive: true,
            owner: Some("pl_AI".into()),
            complete: false,
        });
    }
}

fn fake_with_workers(n: usize) -> Fake {
    let mut fake = Fake {
        stock: 5000,
        deposits: vec![Deposit {
            at: [90.0, 90.0],
            goods: 1,
            amount: 1000,
            resource: 6,
            remaining: 1000,
        }],
        ..Fake::default()
    };
    for _ in 0..n {
        fake.add_figure(WORKER);
    }
    fake.population = Population {
        workers: u32::try_from(n).unwrap(),
        ..Population::default()
    };
    fake
}

fn decide(brain: &mut Brain, fake: &mut Fake) -> Vec<Command> {
    let mut clan = sf2_ai::Clan::new("pl_AI");
    clan.activate(0);
    let out = brain.decide(&clan, fake);
    fake.tick += 10;
    out
}

fn placed(commands: &[Command]) -> Vec<u16> {
    commands
        .iter()
        .filter_map(|c| match c {
            Command::PlaceBuilding { building, .. } => Some(*building),
            _ => None,
        })
        .collect()
}

/// Let the brain decide and finish every building and upgrade it orders at once.
fn build_out(brain: &mut Brain, fake: &mut Fake, decisions: usize) -> Vec<u16> {
    let mut order = Vec::new();
    for _ in 0..decisions {
        let commands = decide(brain, fake);
        for command in &commands {
            match command {
                Command::PlaceBuilding { building, .. } => {
                    order.push(*building);
                    fake.add_building(*building, true);
                    if *building == FARM {
                        fake.population.limit += 5;
                    }
                }
                Command::Upgrade { building, upgrade } => {
                    order.push(*upgrade);
                    fake.upgrades.entry(building.0).or_default().push(*upgrade);
                }
                _ => {}
            }
        }
    }
    order
}

#[test]
fn the_build_order_is_house_goods_building_headquarters_then_the_branch() {
    let mut brain = Brain::new(book(), GameMode::Campaign, 1);
    let mut fake = fake_with_workers(4);
    let order = build_out(&mut brain, &mut fake, 40);
    assert_eq!(&order[..3], &[FARM, QUARRY, HQ], "{order:?}");
    // After the headquarters: its branch upgrade, the castle, then the shrine behind it.
    let branch: Vec<u16> = order
        .iter()
        .copied()
        .filter(|id| [11, CASTLE, SHRINE].contains(id))
        .collect();
    assert_eq!(branch, vec![11, CASTLE, SHRINE], "{order:?}");
    assert!(
        !order.contains(&HERO_HALL),
        "a blacklisted building is never built: {order:?}"
    );
    assert!(order.iter().filter(|id| **id == FARM).count() <= house_cap(GameMode::Campaign));
}

#[test]
fn a_blocked_requirement_blocks_the_branch() {
    let mut brain = Brain::new(book(), GameMode::Campaign, 1);
    let mut fake = fake_with_workers(4);
    fake.add_building(FARM, true);
    fake.add_building(QUARRY, true);
    fake.add_building(HQ, false);
    fake.population.limit = 50;
    for _ in 0..20 {
        assert!(placed(&decide(&mut brain, &mut fake)).is_empty());
    }
    // The headquarters stands but the castle's upgrade does not: only the upgrade is ordered.
    let hq = fake.entities.last_mut().unwrap();
    hq.complete = true;
    let mut commands = Vec::new();
    for _ in 0..5 {
        commands.extend(decide(&mut brain, &mut fake));
    }
    assert!(commands
        .iter()
        .any(|c| matches!(c, Command::Upgrade { upgrade: 11, .. })));
    assert!(placed(&commands).is_empty(), "{commands:?}");
    let book = book();
    let finished = BTreeSet::from([HQ]);
    assert!(!needs_met(
        &book.buildings[&CASTLE].needs,
        &finished,
        &BTreeSet::new()
    ));
    let race = Race::of(&[HQ], &[]).unwrap();
    let branches = book.branches(&race);
    assert_eq!(branches.len(), 1);
    assert_eq!(
        branches[0],
        vec![
            Step::Upgrade {
                building: HQ,
                upgrade: 11
            },
            Step::Building(CASTLE),
            Step::Building(SHRINE)
        ]
    );
}

#[test]
fn the_roster_pick_follows_the_weights_and_the_population_gate() {
    let book = book();
    let mut fake = fake_with_workers(4);
    let castle = fake.add_building(CASTLE, true);
    fake.population.limit = 20;
    // Three spearmen and no knight: the knight is the furthest below its weight share.
    for _ in 0..3 {
        fake.add_figure(SPEAR);
    }
    let facts = Facts::gather(&fake, "pl_AI");
    let can: BTreeMap<u32, Trainable> = [SPEAR, KNIGHT]
        .iter()
        .map(|unit| {
            (
                *unit,
                Trainable {
                    unit: *unit,
                    building: castle,
                },
            )
        })
        .collect();
    let reserved = BTreeMap::new();
    let pick = |facts: &Facts, reserved: &BTreeMap<u8, i64>| {
        roster_pick(&Pick {
            book: &book,
            facts,
            reserved,
            trainable: &can,
            airborne_seen: false,
        })
        .map(|t| t.unit)
    };
    assert_eq!(pick(&facts, &reserved), Some(KNIGHT));
    // The knight needs two population; one free slot leaves the spearman.
    let mut tight = facts.clone();
    tight.population.used = 19;
    assert_eq!(pick(&tight, &reserved), Some(SPEAR));
    tight.population.used = 20;
    assert_eq!(pick(&tight, &reserved), None);
    // Goods set aside for a building leave nothing to train with.
    assert_eq!(pick(&facts, &BTreeMap::from([(1u8, 5000i64)])), None);
}

#[test]
fn a_short_clan_trains_a_worker_first() {
    let mut brain = Brain::new(book(), GameMode::Campaign, 1);
    let mut fake = fake_with_workers(1);
    fake.add_building(HQ, true);
    fake.population.limit = 10;
    let commands = decide(&mut brain, &mut fake);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Train { unit: WORKER, .. })),
        "{commands:?}"
    );
}

#[test]
fn combat_units_wait_for_the_army_flag() {
    let mut brain = Brain::new(book(), GameMode::Campaign, 1);
    let mut fake = fake_with_workers(4);
    fake.add_building(FARM, true);
    fake.add_building(QUARRY, true);
    let hq = fake.add_building(HQ, true);
    fake.add_building(CASTLE, true);
    fake.upgrades.insert(hq.0, vec![11]);
    fake.population.limit = 90;
    let trains = |commands: &[Command]| {
        commands
            .iter()
            .any(|c| matches!(c, Command::Train { unit, .. } if *unit != WORKER))
    };
    for _ in 0..20 {
        assert!(!trains(&decide(&mut brain, &mut fake)), "no army flag yet");
    }
    brain
        .state_mut("pl_AI")
        .set_flag(sf2_ai::brain::FLAG_ARMY, 1);
    let mut any = false;
    for _ in 0..60 {
        any |= trains(&decide(&mut brain, &mut fake));
    }
    assert!(any);
}

#[test]
fn only_activation_kind_zero_has_a_construction_side() {
    use sf2_ai::StepHooks;
    let mut brain = Brain::new(book(), GameMode::Campaign, 1);
    let fake = fake_with_workers(1);
    let mut clan = sf2_ai::Clan::new("pl_AI");
    clan.activate(0);
    clan.params.set_parameter(ClanParameter::ActivationKind, 1);
    assert!(brain.construction(&mut clan, &fake).is_empty());
    assert!(brain.state("pl_AI").is_none());
}

// ---------------------------------------------------------------------------------------------
// p321, headless
// ---------------------------------------------------------------------------------------------

struct Gold {
    image: Vec<u8>,
    stack: LayerStack,
    data: AiData,
}

fn gold() -> Option<Gold> {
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
    let data = AiData::from_mount(&mount).ok()?;
    Some(Gold { image, stack, data })
}

/// What a run on `p321` ended with.
#[derive(Debug, PartialEq)]
struct Outcome {
    hash: u64,
    workers: u32,
    buildings: BTreeMap<u32, usize>,
    trained: u32,
    army: usize,
}

/// Ticks of the run: twenty-five minutes.
const RUN_TICKS: u64 = 15_000;

/// **Test setup, not a rule:** the first player with a kit takes it, gets the goods a long game
/// would have gathered and, when the kit holds no worker, one Realm worker beside its hall.
fn run(gold: &Gold) -> Outcome {
    let map = sf2_map::Map::parse(&gold.image).expect("the map parses");
    let mut world = World::load(&map, &gold.stack, Product::Gold).expect("the world loads");
    world.seed_rng(Rng::from_words(0x1234, 0x5678, 0x9abc));
    world.set_aggro_enabled(false);
    let (player, kit) = world
        .teams()
        .iter()
        .flat_map(|team| team.links.iter())
        .find(|link| !link.kit.is_empty())
        .map(|link| (link.player.clone(), link.kit.clone()))
        .expect("p321 has a kit player");
    let transfer = world.transfer_kit(Some(&gold.stack), &player, &kit);
    eprintln!("p321 {player} kit {kit}: {transfer:?}");
    if world.population(&player).workers == 0 {
        let hall = world
            .entities()
            .iter()
            .find(|e| e.class == EntityClass::Building && e.owner.as_deref() == Some(&player))
            .map(|e| [e.position[0], e.position[2]])
            .expect("the player's hall");
        world
            .spawn_figure(
                &gold.stack,
                sf2_game::Spawn {
                    unit: UnitRef {
                        id: WORKER,
                        category: 2,
                    },
                    level: 1,
                    tag: None,
                    owner: Some(&player),
                    at: [hall[0] + 8.0, hall[1]],
                },
            )
            .expect("a worker");
    }
    for kind in [1, 4, 5] {
        world.inventory_mut().transfer_good(&player, kind, 20_000);
    }
    let mut brain = Brain::new(
        TechBook::new(&gold.stack, &gold.data),
        GameMode::Skirmish,
        7,
    );
    let mut seats = Seats::new();
    seats.add(player.clone());
    assert_eq!(
        seats.activate(&mut world, &player, 0),
        Some(ActivationState::Inactive)
    );
    let mut trained = 0;
    for tick in 0..RUN_TICKS {
        for command in seats.before_tick(&mut world, &mut brain) {
            world.push_command(command);
        }
        world.step();
        trained += world
            .take_economy_events()
            .iter()
            .filter(|e| matches!(e, sf2_game::EconomyEvent::UnitTrained { .. }))
            .count() as u32;
        if tick % 5000 == 4999 && std::env::var_os("SF2_AI_TRACE").is_some() {
            let held: Vec<u32> = world
                .entities()
                .iter()
                .filter(|e| {
                    e.alive
                        && e.class == EntityClass::Building
                        && e.owner.as_deref() == Some(&player)
                })
                .map(|e| e.kind)
                .collect();
            let state = brain.state(&player).expect("state");
            eprintln!(
                "tick {tick}: pop {:?} buildings {held:?} plan {:?} order {:?} stats {:?}",
                world.population(&player),
                state.plan,
                state.unit_order,
                state.stats
            );
        }
    }
    eprintln!("refusals: {:?}", world.economy_refusals());
    let mut buildings = BTreeMap::new();
    for entity in world.entities() {
        if entity.alive
            && entity.owner.as_deref() == Some(&player)
            && entity.class == EntityClass::Building
            && world.building_complete(entity.id)
        {
            *buildings.entry(entity.kind).or_insert(0) += 1;
        }
    }
    let army = world
        .entities()
        .iter()
        .filter(|e| {
            e.alive
                && e.owner.as_deref() == Some(&player)
                && e.unit
                    .is_some_and(|u| u.category == 2 && !sf2_game::goods::is_worker(u.id))
        })
        .count();
    Outcome {
        hash: world.state_hash(),
        workers: world.population(&player).workers,
        buildings,
        trained,
        army,
    }
}

#[test]
fn p321_a_computer_seat_builds_its_base_and_two_runs_agree() {
    let Some(gold) = gold() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let first = run(&gold);
    eprintln!("p321 after {RUN_TICKS} ticks: {first:?}");
    // Counts reached by tick 15,000 on this seed (`SF2-AI-P321`).
    assert!(first.workers >= 16, "{first:?}");
    for row in [115, 116, 118, 119, 130, 131] {
        assert!(first.buildings.contains_key(&row), "no {row}: {first:?}");
    }
    assert!(
        first.buildings.get(&120).is_some_and(|n| *n >= 3),
        "{first:?}"
    );
    // The corrected train gate (`SF2-AI-TRAIN`): the seat's castle/headquarter orders a unit that
    // is not a worker.
    assert!(first.army >= 1, "no army unit trained: {first:?}");
    assert_eq!(run(&gold), first, "two runs of one seed are identical");
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The clan skeleton on a fake world and the headless P301 run (`SF2-AI-SEAT`, `SF2-AI-STEP`,
//! `SF2-AI-VIEW`, `SF2-AI-PARAMS`): the activation states, the ten parameters by their script id,
//! the once-per-second decision cadence and the engine's sub-step order, the view and its memory,
//! and one clan activated on P301 for sixty seconds twice over (same hash).
//!
//! Without `SPELLFORCE2_INSTALL` the P301 test reports that it skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf2_ai::clan::HOME_DEFAULT;
use sf2_ai::step::EmptyView;
use sf2_ai::{
    stagger_clock_units, ActivationState, Clan, ClanParameter, ClanView, Memory, NoopSteps,
    SeatStats, Seats, SeenEntity, StepHooks, SubStep, CLAN_PARAMETERS, CLOCK_UNITS_PER_SECOND,
    STEP_PERIOD,
};
use sf2_data::layers::LayerStack;
use sf2_game::{Command, Deposit, EntityClass, EntityId, Population, Product, Rng, UnitRef, World};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;

// ---------------------------------------------------------------------------------------------
// A fake world and recording hooks
// ---------------------------------------------------------------------------------------------

/// A fake world: a tick, a handful of entities, one player's goods and queues.
#[derive(Debug, Clone, Default)]
struct Fake {
    tick: u64,
    entities: Vec<SeenEntity>,
    goods: Vec<(String, u8, i64)>,
    queues: Vec<(EntityId, Vec<u32>)>,
    population: Population,
    deposits: Vec<Deposit>,
    hidden: Vec<EntityId>,
    /// The clan state the view keeps, as the world does (`SF2-AI-CLAN`).
    clans: std::collections::BTreeMap<String, Clan>,
}

impl ClanView for Fake {
    fn tick(&self) -> u64 {
        self.tick
    }

    fn map_size(&self) -> (u32, u32) {
        (64, 64)
    }

    fn entities(&self) -> Vec<SeenEntity> {
        self.entities.clone()
    }

    fn goods(&self, player: &str, kind: u8) -> i64 {
        self.goods
            .iter()
            .find(|(owner, goods, _)| owner == player && *goods == kind)
            .map_or(0, |(_, _, amount)| *amount)
    }

    fn population(&self, player: &str) -> Population {
        if player == "pl_AI" {
            self.population
        } else {
            Population::default()
        }
    }

    fn queued_units(&self, building: EntityId) -> Vec<u32> {
        self.queues
            .iter()
            .find(|(site, _)| *site == building)
            .map_or_else(Vec::new, |(_, units)| units.clone())
    }

    fn deposits(&self) -> Vec<Deposit> {
        self.deposits.clone()
    }

    fn visible(&self, _player: &str, id: EntityId) -> bool {
        !self.hidden.contains(&id)
    }

    fn clan(&self, player: &str) -> Option<Clan> {
        self.clans.get(player).cloned()
    }

    fn set_clan(&mut self, player: &str, clan: Clan) {
        self.clans.insert(player.to_string(), clan);
    }
}

fn seen(id: u32, owner: Option<&str>, class: EntityClass, alive: bool) -> SeenEntity {
    SeenEntity {
        id: EntityId(id),
        class,
        kind: 0,
        unit: (class == EntityClass::Figure).then_some(UnitRef {
            id: 70,
            category: 2,
        }),
        position: [id as f32, id as f32 * 2.0],
        alive,
        owner: owner.map(str::to_string),
        complete: class == EntityClass::Building,
    }
}

/// Hooks that record every sub-step they run.
#[derive(Debug, Default)]
struct Recorder {
    log: Vec<SubStep>,
    ready: bool,
    home_calls: u32,
}

impl Recorder {
    fn new() -> Self {
        Self {
            log: Vec::new(),
            ready: true,
            home_calls: 0,
        }
    }
}

impl StepHooks for Recorder {
    fn entity_hook(&mut self, _clan: &mut Clan, _view: &dyn ClanView) -> Vec<Command> {
        self.log.push(SubStep::EntityHook);
        Vec::new()
    }

    fn influence_phase(
        &mut self,
        _clan: &mut Clan,
        _view: &dyn ClanView,
        _phase: u8,
    ) -> Vec<Command> {
        self.log.push(SubStep::InfluencePhase);
        Vec::new()
    }

    fn home_point(&mut self, clan: &mut Clan, _view: &dyn ClanView) -> Vec<Command> {
        self.log.push(SubStep::HomePoint);
        self.home_calls += 1;
        clan.set_home([50.0, 60.0]);
        Vec::new()
    }

    fn registry_refresh(&mut self, _clan: &mut Clan, _view: &dyn ClanView) -> (bool, Vec<Command>) {
        self.log.push(SubStep::RegistryRefresh);
        (self.ready, Vec::new())
    }

    fn construction(&mut self, _clan: &mut Clan, _view: &dyn ClanView) -> Vec<Command> {
        self.log.push(SubStep::Construction);
        Vec::new()
    }

    fn military(&mut self, _clan: &mut Clan, _view: &dyn ClanView) -> Vec<Command> {
        self.log.push(SubStep::Military);
        Vec::new()
    }
}

// ---------------------------------------------------------------------------------------------
// The clan
// ---------------------------------------------------------------------------------------------

#[test]
fn a_clan_starts_inactive_and_its_states_are_the_engines_codes() {
    let mut clan = Clan::new("pl_AI");
    assert_eq!(clan.state(), ActivationState::Inactive);
    assert_eq!(clan.state().code(), 1);
    assert!(clan.groups.is_empty());
    assert_eq!(clan.home(), HOME_DEFAULT);
    assert!(clan.home_is_default());

    // 0x00A3D760: activation sets 2 and stores the clock the military ramp reads.
    assert_eq!(clan.activate(42), ActivationState::Inactive);
    assert_eq!(clan.state().code(), 2);
    assert!(clan.is_active());
    assert_eq!(clan.activation_clock, Some(42));

    // 0x00A3C940: deactivation sets 3.
    assert_eq!(clan.deactivate(), ActivationState::Active);
    assert_eq!(clan.state().code(), 3);
    assert!(!clan.is_active());

    assert_eq!(
        ActivationState::from_code(1),
        Some(ActivationState::Inactive)
    );
    assert_eq!(
        ActivationState::from_code(3),
        Some(ActivationState::Deactivated)
    );
    assert_eq!(ActivationState::from_code(4), None);

    clan.set_home([64.0, 96.0]);
    assert!(!clan.home_is_default());
    assert_eq!(clan.home(), [64.0, 96.0]);
}

#[test]
fn the_parameter_map_is_seeded_with_the_ten_defaults_and_the_script_ids_write_it() {
    let mut clan = Clan::new("pl_AI");
    assert_eq!(clan.params.len(), 10);
    assert_eq!(CLAN_PARAMETERS.len(), 10);
    for row in CLAN_PARAMETERS {
        assert_eq!(clan.params.get(row.id), row.default as i32, "id {}", row.id);
    }
    // 0x00A48050 answers -2 for a key the map does not hold; the port never writes key 10.
    assert_eq!(clan.params.get(10), -2);

    // AIAttackFrequencySet -> id 0 (bind.tsv / rtti.tsv vtable 0x00B973E4).
    assert_eq!(
        clan.params.set_parameter(ClanParameter::AttackFrequency, 3),
        Some(1)
    );
    assert_eq!(clan.params.get(0), 3);
    // AITroupSizeSet -> id 1, the shipped p410 value 20.
    clan.params.set_parameter(ClanParameter::TroupSize, 20);
    assert_eq!(clan.params.parameter(ClanParameter::TroupSize), 20);
    // AIUnitTimerSet Type = 6 (the generic stub 0x00A20870); p410 sends 15.
    clan.params.set(6, 15);
    assert_eq!(clan.params.parameter(ClanParameter::UnitTimerSeconds), 15);
    // A parameter the map lacks still reads its constructor default.
    assert_eq!(
        clan.params
            .parameter(ClanParameter::MilitaryOffensivePercent),
        100
    );
    let entries: Vec<(u8, u32)> = clan.params.entries().collect();
    assert_eq!(entries.first(), Some(&(0, 3)));
    assert_eq!(entries.len(), 10);
}

#[test]
fn the_group_registry_keeps_ids_and_members() {
    let mut clan = Clan::new("pl_AI");
    let standard = clan.groups.add("Standard");
    let defend = clan.groups.add("Defend");
    assert_ne!(standard, defend);
    assert_eq!(clan.groups.len(), 2);
    clan.groups
        .get_mut(standard)
        .unwrap()
        .members
        .push(EntityId(4));
    clan.groups
        .get_mut(standard)
        .unwrap()
        .members
        .push(EntityId(7));
    assert_eq!(clan.groups.get(standard).unwrap().name, "Standard");
    assert!(clan.groups.get(standard).unwrap().contains(EntityId(7)));
    assert_eq!(clan.groups.member_count(), 2);
    assert!(clan.groups.remove(defend).is_some());
    assert_eq!(clan.groups.len(), 1);
}

#[test]
fn the_influence_phase_counter_runs_zero_once_and_then_ten_ticks() {
    // Replaces `..._advances_once_per_tick_and_wraps`, which asserted 10 -> 0: the engine writes 0
    // after phase 10 and then increments (`0x00A3A706`), so phase 0 runs once (SF2-AI-INFLUENCE).
    let mut clan = Clan::new("pl_AI");
    let phases: Vec<u8> = (0..=20).map(|_| clan.influence.advance()).collect();
    let expected: Vec<u8> = std::iter::once(0).chain(1..=10).chain(1..=10).collect();
    assert_eq!(phases, expected);
    assert!(sf2_ai::Influence::phase_works(0));
    assert!(sf2_ai::Influence::phase_works(10));
    assert!(!sf2_ai::Influence::phase_works(1));
}

// ---------------------------------------------------------------------------------------------
// The step loop
// ---------------------------------------------------------------------------------------------

#[test]
fn a_seat_decides_once_per_game_second() {
    let mut seats = Seats::new();
    assert_eq!(seats.add("pl_AI"), Some(0));
    assert_eq!(seats.add("pl_AI"), None, "one seat per player");
    let mut view = Fake::default();
    let mut hooks = NoopSteps;
    seats.activate(&mut view, "pl_AI", 0);

    let mut decisions = Vec::new();
    for tick in 0..600 {
        view.tick = tick;
        let commands = seats.before_tick(&mut view, &mut hooks);
        assert!(commands.is_empty(), "the skeleton orders nothing");
        if seats.seat("pl_AI").unwrap().stats.last_step == Some(tick) {
            decisions.push(tick);
        }
    }
    // The first decision is due one second after activation (the stagger), then every second.
    assert_eq!(decisions.len(), 59);
    assert_eq!(*decisions.first().unwrap(), CLOCK_UNITS_PER_SECOND);
    assert_eq!(*decisions.last().unwrap(), 590);
    for pair in decisions.windows(2) {
        assert_eq!(pair[1] - pair[0], STEP_PERIOD);
    }
    let stats = &seats.seat("pl_AI").unwrap().stats;
    assert_eq!(stats.steps, 59);
    assert_eq!(stats.influence_phases, 59);
    assert_eq!(stats.commands, 0);
    assert_eq!(stats.substeps, 59 * 6);
    assert_eq!(stats.inactive_ticks, 0);
}

#[test]
fn seats_stagger_by_their_index_in_player_order() {
    let mut seats = Seats::new();
    assert_eq!(seats.add("pl_B"), Some(0));
    assert_eq!(seats.add("pl_A"), Some(0), "pl_A sorts first");
    assert_eq!(seats.index_of("pl_A"), Some(0));
    assert_eq!(seats.index_of("pl_B"), Some(1));
    assert_eq!(stagger_clock_units(0), 10, "0 means 10 in the engine");
    assert_eq!(stagger_clock_units(1), 1);
    assert_eq!(stagger_clock_units(9), 9);
    assert_eq!(stagger_clock_units(10), 10);

    let mut view = Fake::default();
    seats.activate(&mut view, "pl_A", 0);
    seats.activate(&mut view, "pl_B", 0);
    let mut hooks = NoopSteps;
    let mut first: Vec<(&str, u64)> = Vec::new();
    for tick in 0..25 {
        view.tick = tick;
        seats.before_tick(&mut view, &mut hooks);
        for player in ["pl_A", "pl_B"] {
            let seat = seats.seat(player).unwrap();
            if seat.stats.steps == 1 && seat.stats.last_step == Some(tick) {
                first.push((player, tick));
            }
        }
    }
    // pl_A is seat 0 (first decision at 10); pl_B is seat 1 (first at 1).
    assert_eq!(first, vec![("pl_B", 1), ("pl_A", 10)]);
}

#[test]
fn a_deactivated_seat_keeps_its_state_and_counts_its_idle_ticks() {
    let mut seats = Seats::new();
    seats.add("pl_AI");
    let mut view = Fake::default();
    let mut hooks = NoopSteps;
    seats.activate(&mut view, "pl_AI", 0);
    for tick in 0..=30 {
        view.tick = tick;
        seats.before_tick(&mut view, &mut hooks);
    }
    let before = seats.seat("pl_AI").unwrap().stats.clone();
    assert_eq!(before.steps, 3, "ticks 10, 20 and 30");
    let idle = before.inactive_ticks;
    assert_eq!(
        seats.deactivate(&mut view, "pl_AI"),
        Some(ActivationState::Active),
        "the previous state"
    );
    for tick in 31..=130 {
        view.tick = tick;
        seats.before_tick(&mut view, &mut hooks);
    }
    let after = seats.seat("pl_AI").unwrap().stats.clone();
    assert_eq!(
        after.steps, before.steps,
        "a deactivated seat does not decide"
    );
    assert_eq!(after.inactive_ticks, idle + 100);
    assert_eq!(after.commands, 0);
}

/// A clan a script switched off (`AIPlayerDeactivate` -> `World::deactivate_clan`) stops deciding
/// (`SF2-AI-ACTIVATION`, `SF2-AI-CLAN`); a later `PlayerActivate` sets state 2 again and the seat
/// picks the clan up without being told.
#[test]
fn a_script_deactivation_stops_the_seat_and_a_reactivation_resumes_it() {
    let Some(gold) = gold() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = world(&gold);
    let player = ai_player(&world);
    let mut seats = Seats::new();
    assert_eq!(seats.add(player.clone()), Some(0));
    // The script's own path: activation writes the world's clan state, not the seat.
    assert!(world.activate_clan(&player).is_some());
    let mut hooks = NoopSteps;
    let steps = |seats: &Seats| seats.seat(&player).expect("the seat").stats.steps;
    for _ in 0..100 {
        let _ = seats.before_tick(&mut world, &mut hooks);
        world.step();
    }
    let first = steps(&seats);
    assert!(first > 0, "the activated clan decides");

    world.deactivate_clan(&player);
    for _ in 0..100 {
        let _ = seats.before_tick(&mut world, &mut hooks);
        world.step();
    }
    assert_eq!(steps(&seats), first, "a deactivated clan decides nothing");

    assert!(world.activate_clan(&player).is_some());
    for _ in 0..100 {
        let _ = seats.before_tick(&mut world, &mut hooks);
        world.step();
    }
    assert!(steps(&seats) > first, "the reactivated clan decides again");
}

#[test]
fn the_tick_runs_the_sub_steps_in_the_engine_order() {
    let mut clan = Clan::new("pl_AI");
    clan.activate(0);
    let mut hooks = Recorder::new();
    let tick = sf2_ai::step::tick(&mut clan, &EmptyView::default(), &mut hooks);
    assert_eq!(tick.substeps, SubStep::ORDER);
    assert_eq!(hooks.log, SubStep::ORDER);
    assert_eq!(tick.phase, Some(0));
    assert!(tick.commands.is_empty());
    // The home hook resolved 128/128 to the map's home and is not asked again.
    assert_eq!(hooks.home_calls, 1);
    assert_eq!(clan.home(), [50.0, 60.0]);
    for _ in 0..20 {
        sf2_ai::step::tick(&mut clan, &EmptyView::default(), &mut hooks);
    }
    assert_eq!(hooks.home_calls, 1, "the home step runs only from 128/128");
}

#[test]
fn the_refresh_gate_skips_the_two_planning_steps_unless_parameter_five_is_one() {
    let mut clan = Clan::new("pl_AI");
    clan.activate(0);
    // Refresh answers 0 and parameter 5 is 0: neither planning step runs.
    let mut hooks = Recorder::new();
    hooks.ready = false;
    let gated = sf2_ai::step::tick(&mut clan, &EmptyView::default(), &mut hooks);
    assert_eq!(
        gated.substeps,
        vec![
            SubStep::EntityHook,
            SubStep::InfluencePhase,
            SubStep::HomePoint,
            SubStep::RegistryRefresh
        ]
    );

    // Parameter 5 == 1 un-gates them.
    clan.params.set_parameter(ClanParameter::ActivationKind, 1);
    let ungated = sf2_ai::step::tick(&mut clan, &EmptyView::default(), &mut hooks);
    assert_eq!(ungated.substeps, SubStep::ORDER);

    // A refresh that answers 1 always runs them.
    clan.params.set_parameter(ClanParameter::ActivationKind, 0);
    let mut hooks = Recorder::new();
    assert_eq!(
        sf2_ai::step::tick(&mut clan, &EmptyView::default(), &mut hooks).substeps,
        SubStep::ORDER
    );
}

// ---------------------------------------------------------------------------------------------
// The view
// ---------------------------------------------------------------------------------------------

fn populated() -> Fake {
    Fake {
        tick: 7,
        entities: vec![
            seen(1, Some("pl_AI"), EntityClass::Figure, true),
            seen(2, Some("pl_AI"), EntityClass::Building, true),
            seen(3, Some("pl_Foe"), EntityClass::Figure, true),
            seen(4, Some("pl_AI"), EntityClass::Figure, false),
        ],
        goods: vec![("pl_AI".to_string(), 2, 300)],
        queues: vec![(EntityId(2), vec![70, 71])],
        population: Population {
            used: 4,
            queued: 2,
            limit: 40,
            workers: 3,
            queued_workers: 0,
        },
        deposits: vec![Deposit {
            at: [10.0, 20.0],
            goods: 2,
            amount: 500,
            resource: 7,
            remaining: 480,
        }],
        hidden: Vec::new(),
        clans: std::collections::BTreeMap::new(),
    }
}

#[test]
fn the_view_answers_goods_population_queues_and_the_seats_own_entities() {
    let view = populated();
    assert_eq!(view.goods("pl_AI", 2), 300);
    assert_eq!(view.goods("pl_Foe", 2), 0);
    assert_eq!(view.population("pl_AI").limit, 40);
    assert_eq!(view.queued_units(EntityId(2)), vec![70, 71]);
    assert_eq!(view.queued_units(EntityId(9)), Vec::<u32>::new());
    assert_eq!(view.deposits().len(), 1);
    let own = view.own_entities("pl_AI");
    assert_eq!(own.len(), 2, "the building and the living figure");
    assert!(own[0].is_figure());
    assert!(own[1].is_building());
    assert_eq!(own[0].position, [1.0, 2.0]);
}

#[test]
fn the_sight_hook_sees_everything_until_a_fog_grid_exists() {
    let mut view = populated();
    let mut memory = Memory::default();
    memory.observe(&view, "pl_AI");
    assert_eq!(memory.len(), 4, "the port has no fog grid yet");
    assert_eq!(memory.observed_at(), Some(7));
    assert_eq!(memory.own("pl_AI").count(), 2);
    assert_eq!(
        memory.get(EntityId(3)).unwrap().owner.as_deref(),
        Some("pl_Foe")
    );

    // A view that hides one entity keeps it out of the memory.
    view.hidden.push(EntityId(3));
    let mut memory = Memory::default();
    memory.observe(&view, "pl_AI");
    assert_eq!(memory.len(), 3);
    assert!(memory.get(EntityId(3)).is_none());
}

// ---------------------------------------------------------------------------------------------
// P301 headless
// ---------------------------------------------------------------------------------------------

struct Gold {
    image: Vec<u8>,
    stack: LayerStack,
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
            k.ends_with(".map") && k.contains("/p301_")
        })?
        .to_owned();
    let image = mount.read(&key).ok()?;
    let stack = LayerStack::from_mount(&mount).ok()?;
    Some(Gold { image, stack })
}

fn world(gold: &Gold) -> World {
    let map = sf2_map::Map::parse(&gold.image).expect("the map parses");
    let mut world = World::load(&map, &gold.stack, Product::Gold).expect("the world loads");
    world.seed_rng(Rng::from_words(0x5F32, 0x0001, 0x0000));
    world
}

/// The map's AI player: the player-table row that owns the most figures and is not the human
/// team's link (on P301 `pl_Human` is not a row, SF2-SCRIPT-OPEN).
fn ai_player(world: &World) -> String {
    let humans = world.human_players();
    world
        .players()
        .iter()
        .map(|row| row.name.clone())
        .filter(|name| !humans.iter().any(|human| human == name))
        .max_by_key(|name| world.owned_count(name, EntityClass::Figure))
        .expect("p301 has a player row besides the human team")
}

/// One 60 s run: activate the clan, call the tick boundary before every world step, and answer
/// what the run produced.
fn run(gold: &Gold) -> (String, u64, SeatStats, usize, usize) {
    let mut world = world(gold);
    let player = ai_player(&world);
    let mut seats = Seats::new();
    assert_eq!(seats.add(player.clone()), Some(0));
    let now = world.tick();
    assert_eq!(
        seats.activate(&mut world, &player, now),
        Some(ActivationState::Inactive)
    );
    let mut hooks = NoopSteps;
    let mut commands = 0usize;
    for _ in 0..600 {
        let sent = seats.before_tick(&mut world, &mut hooks);
        commands += sent.len();
        for command in sent {
            world.push_command(command);
        }
        world.step();
    }
    let seat = seats.seat(&player).expect("the seat");
    (
        player,
        world.state_hash(),
        seat.stats.clone(),
        commands,
        seat.memory.len(),
    )
}

#[test]
fn p301_one_clan_activated_for_the_maps_ai_player_runs_sixty_seconds_deterministically() {
    let Some(gold) = gold() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let (player, hash, stats, commands, seen) = run(&gold);
    eprintln!(
        "p301: clan {player}, 60 s, {} decisions, {} commands, {seen} entities in memory, \
         hash {hash:#016x}",
        stats.steps, commands
    );
    assert_eq!(stats.steps, 59, "one decision per second after the stagger");
    assert_eq!(stats.influence_phases, 59);
    assert_eq!(commands, 0, "the skeleton orders nothing yet");
    assert!(seen > 0, "the seat saw the world");

    // Two runs of one seed are identical: the world hash, the counters and the memory size.
    let (again, again_hash, again_stats, again_commands, again_seen) = run(&gold);
    assert_eq!(again, player);
    assert_eq!(again_hash, hash);
    assert_eq!(again_stats, stats);
    assert_eq!(again_commands, commands);
    assert_eq!(again_seen, seen);
}

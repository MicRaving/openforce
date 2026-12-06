// SPDX-License-Identifier: GPL-3.0-or-later
//! The military half (`SF2-AI-MILITARY` and the entries after it): the ramp, the threshold, the
//! template composition, the flags combat sets, the attack and defend gates and the Clockwork
//! variant on a fake view, then the Gold PvP map `p321`: a seat whose army attacks within its
//! frequency, a raid on its base that raises a Defend group and a Clockwork seat's waves, each run
//! twice with the same result.
//!
//! Without `SPELLFORCE2_INSTALL` the `p321` tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use sf2_ai::brain::military::{
    compose, fill_random, group_threshold, jitter, top_up, troop_ramp, variant, PoolFigure,
    RaidKind, Variant, MINUTE,
};
use sf2_ai::brain::{
    FLAG_AIRBORNE_SEEN, FLAG_ARMY, FLAG_ATTACKED, FLAG_LOST, FLAG_NINE, FLAG_NO_TARGET, FLAG_TEN,
    FLAG_WORKER_LOST_AWAY, FLAG_WORKER_THREATENED,
};
use sf2_ai::{
    ActivationState, Brain, ClanParameter, ClanView, GameMode, Seats, SeenEntity, TechBook,
};
use sf2_data::ai::{AiData, AiGroups, Roster};
use sf2_data::factions::Faction;
use sf2_data::layers::LayerStack;
use sf2_game::{Command, Deposit, EntityClass, EntityId, Population, Product, Rng, UnitRef, World};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;

const GROUPS: &[u8] = br#"<AiGroups>
<Group Name="Random"><Member Category="Random"/></Group>
<Group Name="Standard"><Member Category="Healer" Percent="1"/><Member Category="Catapult" Percent="10"/><Member Category="Mage" Percent="10"/><Member Category="Airborn" Percent="10"/><Member Category="Ranged" Percent="30"/><Member Category="Random"/></Group>
<Group Name="Defend"><Member Category="Healer" Percent="5"/><Member Category="Rider" Percent="30"/><Member Category="Mage" Percent="10"/><Member Category="Airborn" Percent="10"/><Member Category="Ranged" Percent="30"/><Member Category="Random"/></Group>
<Group Name="FlyerOnly"><Member Category="Airborn" Percent="100"/><Member Category="Stop"/></Group>
<Group Name="RiderOnly"><Member Category="Rider" Percent="100"/><Member Category="Stop"/></Group>
<Group Name="LongRange"><Member Category="Ranged" Percent="50"/><Member Category="Random"/></Group>
</AiGroups>"#;

const SPEAR: u32 = 70;
const FLYER: u32 = 73;
const RIDER: u32 = 71;
const MAGE: u32 = 97;
const ARCHER: u32 = 75;
const WORKER: u32 = 69;
const PACT_WORKER: u32 = 82;
const HQ: u16 = 131;

fn book() -> TechBook {
    let mut book = TechBook {
        groups: AiGroups::parse("test", GROUPS).unwrap().templates,
        ..TechBook::default()
    };
    for (name, units) in [
        ("Airborn", vec![FLYER]),
        ("Rider", vec![RIDER]),
        ("Mage", vec![MAGE]),
        ("Ranged", vec![ARCHER]),
    ] {
        book.categories
            .insert(name.to_owned(), units.into_iter().collect());
    }
    book.airborne = BTreeSet::from([FLYER]);
    book.rosters = vec![Roster::parse(
        Faction::Realm,
        "test",
        br#"<List Name="Valid"><Unit Id="70" Weight="1"/></List>"#,
    )
    .unwrap()];
    book.buildings.insert(
        HQ,
        sf2_ai::brain::tech::BuildingDef {
            id: HQ,
            faction: "Realm".into(),
            footprint: (3.0, 3.0),
            costs: Vec::new(),
            needs: Default::default(),
            trains: vec![SPEAR],
            upgrades: Vec::new(),
            tower: false,
        },
    );
    book
}

fn figures(pool: &[(u32, u32)]) -> Vec<PoolFigure> {
    pool.iter()
        .map(|(id, unit)| PoolFigure {
            id: EntityId(*id),
            unit: *unit,
        })
        .collect()
}

#[test]
fn the_troop_size_ramps_from_the_start_to_the_target_over_the_ramp_minutes() {
    assert_eq!(troop_ramp(2, 5, 30, 0), 2);
    assert_eq!(
        troop_ramp(2, 5, 30, 15 * MINUTE),
        3,
        "3.5 is cut to a whole number"
    );
    assert_eq!(troop_ramp(2, 5, 30, 30 * MINUTE), 5);
    assert_eq!(troop_ramp(2, 5, 30, 90 * MINUTE), 5, "never above p1");
    assert_eq!(
        troop_ramp(8, 5, 30, 0),
        5,
        "a target below the start is the answer"
    );
    assert_eq!(troop_ramp(2, 20, 0, 0), 20);
}

#[test]
fn the_jitter_moves_a_fifth_either_way_and_the_threshold_has_a_floor_of_five() {
    let mut rng = Rng::stand_in();
    assert_eq!(jitter(2, &mut rng), 2, "a fifth of two is below one half");
    let drawn: BTreeSet<u32> = (0..200).map(|_| jitter(10, &mut rng)).collect();
    assert_eq!(drawn, BTreeSet::from([8, 9, 10, 11, 12]));
    assert_eq!(group_threshold(100, 20), 5);
    assert_eq!(group_threshold(0, 20), 20);
    assert_eq!(group_threshold(30, 20), 14);
    assert_eq!(group_threshold(80, 10), 5);
}

#[test]
fn a_template_is_walked_in_name_order_up_to_random_or_stop() {
    let book = book();
    let template = |name: &str| book.groups.iter().find(|g| g.name == name).unwrap().clone();
    let mut pool = figures(&[
        (1, SPEAR),
        (2, ARCHER),
        (3, ARCHER),
        (4, FLYER),
        (5, MAGE),
        (6, FLYER),
        (7, SPEAR),
        (8, SPEAR),
    ]);
    let mut members = Vec::new();
    let mut rng = Rng::stand_in();
    // Standard of twenty: two flyers and two mages by percent (Ranged sorts after Random and
    // is never reached), the rest at random up to the pool's end.
    assert!(compose(
        &template("Standard"),
        &book.categories,
        &mut pool,
        &mut members,
        20,
        &mut rng
    ));
    assert_eq!(&members[..3], &[EntityId(4), EntityId(6), EntityId(5)]);
    assert_eq!(members.len(), 8);
    assert!(pool.is_empty());
    // A strict template fails without its figures and leaves the pool alone.
    let mut pool = figures(&[(1, SPEAR), (2, FLYER)]);
    let mut members = Vec::new();
    assert!(!compose(
        &template("FlyerOnly"),
        &book.categories,
        &mut pool,
        &mut members,
        2,
        &mut rng
    ));
    assert!(members.is_empty() && pool.len() == 2);
    assert!(compose(
        &template("FlyerOnly"),
        &book.categories,
        &mut pool,
        &mut members,
        1,
        &mut rng
    ));
    assert_eq!(members, vec![EntityId(2)]);
}

#[test]
fn a_top_up_takes_pool_order_and_a_random_fill_stops_at_an_empty_pool() {
    let mut pool = figures(&[(1, SPEAR), (2, SPEAR), (3, SPEAR)]);
    let mut members = Vec::new();
    assert!(top_up(&mut pool, &mut members, 2));
    assert_eq!(members, vec![EntityId(1), EntityId(2)]);
    assert!(!top_up(&mut pool, &mut members, 5));
    assert_eq!(members.len(), 3);
    let mut pool = figures(&[(9, SPEAR)]);
    fill_random(&mut pool, &mut members, 4, &mut Rng::stand_in());
    assert_eq!(members.len(), 4);
    assert_eq!(variant(1, GameMode::Skirmish), Variant::Clockwork);
    assert_eq!(variant(0, GameMode::Skirmish), Variant::Pvp);
    assert_eq!(variant(0, GameMode::Campaign), Variant::Standard);
    assert_eq!(variant(0, GameMode::Coop), Variant::Coop);
}

// ---------------------------------------------------------------------------------------------
// A fake world
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct Fake {
    tick: u64,
    entities: Vec<SeenEntity>,
    health: BTreeMap<u32, f32>,
    population: Population,
}

impl ClanView for Fake {
    fn tick(&self) -> u64 {
        self.tick
    }
    fn map_size(&self) -> (u32, u32) {
        (512, 512)
    }
    fn entities(&self) -> Vec<SeenEntity> {
        self.entities.clone()
    }
    fn goods(&self, _player: &str, _kind: u8) -> i64 {
        0
    }
    fn population(&self, _player: &str) -> Population {
        self.population
    }
    fn queued_units(&self, _building: EntityId) -> Vec<u32> {
        Vec::new()
    }
    fn deposits(&self) -> Vec<Deposit> {
        Vec::new()
    }
    fn health(&self, id: EntityId) -> Option<f32> {
        self.health.get(&id.0).copied()
    }
    fn hostile(&self, _player: &str, _id: EntityId) -> bool {
        true
    }
}

impl Fake {
    fn push(&mut self, class: EntityClass, kind: u32, owner: &str, at: [f32; 2]) -> EntityId {
        let id = EntityId(u32::try_from(self.entities.len()).unwrap());
        self.entities.push(SeenEntity {
            id,
            class,
            kind,
            unit: (class == EntityClass::Figure).then_some(UnitRef {
                id: kind,
                category: 2,
            }),
            position: at,
            alive: true,
            owner: Some(owner.to_owned()),
            complete: class == EntityClass::Building,
        });
        id
    }
    fn figure(&mut self, unit: u32, at: [f32; 2]) -> EntityId {
        self.push(EntityClass::Figure, unit, "pl_AI", at)
    }
    fn enemy(&mut self, unit: u32, at: [f32; 2]) -> EntityId {
        self.push(EntityClass::Figure, unit, "pl_Foe", at)
    }
    fn kill(&mut self, id: EntityId) {
        self.entities[id.0 as usize].alive = false;
    }
}

fn base() -> Fake {
    let mut fake = Fake::default();
    fake.push(
        EntityClass::Building,
        u32::from(HQ),
        "pl_AI",
        [100.0, 100.0],
    );
    fake
}

struct Run {
    brain: Brain,
    clan: sf2_ai::Clan,
}

impl Run {
    fn new(mode: GameMode) -> Self {
        let mut clan = sf2_ai::Clan::new("pl_AI");
        clan.activate(0);
        Self {
            brain: Brain::new(book(), mode, 3),
            clan,
        }
    }
    fn set(&mut self, parameter: ClanParameter, value: u32) {
        self.clan.params.set_parameter(parameter, value);
    }
    /// One decision at `fake.tick` (the influence phase first, as the clan's tick runs it),
    /// then ten ticks pass.
    fn step(&mut self, fake: &mut Fake) -> Vec<Command> {
        use sf2_ai::StepHooks;
        let _ = sf2_ai::influence::step(&mut self.clan.influence, "pl_AI", fake);
        let out = self.brain.military(&mut self.clan, fake);
        fake.tick += 10;
        out
    }
    fn flag(&self, id: u8) -> u32 {
        self.brain.state("pl_AI").map_or(0, |s| s.flag(id))
    }
    fn raids(&self) -> Vec<(String, RaidKind, usize)> {
        let state = self.brain.state("pl_AI").unwrap();
        state
            .military
            .raids
            .iter()
            .map(|(id, raid)| {
                let group = self.clan.groups.get(*id).unwrap();
                (group.name.clone(), raid.kind, group.members.len())
            })
            .collect()
    }
}

#[test]
fn losses_and_new_enemies_set_the_clan_flags() {
    let mut fake = base();
    let worker = fake.figure(WORKER, [101.0, 100.0]);
    let soldier = fake.figure(SPEAR, [102.0, 100.0]);
    let mut run = Run::new(GameMode::Campaign);
    run.step(&mut fake);
    assert_eq!(
        (run.flag(FLAG_ATTACKED), run.flag(FLAG_LOST)),
        (0, 0),
        "the first look is the baseline"
    );
    // A worker that walked off after the friendly spread of the first tick and dies there.
    let far_worker = fake.figure(WORKER, [400.0, 400.0]);
    run.step(&mut fake);
    fake.kill(far_worker);
    run.step(&mut fake);
    assert_eq!(run.flag(FLAG_WORKER_LOST_AWAY), 1);
    assert_eq!(run.flag(FLAG_WORKER_THREATENED), 0);
    fake.kill(worker);
    run.step(&mut fake);
    assert_eq!(run.flag(FLAG_WORKER_THREATENED), 1);
    let mut run = Run::new(GameMode::Campaign);
    run.step(&mut fake);
    fake.kill(soldier);
    run.step(&mut fake);
    assert_eq!(run.flag(FLAG_LOST), 1);

    // A new enemy at home: flags 1 and 0; an airborne one flag 7, a mage 9, the Pact 10.
    let mut run = Run::new(GameMode::Campaign);
    run.step(&mut fake);
    fake.enemy(FLYER, [110.0, 100.0]);
    fake.enemy(MAGE, [400.0, 100.0]);
    fake.enemy(PACT_WORKER, [400.0, 110.0]);
    run.step(&mut fake);
    assert_eq!(run.flag(FLAG_LOST), 1);
    assert_eq!(run.flag(FLAG_ATTACKED), 1);
    assert_eq!(run.flag(FLAG_AIRBORNE_SEEN), 1);
    assert_eq!(run.flag(FLAG_NINE), 1);
    assert_eq!(run.flag(FLAG_TEN), 1);
}

#[test]
fn a_hit_sets_the_fight_flag_unless_parameter_nine_is_set() {
    for (gate, attacked) in [(0, 1), (1, 0)] {
        let mut fake = base();
        let soldier = fake.figure(SPEAR, [300.0, 300.0]);
        fake.health.insert(soldier.0, 100.0);
        let mut run = Run::new(GameMode::Campaign);
        run.set(ClanParameter::AttackGate, gate);
        run.step(&mut fake);
        fake.health.insert(soldier.0, 90.0);
        run.step(&mut fake);
        assert_eq!(run.flag(FLAG_ATTACKED), attacked, "p9 = {gate}");
        assert_eq!(run.flag(FLAG_WORKER_THREATENED), 0, "hit away from home");
    }
}

#[test]
fn a_standard_wave_needs_a_fight_and_waits_for_the_attack_frequency() {
    let mut fake = base();
    for i in 0..4 {
        fake.figure(SPEAR, [100.0 + i as f32, 100.0]);
    }
    fake.enemy(SPEAR, [400.0, 400.0]);
    let mut run = Run::new(GameMode::Campaign);
    run.set(ClanParameter::AttackFrequency, 2);
    for _ in 0..200 {
        run.step(&mut fake);
    }
    assert!(run.raids().is_empty(), "no fight yet: {:?}", run.raids());
    run.brain.state_mut("pl_AI").set_flag(FLAG_ATTACKED, 1);
    let start = fake.tick;
    let mut sent = None;
    for _ in 0..300 {
        run.step(&mut fake);
        if run.raids().iter().any(|r| r.1 == RaidKind::Attack) {
            sent = Some(fake.tick - 10);
            break;
        }
    }
    let sent = sent.expect("a wave");
    assert!(
        (2 * MINUTE..=2 * MINUTE + 10).contains(&(sent - start)),
        "{}",
        sent - start
    );
    let attack = run
        .raids()
        .into_iter()
        .find(|r| r.1 == RaidKind::Attack)
        .unwrap();
    assert_eq!(attack.0, "Standard");
    assert!(attack.2 >= 2);
    assert_eq!(run.flag(FLAG_ARMY), 1, "a fight asks for an army");
    // The next decision orders its members.
    let commands = run.step(&mut fake);
    assert!(
        commands.iter().any(|c| matches!(c, Command::Goto { .. })),
        "{commands:?}"
    );
}

#[test]
fn a_pvp_wave_needs_no_fight_and_a_full_pool_does_not_wait() {
    let mut fake = base();
    for i in 0..14 {
        fake.figure(SPEAR, [100.0 + i as f32, 100.0]);
    }
    fake.enemy(SPEAR, [400.0, 400.0]);
    let mut run = Run::new(GameMode::Skirmish);
    run.step(&mut fake);
    let raids = run.raids();
    assert!(raids.iter().any(|r| r.1 == RaidKind::Attack), "{raids:?}");
    // One special group of one figure beside it, at most four alive.
    assert!(raids.iter().any(|r| r.1 == RaidKind::Special && r.2 == 1));
    for _ in 0..30 {
        run.step(&mut fake);
    }
    assert!(
        run.raids()
            .iter()
            .filter(|r| r.1 == RaidKind::Special)
            .count()
            <= 4
    );
}

#[test]
fn no_enemy_anywhere_sets_flags_four_and_five_and_stops_the_waves() {
    let mut fake = base();
    for i in 0..14 {
        fake.figure(SPEAR, [100.0 + i as f32, 100.0]);
    }
    let mut run = Run::new(GameMode::Skirmish);
    for _ in 0..5 {
        run.step(&mut fake);
    }
    assert_eq!(run.flag(FLAG_NO_TARGET), 1);
    assert!(run.raids().iter().all(|r| r.1 != RaidKind::Attack));
}

#[test]
fn a_raid_at_home_raises_a_defend_group_and_an_empty_map_ends_it() {
    let mut fake = base();
    for i in 0..3 {
        fake.figure(SPEAR, [100.0 + i as f32, 100.0]);
    }
    let worker = fake.figure(WORKER, [104.0, 100.0]);
    fake.health.insert(worker.0, 50.0);
    let mut run = Run::new(GameMode::Campaign);
    run.step(&mut fake);
    let raider = fake.enemy(SPEAR, [112.0, 100.0]);
    fake.health.insert(worker.0, 40.0);
    run.step(&mut fake);
    assert_eq!(run.flag(FLAG_WORKER_THREATENED), 1);
    let defend = run
        .raids()
        .into_iter()
        .find(|r| matches!(r.1, RaidKind::Defend { .. }))
        .expect("a Defend group");
    assert_eq!(defend.0, "Defend");
    let commands = run.step(&mut fake);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Attack { target, .. } if *target == raider)),
        "{commands:?}"
    );
    // The raider dies and the group arrives: no spot is left, the flags fall and it disbands.
    fake.kill(raider);
    let ids: Vec<usize> = (0..fake.entities.len()).collect();
    for id in ids {
        if fake.entities[id].class == EntityClass::Figure && fake.entities[id].alive {
            fake.entities[id].position = [112.0, 100.0];
        }
    }
    for _ in 0..4 {
        run.step(&mut fake);
    }
    assert_eq!(run.flag(FLAG_WORKER_THREATENED), 0);
    assert!(run.raids().is_empty(), "{:?}", run.raids());
}

#[test]
fn the_army_flag_falls_once_four_special_groups_stand_and_the_pool_is_large() {
    let mut fake = base();
    for i in 0..40 {
        fake.figure(SPEAR, [100.0 + (i % 8) as f32, 100.0]);
    }
    fake.enemy(SPEAR, [400.0, 400.0]);
    let mut run = Run::new(GameMode::Campaign);
    run.brain.state_mut("pl_AI").set_flag(FLAG_ARMY, 1);
    for _ in 0..6 {
        run.step(&mut fake);
    }
    assert_eq!(
        run.raids()
            .iter()
            .filter(|r| r.1 == RaidKind::Special)
            .count(),
        4
    );
    assert_eq!(run.flag(FLAG_ARMY), 0);
}

#[test]
fn the_clockwork_seat_orders_a_unit_every_p6_seconds_and_a_wave_every_p0_minutes() {
    let mut fake = base();
    for i in 0..6 {
        fake.figure(SPEAR, [100.0 + i as f32, 100.0]);
    }
    fake.figure(WORKER, [100.0, 104.0]);
    fake.enemy(SPEAR, [400.0, 400.0]);
    let mut run = Run::new(GameMode::Campaign);
    run.set(ClanParameter::ActivationKind, 1);
    run.set(ClanParameter::UnitTimerSeconds, 15);
    run.set(ClanParameter::TroupSize, 2);
    run.set(ClanParameter::AttackFrequency, 1);
    let mut trains = Vec::new();
    let mut waves = Vec::new();
    for _ in 0..200 {
        let before = run
            .brain
            .state("pl_AI")
            .map_or(0, |s| s.military.stats.attacks);
        let at = fake.tick;
        for command in run.step(&mut fake) {
            if matches!(command, Command::Train { unit: SPEAR, .. }) {
                trains.push(at);
            }
        }
        if run.brain.state("pl_AI").unwrap().military.stats.attacks > before {
            waves.push(at);
        }
    }
    // 15 s are 150 ticks and the timer must be strictly past: every 160 on a 10-tick step.
    assert_eq!(&trains[..4], &[160, 320, 480, 640], "{trains:?}");
    assert_eq!(&waves[..3], &[0, 600, 1200], "{waves:?}");
    // Parameter 2 zero: the units still come, no wave goes.
    let mut run = Run::new(GameMode::Campaign);
    run.set(ClanParameter::ActivationKind, 1);
    run.set(ClanParameter::UnitTimerSeconds, 1);
    run.set(ClanParameter::MilitaryOffensivePercent, 0);
    let mut fake_two = fake.clone();
    for _ in 0..20 {
        run.step(&mut fake_two);
    }
    let state = run.brain.state("pl_AI").unwrap();
    assert_eq!(state.military.stats.attacks, 0);
    assert!(state.military.stats.waves_ordered >= 5);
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

/// The first two kit players of the map.
struct Match {
    world: World,
    me: String,
    home: [f32; 2],
    foe: String,
}

/// **Test setup, not a rule:** both kit players take their kits; the first gets `army` Realm
/// spearmen and a worker beside its hall.
fn set_up(gold: &Gold, army: usize) -> Match {
    let map = sf2_map::Map::parse(&gold.image).expect("the map parses");
    let mut world = World::load(&map, &gold.stack, Product::Gold).expect("the world loads");
    world.seed_rng(Rng::from_words(0x1234, 0x5678, 0x9abc));
    let kits: Vec<(String, String)> = world
        .teams()
        .iter()
        .flat_map(|team| team.links.iter())
        .filter(|link| !link.kit.is_empty())
        .map(|link| (link.player.clone(), link.kit.clone()))
        .collect();
    assert!(kits.len() >= 2, "{kits:?}");
    for (player, kit) in &kits[..2] {
        world.transfer_kit(Some(&gold.stack), player, kit);
    }
    let hall = |world: &World, player: &str| {
        world
            .entities()
            .iter()
            .find(|e| e.class == EntityClass::Building && e.owner.as_deref() == Some(player))
            .map(|e| [e.position[0], e.position[2]])
            .expect("a hall")
    };
    let me = kits[0].0.clone();
    let foe = kits[1].0.clone();
    let home = hall(&world, &me);
    for n in 0..army + 1 {
        let unit = if n == army { WORKER } else { SPEAR };
        world
            .spawn_figure(
                &gold.stack,
                sf2_game::Spawn {
                    unit: UnitRef {
                        id: unit,
                        category: 2,
                    },
                    level: 1,
                    tag: None,
                    owner: Some(&me),
                    // A column across the way east, so no figure stands in another's path.
                    at: [home[0] + 10.0, home[1] - 12.0 + n as f32 * 3.0],
                },
            )
            .expect("a figure");
    }
    Match {
        world,
        me,
        home,
        foe,
    }
}

fn seats_for(m: &mut Match, seats: &mut Seats) {
    seats.add(m.me.clone());
    let now = m.world.tick();
    assert_eq!(
        seats.activate(&mut m.world, &m.me, now),
        Some(ActivationState::Inactive)
    );
}

fn drive(m: &mut Match, brain: &mut Brain, seats: &mut Seats) {
    for command in seats.before_tick(&mut m.world, brain) {
        m.world.push_command(command);
    }
    m.world.step();
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[test]
fn p321_a_standard_group_forms_and_attacks_within_the_attack_frequency() {
    let Some(gold) = gold() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let run = || {
        // Six figures are fewer than troop plus threshold, so the first wave waits p0 minutes.
        let mut m = set_up(&gold, 6);
        let mut brain = Brain::new(
            TechBook::new(&gold.stack, &gold.data),
            GameMode::Skirmish,
            7,
        );
        let mut seats = Seats::new();
        seats_for(&mut m, &mut seats);
        let frequency = u64::from(
            m.world
                .clan_state(&m.me)
                .expect("the clan")
                .params
                .parameter(ClanParameter::AttackFrequency),
        );
        // Default p0 is one minute; allow the first decision's stagger.
        let mut first = None;
        for _ in 0..(frequency * MINUTE + 40) {
            drive(&mut m, &mut brain, &mut seats);
            let state = brain.state(&m.me);
            if first.is_none() {
                first = state.and_then(|s| s.military.stats.first_attack);
            }
        }
        let first = first.expect("an attack wave within p0 minutes");
        assert!(
            (frequency * MINUTE..=frequency * MINUTE + 30).contains(&first),
            "{first}"
        );
        let clan = m.world.clan_state(&m.me).expect("the clan");
        let wave: Vec<EntityId> = clan
            .groups
            .groups()
            .filter(|(_, g)| g.name == "Standard")
            .flat_map(|(_, g)| g.members.clone())
            .collect();
        // The wave walks out and attacks: among the six nearest cells with enemy presence the
        // map's creeps count too, so the first enemy it meets need not be the other player's.
        let mut engaged = None;
        for tick in 0..4 * MINUTE {
            drive(&mut m, &mut brain, &mut seats);
            let fights =
                wave.iter()
                    .find_map(|id| match m.world.running_chain(*id).map(|c| c.kind) {
                        Some(
                            sf2_game::ChainKind::AttackMelee { target }
                            | sf2_game::ChainKind::AttackRanged { target },
                        ) => Some(target),
                        _ => None,
                    });
            if let Some(target) = fights {
                let at = m
                    .world
                    .entity(target)
                    .map(|e| [e.position[0], e.position[2]]);
                engaged = Some((tick, at));
                break;
            }
        }
        let (after, at) = engaged.expect("the wave attacks an enemy");
        let away = at.map_or(0.0, |at| distance(at, m.home));
        eprintln!(
            "p321 {} vs {}: first wave at {first}, {} members, attacks an enemy {away:.0} from home \
             {after} ticks later, {:?}",
            m.me,
            m.foe,
            wave.len(),
            brain.state(&m.me).unwrap().military.stats
        );
        assert!(away > 40.0, "{away}");
        (
            m.world.state_hash(),
            brain.state(&m.me).unwrap().military.stats.clone(),
        )
    };
    assert_eq!(run(), run(), "two runs of one seed are identical");
}

#[test]
fn p321_a_raid_on_the_base_raises_a_defend_group() {
    let Some(gold) = gold() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let run = || {
        let mut m = set_up(&gold, 5);
        let mut brain = Brain::new(
            TechBook::new(&gold.stack, &gold.data),
            GameMode::Skirmish,
            7,
        );
        let mut seats = Seats::new();
        seats_for(&mut m, &mut seats);
        for _ in 0..30 {
            drive(&mut m, &mut brain, &mut seats);
        }
        let victim = m
            .world
            .entities()
            .iter()
            .find(|e| e.owner.as_deref() == Some(&m.me) && e.kind == WORKER && e.alive)
            .map(|e| e.id)
            .expect("the worker");
        let at = m.world.entity(victim).map(|e| e.position).unwrap();
        // Test setup: three raiders of the enemy appear beside the worker and strike it.
        let raiders: Vec<EntityId> = (0..3)
            .map(|n| {
                m.world
                    .spawn_figure(
                        &gold.stack,
                        sf2_game::Spawn {
                            unit: UnitRef {
                                id: SPEAR,
                                category: 2,
                            },
                            level: 1,
                            tag: None,
                            owner: Some(&m.foe),
                            at: [at[0] + 2.0, at[2] + n as f32],
                        },
                    )
                    .expect("a raider")
            })
            .collect();
        let mut formed = None;
        for tick in 0..100u64 {
            for raider in &raiders {
                if tick % 20 == 0 {
                    m.world.push_command(Command::Attack {
                        entity: *raider,
                        target: victim,
                    });
                }
            }
            drive(&mut m, &mut brain, &mut seats);
            let clan = m.world.clan_state(&m.me).expect("the clan");
            if formed.is_none() && clan.groups.groups().any(|(_, g)| g.name == "Defend") {
                formed = Some(tick);
            }
        }
        let stats = brain.state(&m.me).unwrap().military.stats.clone();
        eprintln!(
            "raid at home {:?}: Defend after {formed:?}, {stats:?}",
            m.home
        );
        assert!(formed.is_some(), "no Defend group: {stats:?}");
        assert!(stats.defends >= 1);
        (m.world.state_hash(), stats)
    };
    assert_eq!(run(), run(), "two runs of one seed are identical");
}

#[test]
fn p321_a_clockwork_seat_sends_a_wave_every_p0_minutes() {
    let Some(gold) = gold() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let run = || {
        let mut m = set_up(&gold, 12);
        let mut brain = Brain::new(
            TechBook::new(&gold.stack, &gold.data),
            GameMode::Skirmish,
            7,
        );
        let mut seats = Seats::new();
        seats.add(m.me.clone());
        {
            let clan = m.world.clan_state_or_insert(&m.me.clone());
            clan.params.set_parameter(ClanParameter::ActivationKind, 1);
            clan.params
                .set_parameter(ClanParameter::UnitTimerSeconds, 15);
            clan.params.set_parameter(ClanParameter::TroupSize, 3);
            clan.params.set_parameter(ClanParameter::AttackFrequency, 1);
        }
        let now = m.world.tick();
        seats.activate(&mut m.world, &m.me, now);
        for _ in 0..(3 * MINUTE + 60) {
            drive(&mut m, &mut brain, &mut seats);
        }
        let stats = brain.state(&m.me).unwrap().military.stats.clone();
        eprintln!("clockwork p321: {stats:?}");
        assert!(stats.attacks >= 3, "{stats:?}");
        for pair in stats.attack_ticks.windows(2) {
            assert_eq!(pair[1] - pair[0], MINUTE, "{stats:?}");
        }
        (m.world.state_hash(), stats)
    };
    assert_eq!(run(), run(), "two runs of one seed are identical");
}

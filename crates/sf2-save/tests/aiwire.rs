// SPDX-License-Identifier: GPL-3.0-or-later
//! The computer player in the two real drivers on the Gold install (`SF2-AI-SKIRMISH`,
//! `SF2-AI-CAMPAIGN`): a skirmish match on `p321` started through [`SkirmishGame::start`] with
//! two computer slots, and the Dragon Storm Westguard platform (`p410`), whose script activates
//! five clans, driven by [`CampaignGame`].
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;

use sf2_ai::brain::military::RaidKind;
use sf2_ai::brain::tech::RACES;
use sf2_ai::ActivationState;
use sf2_data::ai::ClanParameter;
use sf2_data::layers::LayerStack;
use sf2_game::{EntityClass, EntityId, Product, TravelRequest, World, DEFAULT_PLAYER};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};
use sf2_save::campaign::{CampaignGame, Files};
use sf2_save::{SkirmishError, SkirmishGame, SkirmishSlot, SlotKind};
use sf2_script::Arg;

pub(crate) const SEED: u64 = 0x5F32_0001;
pub(crate) const FIRST: &str = "pl_Player 1";
pub(crate) const SECOND: &str = "pl_Player 2";
/// The Realm and Pact race codes (`SF2-AI-RACES`).
pub(crate) const REALM: u8 = 1;
pub(crate) const PACT: u8 = 3;
const REALM_HQ: u32 = 131;
const PACT_HQ: u32 = 147;

pub(crate) struct Gold {
    pub(crate) mount: Rc<ProductMount>,
    pub(crate) stack: Rc<LayerStack>,
}

impl Gold {
    pub(crate) fn open(campaign: Campaign) -> Option<Gold> {
        let root =
            PathBuf::from(std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty())?);
        if !root.is_dir() {
            eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
            return None;
        }
        let mount = Installs::with_roots(Some(root), None, None)
            .open_campaign(campaign)
            .expect("the Gold install mounts");
        let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
        Some(Gold {
            mount: Rc::new(mount),
            stack: Rc::new(stack),
        })
    }

    pub(crate) fn files(&self) -> Files {
        let mount = Rc::clone(&self.mount);
        Rc::new(move |key: &str| mount.read(key).ok())
    }

    pub(crate) fn map(&self, code: &str) -> String {
        self.mount
            .mount()
            .keys()
            .into_iter()
            .find(|key| {
                let k = key.to_ascii_lowercase().replace('\\', "/");
                k.ends_with(".map") && k.contains(&format!("/{code}_"))
            })
            .expect("the map")
            .to_owned()
    }
}

pub(crate) fn slot(player: &str, kind: SlotKind, race: u8) -> SkirmishSlot {
    SkirmishSlot {
        player: player.to_owned(),
        kind,
        race,
        level: 9,
    }
}

pub(crate) fn duel(gold: &Gold) -> SkirmishGame {
    SkirmishGame::start(
        Rc::clone(&gold.stack),
        &gold.files(),
        &gold.map("p321"),
        Product::Gold,
        &[
            slot(FIRST, SlotKind::Computer, REALM),
            slot(SECOND, SlotKind::Computer, PACT),
        ],
        SEED,
    )
    .expect("the match starts")
}

fn buildings_of(world: &World, player: &str) -> Vec<u32> {
    world
        .entities()
        .iter()
        .filter(|e| {
            e.alive && e.class == EntityClass::Building && e.owner.as_deref() == Some(player)
        })
        .map(|e| e.kind)
        .collect()
}

fn figures_of(world: &World, player: &str) -> Vec<(EntityId, u32)> {
    world
        .entities()
        .iter()
        .filter(|e| e.alive && e.class == EntityClass::Figure && e.owner.as_deref() == Some(player))
        .filter_map(|e| Some((e.id, e.unit?.id)))
        .collect()
}

fn army_of(world: &World, player: &str) -> usize {
    figures_of(world, player)
        .iter()
        .filter(|(_, unit)| !sf2_game::goods::is_worker(*unit))
        .count()
}

fn at(world: &World, id: EntityId) -> [f32; 2] {
    let p = world.entity(id).unwrap().position;
    [p[0], p[2]]
}

/// A figure of `a` fights with a figure of `b` beside it.
fn clash(world: &World, a: &str, b: &str) -> bool {
    let theirs: Vec<[f32; 2]> = figures_of(world, b)
        .iter()
        .map(|(id, _)| at(world, *id))
        .collect();
    figures_of(world, a)
        .iter()
        .filter(|(id, _)| world.is_fighting(*id))
        .any(|(id, _)| {
            let p = at(world, *id);
            theirs
                .iter()
                .any(|q| (p[0] - q[0]).hypot(p[1] - q[1]) < 20.0)
        })
}

#[test]
fn a_skirmish_start_puts_a_headquarters_on_each_slot_and_switches_the_computer_on() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        return;
    };
    let map = gold.map("p321");
    let human = SkirmishGame::start(
        Rc::clone(&gold.stack),
        &gold.files(),
        &map,
        Product::Gold,
        &[
            slot(FIRST, SlotKind::Human, REALM),
            slot(SECOND, SlotKind::Computer, PACT),
        ],
        SEED,
    )
    .expect("the match starts");
    let world = human.game().world();
    assert_eq!(buildings_of(world, FIRST), [REALM_HQ]);
    assert_eq!(buildings_of(world, SECOND), [PACT_HQ]);
    for player in [FIRST, SECOND] {
        // The kit's goods are the whole start stock.
        assert_eq!((world.goods(player, 1), world.goods(player, 4)), (300, 300));
        assert_eq!(world.goods(player, 5), 0);
    }
    assert!(
        world.clan_state(FIRST).is_none(),
        "a human player is no clan"
    );
    let clan = world.clan_state(SECOND).expect("the computer's clan");
    assert_eq!(clan.state(), ActivationState::Active);
    // (9 + 1) * 3 / 5
    assert_eq!(clan.params.parameter(ClanParameter::Level), 6);
    assert!(human.ai().seats.seat(SECOND).is_some() && human.ai().seats.seat(FIRST).is_none());
    let workers = figures_of(world, SECOND).len();
    eprintln!("p321 start: {workers} figures for {SECOND}");
    assert!(workers > 0, "the headquarters brings its starting workers");

    let closed = SkirmishGame::start(
        Rc::clone(&gold.stack),
        &gold.files(),
        &map,
        Product::Gold,
        &[
            slot(FIRST, SlotKind::Computer, REALM),
            slot(SECOND, SlotKind::Closed, PACT),
        ],
        SEED,
    );
    assert!(matches!(closed, Err(SkirmishError::NoEnemies)));
}

/// Forty-five minutes of the duel at most.
const DUEL_TICKS: u64 = 27_000;

#[derive(Debug, PartialEq)]
struct Duel {
    end: u64,
    hashes: (u64, u64),
    trained: (u32, u32),
    peak_army: (usize, usize),
    clashes: u32,
    lost: (usize, usize),
    halls: (bool, bool),
}

/// Play until one side's headquarters is gone, or both armies have met in `CLASHES` looks, or
/// the tick limit.
fn play(gold: &Gold) -> Duel {
    let mut match_ = duel(gold);
    let mut seen: [BTreeSet<EntityId>; 2] = Default::default();
    let mut trained = [0u32; 2];
    let mut peak = [0usize; 2];
    let mut clashes = 0;
    let halls = |world: &World| {
        (
            buildings_of(world, FIRST).contains(&REALM_HQ),
            buildings_of(world, SECOND).contains(&PACT_HQ),
        )
    };
    while match_.game().world().tick() < DUEL_TICKS {
        match_.step();
        let tick = match_.game().world().tick();
        for event in match_.game_mut().world_mut().take_economy_events() {
            if let sf2_game::EconomyEvent::UnitTrained { building, .. } = event {
                match match_
                    .game()
                    .world()
                    .entity(building)
                    .and_then(|e| e.owner.as_deref())
                {
                    Some(FIRST) => trained[0] += 1,
                    Some(SECOND) => trained[1] += 1,
                    _ => {}
                }
            }
        }
        if !tick.is_multiple_of(50) {
            continue;
        }
        let world = match_.game().world();
        for (side, player) in [FIRST, SECOND].into_iter().enumerate() {
            seen[side].extend(
                figures_of(world, player)
                    .iter()
                    .filter(|(_, unit)| !sf2_game::goods::is_worker(*unit))
                    .map(|(id, _)| *id),
            );
            peak[side] = peak[side].max(army_of(world, player));
        }
        if clash(world, FIRST, SECOND) || clash(world, SECOND, FIRST) {
            clashes += 1;
        }
        if tick.is_multiple_of(1500) {
            for player in [FIRST, SECOND] {
                eprintln!(
                    "tick {tick} {player}: goods {}/{}/{} figures {} army {} buildings {:?} \
                     brain {:?} military {:?}",
                    world.goods(player, 1),
                    world.goods(player, 4),
                    world.goods(player, 5),
                    figures_of(world, player).len(),
                    army_of(world, player),
                    buildings_of(world, player),
                    match_.ai().brain.state(player).map(|s| s.stats),
                    match_.ai().brain.state(player).map(|s| &s.military.stats),
                );
            }
            eprintln!("clashes {clashes}");
        }
        let (first, second) = halls(world);
        if !first || !second || clashes >= CLASHES {
            break;
        }
    }
    let world = match_.game().world();
    let lost = |side: &BTreeSet<EntityId>| {
        side.iter()
            .filter(|id| world.entity(**id).is_some_and(|e| !e.alive))
            .count()
    };
    eprintln!("refusals: {:?}", world.economy_refusals());
    Duel {
        end: world.tick(),
        hashes: match_.hashes(),
        trained: (trained[0], trained[1]),
        peak_army: (peak[0], peak[1]),
        clashes,
        lost: (lost(&seen[0]), lost(&seen[1])),
        halls: halls(world),
    }
}

/// The looks (every five seconds) with the two armies at each other that decide a run.
const CLASHES: u32 = 12;

#[test]
fn p321_two_computer_seats_play_from_the_skirmish_start_to_a_fight_and_two_runs_agree() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        return;
    };
    let first = play(&gold);
    eprintln!("{first:?}");
    assert!(
        first.trained.0 > 0 && first.trained.1 > 0,
        "both seats train"
    );
    assert!(
        first.peak_army.0 > 0 && first.peak_army.1 > 0,
        "both seats field an army"
    );
    assert!(
        !first.halls.0 || !first.halls.1 || first.clashes >= CLASHES,
        "decided: a headquarters is gone or the armies fight"
    );
    assert_eq!(first, play(&gold), "two runs of one seed");
}

#[test]
fn a_skirmish_save_goes_on_as_the_unbroken_match() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        return;
    };
    let mut match_ = duel(&gold);
    for _ in 0..4_000 {
        match_.step();
    }
    let bytes = match_.save();
    let mut loaded = match_.load(&bytes, &gold.files()).expect("the save loads");
    assert_eq!(loaded.hashes(), match_.hashes());
    for tick in 1..=1_500_u32 {
        match_.step();
        loaded.step();
        if tick.is_multiple_of(100) {
            assert_eq!(loaded.hashes(), match_.hashes(), "after {tick} ticks");
        }
    }
}

const P401: &str = "addon1/map/Campaign/P401_Winterlight_Peak.map";
const P410: &str = "addon1/map/Campaign/P410_Westguard.map";
const CLANS: [&str; 5] = [
    "pl_Beast",
    "pl_Beast2",
    "pl_Undead",
    "pl_Undead2",
    "pl_Undead3",
];

/// A new Dragon Storm game carried to the Westguard platform and run into its first act: the
/// script ends the intro and activates its five clans.
fn westguard(gold: &Gold) -> CampaignGame {
    let mut game = CampaignGame::start(
        Campaign::DragonStorm,
        Rc::clone(&gold.stack),
        gold.files(),
        SEED,
        None,
    )
    .expect("a new campaign");
    travel(gold, &mut game, P410);
    assert!(
        game.build_failures().is_empty(),
        "{:?}",
        game.build_failures()
    );
    game
}

/// Carry the party to a map's first named portal point.
fn travel(gold: &Gold, game: &mut CampaignGame, map: &str) {
    let bytes = gold.mount.read(&sf2_save::campaign::file_key(map)).unwrap();
    let parsed = sf2_map::Map::parse(&bytes).expect("the map parses");
    let there = World::load(&parsed, &gold.stack, Product::Gold).expect("the map loads");
    let point = there
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Portal)
        .find_map(|e| e.tag.clone())
        .expect("a named portal point");
    game.travel(&TravelRequest {
        player: DEFAULT_PLAYER.to_owned(),
        map: map.to_owned(),
        point,
    })
    .expect("the travel");
}

fn active(game: &CampaignGame) -> Vec<&'static str> {
    CLANS
        .into_iter()
        .filter(|player| {
            game.game()
                .world()
                .clan_state(player)
                .is_some_and(|clan| clan.state() == ActivationState::Active)
        })
        .collect()
}

/// Figures of the five clans that are in an attack wave of their clan and fight beside a figure
/// of the party's player.
fn attackers(game: &CampaignGame) -> usize {
    let world = game.game().world();
    let party: Vec<[f32; 2]> = figures_of(world, DEFAULT_PLAYER)
        .iter()
        .map(|(id, _)| at(world, *id))
        .collect();
    CLANS
        .into_iter()
        .flat_map(|player| wave(game, player))
        .filter(|id| world.entity(*id).is_some_and(|e| e.alive) && world.is_fighting(*id))
        .filter(|id| {
            let p = at(world, *id);
            party
                .iter()
                .any(|q| (p[0] - q[0]).hypot(p[1] - q[1]) < 20.0)
        })
        .count()
}

/// The members of a clan's attack groups (`SF2-AI-MILITARY-PORT`).
fn wave(game: &CampaignGame, player: &str) -> Vec<EntityId> {
    let (Some(clan), Some(state)) = (
        game.game().world().clan_state(player),
        game.ai().brain.state(player),
    ) else {
        return Vec::new();
    };
    state
        .military
        .raids
        .iter()
        .filter(|(_, raid)| raid.kind == RaidKind::Attack)
        .filter_map(|(id, _)| clan.groups.get(*id))
        .flat_map(|group| group.members.iter().copied())
        .collect()
}

fn orders(game: &CampaignGame) -> u64 {
    CLANS
        .into_iter()
        .filter_map(|player| game.ai().seats.seat(player))
        .map(|seat| seat.stats.commands)
        .sum()
}

/// Run to the activation, then until the clans fight beside the party; answers the activation
/// and the attack ticks.
fn to_attack(game: &mut CampaignGame) -> (u64, u64) {
    let start = game.game().world().tick();
    while active(game).len() < CLANS.len() {
        let tick = game.game().world().tick() - start;
        assert!(tick < 3_000, "the intro never ended: {:?}", active(game));
        if tick == 1_500 {
            eprintln!("the intro is ended by its flag");
            game.script_action("CScriptActionMapFlagSetTrue", &[Arg::str("mf_EndIntroCS")]);
        }
        game.step().expect("a step");
    }
    let activated = game.game().world().tick();
    while attackers(game) == 0 {
        game.step().expect("a step");
        let tick = game.game().world().tick();
        if tick.is_multiple_of(600) {
            eprintln!(
                "tick {tick}: orders {} party {} clans {:?}",
                orders(game),
                figures_of(game.game().world(), DEFAULT_PLAYER).len(),
                CLANS.map(|p| (
                    figures_of(game.game().world(), p).len(),
                    wave(game, p).len()
                ))
            );
        }
        assert!(tick < activated + 18_000, "no clan wave reaches the party");
    }
    (activated, game.game().world().tick())
}

#[test]
fn p410_the_scripts_clans_attack_the_party_and_two_runs_agree() {
    let Some(gold) = Gold::open(Campaign::DragonStorm) else {
        return;
    };
    let run = || {
        let mut game = westguard(&gold);
        let ticks = to_attack(&mut game);
        assert!(orders(&game) > 0, "the clans ordered their figures");
        (ticks, game.hashes(), game.ai_hash())
    };
    let first = run();
    eprintln!("{first:?}");
    assert_eq!(first, run());
}

#[test]
fn p410_a_campaign_save_in_the_middle_of_the_attack_goes_on_identically() {
    let Some(gold) = Gold::open(Campaign::DragonStorm) else {
        return;
    };
    let mut game = westguard(&gold);
    to_attack(&mut game);
    let bytes = game.save();
    let mut loaded =
        CampaignGame::load(&bytes, Rc::clone(&gold.stack), gold.files()).expect("the save loads");
    assert_eq!(
        (loaded.hashes(), loaded.ai_hash()),
        (game.hashes(), game.ai_hash())
    );
    for tick in 1..=600_u32 {
        game.step().expect("a step");
        loaded.step().expect("a step");
        if tick.is_multiple_of(20) {
            assert_eq!(
                (loaded.hashes(), loaded.ai_hash()),
                (game.hashes(), game.ai_hash()),
                "at tick {}",
                game.game().world().tick()
            );
        }
    }
    // Leaving and coming back: the stored platform keeps its computer players.
    let left = (game.ai_hash(), active(&game));
    travel(&gold, &mut game, P401);
    assert!(active(&game).is_empty(), "the clans stay on their platform");
    travel(&gold, &mut game, P410);
    assert_eq!((game.ai_hash(), active(&game)), left);
}

#[test]
fn p410_the_script_actions_reach_the_seats_and_the_kit_word_switches_a_clan_on() {
    let Some(gold) = Gold::open(Campaign::DragonStorm) else {
        return;
    };
    let mut game = westguard(&gold);
    assert!(game.ai().seats.seat(DEFAULT_PLAYER).is_none());
    assert!(CLANS.iter().all(|p| game.ai().seats.seat(p).is_some()));
    assert!(
        active(&game).is_empty(),
        "no clan before the script says so"
    );

    // A transfer to a computer player: only a kit with the activation word switches it on.
    let kits = game.game().world().kits();
    let named = |on: bool| {
        kits.names()
            .find(|name| kits.kit(name).is_some_and(|kit| kit.activates() == on))
            .map(str::to_owned)
            .expect("p410 has both kinds of kit")
    };
    let (quiet, loud) = (named(false), named(true));
    let give = |game: &mut CampaignGame, player: &str, kit: &str| {
        game.script_action(
            "CScriptActionTransferPlayerkit",
            &[Arg::str(player), Arg::str(kit)],
        );
    };
    give(&mut game, "pl_Undead", &quiet);
    assert!(active(&game).is_empty(), "{quiet} switches nothing on");
    give(&mut game, "pl_Undead", &loud);
    assert_eq!(
        active(&game),
        ["pl_Undead"],
        "{loud} switches its receiver on"
    );

    for _ in 0..1_000 {
        game.step().expect("a step");
    }
    assert_eq!(
        active(&game).len(),
        CLANS.len(),
        "the intro activated the rest"
    );
    // Clans made of placed units only decide the military half until they have a hall or worker.
    for player in CLANS {
        let world = game.game().world();
        let can_build = buildings_of(world, player)
            .iter()
            .any(|kind| RACES.iter().any(|r| u32::from(r.headquarters) == *kind))
            || figures_of(world, player)
                .iter()
                .any(|(_, unit)| sf2_game::goods::is_worker(*unit));
        let placed = game
            .ai()
            .brain
            .state(player)
            .map_or(0, |s| s.stats.placed_orders);
        eprintln!("{player}: a hall or worker {can_build}, placed {placed}");
        assert!(can_build || placed == 0);
    }
    let steps = |game: &CampaignGame, player: &str| {
        game.ai().seats.seat(player).expect("a seat").stats.steps
    };
    let before = (steps(&game, "pl_Beast"), steps(&game, "pl_Undead"));
    assert!(before.0 > 0 && before.1 > 0);
    game.script_action("CScriptActionAiDeActivateClan", &[Arg::str("pl_Beast")]);
    for _ in 0..100 {
        game.step().expect("a step");
    }
    assert_eq!(
        steps(&game, "pl_Beast"),
        before.0,
        "a deactivated clan decides nothing"
    );
    assert!(steps(&game, "pl_Undead") > before.1);
}

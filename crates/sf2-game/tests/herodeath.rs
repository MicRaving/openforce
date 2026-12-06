// SPDX-License-Identifier: GPL-3.0-or-later
//! A dead party member on the Gold data, headless on `p300_westguard` (`SF2-HEROES-C-*`): the
//! corpse and its tag, the roster that keeps the hero, the Resurrect cast, the death clock and
//! the skull's game over, the scripted respawn.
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
use sf2_game::spells::SpellEvent;
use sf2_game::{
    CastTarget, Command, EntityId, HallRefusal, Phase, Spawn, SpellRefusal, UnitRef, Who, World,
    HALL_BUILDINGS, RECALL_SPELL, RESURRECT_SPELL, REVIVE_GOODS,
};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;

use crate::westguard::{fixture, load, Fixture};

const HUMAN: &str = "pl_Human";
const LYA: &str = "pl_HumanHeroLya";
const LYA_DEAD: &str = "pl_HumanHeroLya_DEAD";
const LYA_RECORD: u32 = 9;

fn tagged(world: &World, tag: &str) -> EntityId {
    world.living_tagged(tag).next().expect(tag).id
}

fn run(world: &mut World, ticks: u32) {
    for _ in 0..ticks {
        world.step();
    }
}

/// A new campaign with Lya in the roster and beside the avatar, ten ticks in.
fn party(fixture: &Fixture) -> (World, EntityId, EntityId) {
    let mut world = load(fixture);
    assert!(!world
        .start_campaign(&fixture.stack, 26, Some([100.0, 100.0]))
        .is_empty());
    let at = world.add_hero(&fixture.stack, HUMAN, LYA_RECORD).unwrap();
    let lya = world
        .spawn_hero(&fixture.stack, HUMAN, "HeroLya", [104.0, 100.0])
        .unwrap();
    assert_eq!(at, 0);
    run(&mut world, 10);
    let avatar = tagged(&world, "pl_HumanAvatar");
    (world, avatar, lya)
}

fn kill(world: &mut World, id: EntityId) {
    world.change_health(id, -1.0e9);
}

fn resurrect(world: &mut World, caster: EntityId, corpse: EntityId) {
    world.push_command(Command::Cast {
        caster,
        spell: RESURRECT_SPELL,
        target: CastTarget::Figure(corpse),
    });
}

/// Step until `tag` has a living carrier again.
fn until_alive(world: &mut World, tag: &str, limit: u32) -> EntityId {
    for _ in 0..limit {
        world.step();
        if let Some(e) = world.living_tagged(tag).next() {
            return e.id;
        }
    }
    panic!(
        "{tag} did not come back: {:?}",
        world.take_spell_events().last()
    );
}

#[test]
fn a_dead_hero_keeps_the_roster_entry_and_lies_under_the_dead_tag_until_the_rot() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let (mut world, _, lya) = party(&fixture);
    let sheet = world.sheet(HUMAN, Who::Hero(0)).unwrap().clone();
    let died = world.tick();
    kill(&mut world, lya);
    assert_eq!(world.living_tagged(LYA).count(), 0);
    assert_eq!(
        world.entities_tagged(LYA).count(),
        0,
        "renamed, not aliased"
    );
    let carriers: Vec<EntityId> = world.entities_tagged(LYA_DEAD).map(|e| e.id).collect();
    assert_eq!(carriers, [lya]);
    assert!(world.is_corpse(lya));
    assert_eq!(world.corpse_of(HUMAN, Who::Hero(0)), Some(lya));
    assert_eq!(world.sheet(HUMAN, Who::Hero(0)), Some(&sheet));
    // The clock: spawned at tick 0, died at tick 10, so nothing is owed.
    assert_eq!(world.skull_ends(HUMAN, Who::Hero(0)), Some(died + 1800));
    // The corpse lies for the whole 3 minutes of a hero figure.
    run(&mut world, 1799);
    assert_eq!(world.figure_phase(lya), Phase::Corpse);
    assert_eq!(world.entities_tagged(LYA_DEAD).count(), 1);
    run(&mut world, 2);
    assert_eq!(world.figure_phase(lya), Phase::Gone);
    assert!(!world.is_corpse(lya));
    assert_eq!(world.entities_tagged(LYA_DEAD).count(), 0);
    assert_eq!(world.player_rpg(HUMAN).unwrap().heroes.len(), 1);
    assert_eq!(world.sheet(HUMAN, Who::Hero(0)), Some(&sheet));
}

#[test]
fn the_avatar_resurrects_lya_at_her_corpse_with_her_sheet() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let (mut world, avatar, lya) = party(&fixture);
    let sheet = world.sheet(HUMAN, Who::Hero(0)).unwrap().clone();
    let full = world
        .entity(lya)
        .unwrap()
        .stats
        .as_ref()
        .unwrap()
        .max_health();
    kill(&mut world, lya);
    run(&mut world, 40);
    let corpse = world.entity(lya).unwrap().position;
    assert_eq!(world.can_resurrect(avatar, lya), Ok(()));
    let level = world.entity(avatar).unwrap().level;
    let mana = world.entity(avatar).unwrap().stats.as_ref().unwrap().mana;
    world.take_spell_events();
    resurrect(&mut world, avatar, lya);
    let back = until_alive(&mut world, LYA, 200);
    assert_ne!(back, lya, "a new figure");
    let figure = world.entity(back).unwrap();
    assert_eq!(
        [figure.position[0], figure.position[2]],
        [corpse[0], corpse[2]]
    );
    let stats = figure.stats.as_ref().unwrap();
    assert!(
        (stats.health - full * 0.1).abs() <= full * 0.02,
        "a tenth of {full}: {}",
        stats.health
    );
    assert!(stats.mana < stats.max_mana() * 0.05, "{}", stats.mana);
    assert_eq!(world.sheet(HUMAN, Who::Hero(0)), Some(&sheet));
    assert!(!world.is_corpse(lya));
    assert_eq!(world.entities_tagged(LYA_DEAD).count(), 0);
    assert_eq!(world.skull_ends(HUMAN, Who::Hero(0)), None);
    let paid = world.take_spell_events().into_iter().find_map(|e| match e {
        SpellEvent::Paid { mana, spell, .. } if spell == RESURRECT_SPELL => Some(mana),
        _ => None,
    });
    assert_eq!(paid, Some(160.0 * f32::from(level)), "of {mana}");
    // The rebuilt figure keeps what the job machine knows of her.
    assert_eq!(world.figure_radius(back), world.figure_radius(lya));
    assert_eq!(world.figure_phase(back), Phase::Alive);
    assert_eq!(world.figure_phase(lya), Phase::Gone);
}

#[test]
fn the_resurrect_button_refuses_the_living_the_poor_and_the_rotted() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let (mut world, avatar, lya) = party(&fixture);
    assert_eq!(
        world.can_resurrect(avatar, lya),
        Err(SpellRefusal::TargetGone)
    );
    kill(&mut world, lya);
    world.assign_pool(avatar, true, 1.0);
    assert_eq!(
        world.can_resurrect(avatar, lya),
        Err(SpellRefusal::NotEnoughMana)
    );
    resurrect(&mut world, avatar, lya);
    world.step();
    assert_eq!(world.spell_refusal_count(SpellRefusal::NotEnoughMana), 1);
    assert!(world.is_corpse(lya));
    world.assign_pool(avatar, true, 600.0);
    // A corpse does not resurrect anything.
    assert_eq!(world.can_resurrect(lya, lya), Err(SpellRefusal::CasterGone));
    run(&mut world, 1810);
    assert_eq!(
        world.can_resurrect(avatar, lya),
        Err(SpellRefusal::TargetGone)
    );
}

/// The avatar and Lya, 60 apart, with nobody else caring.
fn apart(fixture: &Fixture) -> (World, EntityId, EntityId) {
    let (mut world, avatar, lya) = party(fixture);
    let at = world.entity(avatar).unwrap().position;
    assert!(world.teleport(lya, [at[0] + 60.0, at[2]]));
    (world, avatar, lya)
}

#[test]
fn recall_brings_a_distant_hero_beside_the_avatar_for_mana() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let (mut world, avatar, lya) = apart(&fixture);
    assert_eq!(world.can_recall(avatar, lya), Ok(()));
    assert_eq!(world.recallable_heroes(HUMAN), [0]);
    world.take_spell_events();
    world.recall_hero(HUMAN, 0).unwrap();
    run(&mut world, 40);
    let (a, l) = (
        world.entity(avatar).unwrap().position,
        world.entity(lya).unwrap().position,
    );
    assert!(
        (a[0] - l[0]).hypot(a[2] - l[2]) < 5.0,
        "avatar {a:?} Lya {l:?}"
    );
    let level = world.entity(avatar).unwrap().level;
    let paid = world.take_spell_events().into_iter().find_map(|e| match e {
        SpellEvent::Paid { mana, spell, .. } if spell == RECALL_SPELL => Some(mana),
        _ => None,
    });
    assert_eq!(paid, Some(10.0 * f32::from(level)));
    // Beside the avatar now: no more Recall.
    assert_eq!(world.can_recall(avatar, lya), Err(SpellRefusal::TooNear));
    assert_eq!(world.recall_hero(HUMAN, 0), Err(SpellRefusal::TooNear));
    assert!(world.recallable_heroes(HUMAN).is_empty());
}

#[test]
fn recall_refuses_the_dead_the_fighting_and_the_poor() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let (mut world, avatar, lya) = apart(&fixture);
    world.assign_pool(avatar, true, 1.0);
    assert_eq!(
        world.can_recall(avatar, lya),
        Err(SpellRefusal::NotEnoughMana)
    );
    world.assign_pool(avatar, true, 600.0);
    // A hero of the player cannot recall: only the avatar.
    assert_eq!(world.can_recall(lya, lya), Err(SpellRefusal::WrongTarget));
    // An enemy beside Lya holds her.
    let at = world.entity(lya).unwrap().position;
    let enemy = world
        .entities()
        .iter()
        .find(|e| e.alive && e.stats.is_some() && world.is_hostile(lya, e.id))
        .map(|e| e.id)
        .expect("an enemy on the map");
    assert!(world.teleport(enemy, [at[0] + 3.0, at[2]]));
    assert!(world.is_entangled(lya));
    assert_eq!(world.can_recall(avatar, lya), Err(SpellRefusal::InCombat));
    kill(&mut world, enemy);
    assert!(!world.is_entangled(lya));
    assert_eq!(world.can_recall(avatar, lya), Ok(()));
    // A dead hero is not recalled; the Resurrect button is hers instead.
    kill(&mut world, lya);
    assert_eq!(world.can_recall(avatar, lya), Err(SpellRefusal::TargetGone));
    assert_eq!(world.recall_hero(HUMAN, 0), Err(SpellRefusal::TargetGone));
    assert_eq!(world.revivers(lya), [avatar]);
    let left = world.revive_ticks_left(HUMAN, Who::Hero(0)).unwrap();
    assert_eq!(world.dead_members(HUMAN), [(Who::Hero(0), left)]);
    assert!(left > 1700 && left <= 1800, "{left}");
}

#[test]
fn a_full_skull_is_the_players_game_over() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let (mut world, _, lya) = party(&fixture);
    kill(&mut world, lya);
    let ends = world.skull_ends(HUMAN, Who::Hero(0)).unwrap();
    while world.tick() <= ends {
        world.step();
    }
    assert!(!world.party_fallen(HUMAN));
    run(&mut world, 20);
    assert!(world.party_fallen(HUMAN));
    assert!(world.script_flags().player_out(HUMAN));
    assert_eq!(world.revivers(lya), [], "lost: the dead stay dead");
    assert_eq!(world.fallen_players(), [HUMAN]);
}

#[test]
fn a_scripted_spawn_revives_the_hero_and_the_avatar() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let (mut world, avatar, lya) = party(&fixture);
    kill(&mut world, lya);
    kill(&mut world, avatar);
    run(&mut world, 5);
    // `FigureHeroSpawn` on a dead hero: the corpse goes, a tenth of the health.
    let back = world
        .spawn_hero(&fixture.stack, HUMAN, "HeroLya", [101.0, 101.0])
        .unwrap();
    let stats = world.entity(back).unwrap().stats.as_ref().unwrap();
    assert_eq!(stats.health, stats.max_health() * 0.1);
    assert_eq!(stats.mana, 0.0);
    assert_eq!(world.entities_tagged(LYA_DEAD).count(), 0);
    assert!(!world.is_corpse(lya));
    // `AvatarSpawn` on a dead avatar.
    let again = world
        .spawn_avatar(&fixture.stack, HUMAN, [102.0, 102.0])
        .unwrap();
    assert_eq!(tagged(&world, "pl_HumanAvatar"), again);
    assert_eq!(world.entities_tagged("pl_HumanAvatar_DEAD").count(), 0);
    let stats = world.entity(again).unwrap().stats.as_ref().unwrap();
    assert_eq!(stats.health, stats.max_health() * 0.1);
    // Removing a dead hero drops the death.
    kill(&mut world, back);
    assert!(world.remove_hero(HUMAN, "HeroLya"));
    assert_eq!(world.skull_ends(HUMAN, Who::Hero(0)), None);
    run(&mut world, 1900);
    assert!(!world.party_fallen(HUMAN));
}

#[test]
fn the_second_carrier_of_a_tag_loses_it_while_the_first_corpse_has_the_dead_tag() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mut world = load(&fixture);
    let twin = |world: &mut World, x: f32| {
        world
            .spawn_figure(
                &fixture.stack,
                Spawn {
                    unit: UnitRef {
                        id: 83,
                        category: 1,
                    },
                    level: 1,
                    tag: Some("TestTwin"),
                    owner: None,
                    at: [x, 100.0],
                },
            )
            .unwrap()
    };
    let (a, b) = (twin(&mut world, 100.0), twin(&mut world, 103.0));
    kill(&mut world, a);
    kill(&mut world, b);
    let dead: Vec<EntityId> = world
        .entities_tagged("TestTwin_DEAD")
        .map(|e| e.id)
        .collect();
    assert_eq!(dead, [a]);
    assert_eq!(world.entity(b).unwrap().tag, None);
    assert_eq!(world.entities_tagged("TestTwin").count(), 0);
}

/// The Gold map `map` on the Shadow Wars stack, for the tests whose map has a Hero Hall.
fn gold_fixture(map: &str) -> Option<Fixture> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    if !path.is_dir() {
        return None;
    }
    let installs = Installs::with_roots(Some(path), None, None);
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
                .ends_with(&format!("/{map}"))
        })?
        .to_owned();
    let image = mount.read(&key).expect("the map image");
    let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
    Some(Fixture { image, stack })
}

#[test]
fn a_spawned_hero_pays_flash_and_is_refused_with_too_little_mana() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let (mut world, _, lya) = party(&fixture);
    assert!(
        world
            .entity(lya)
            .unwrap()
            .stats
            .as_ref()
            .unwrap()
            .player_class,
        "a spawned hero is of player class and pays mana"
    );
    // Level 3 changes the cost and the power the evaluator sees.
    world.entity_mut(lya).unwrap().level = 3;
    world.entity_mut(lya).unwrap().stats.as_mut().unwrap().level = 3;
    assert!(world.learn_spell(lya, 13, 1.0));
    let flash = world.spell_table().get(13).unwrap().clone();
    assert_eq!(flash.record.mana_cost(3), 525.0, "175 x level");
    world.assign_pool(lya, true, 1000.0);
    let at = world.entity(lya).unwrap().position;
    let enemy = world
        .entities()
        .iter()
        .find(|e| e.alive && e.stats.is_some() && world.is_hostile(lya, e.id))
        .map(|e| e.id)
        .expect("an enemy on the map");
    assert!(world.teleport(enemy, [at[0] + 5.0, at[2]]));
    let castle = |world: &mut World| {
        world.push_command(Command::Cast {
            caster: lya,
            spell: 13,
            target: CastTarget::Figure(enemy),
        });
    };
    world.take_spell_events();
    castle(&mut world);
    run(&mut world, 30);
    let paid = world.take_spell_events().into_iter().find_map(|e| match e {
        SpellEvent::Paid {
            mana, spell: 13, ..
        } => Some(mana),
        _ => None,
    });
    assert_eq!(paid, Some(525.0), "a level-3 hero pays 175 x 3");
    // Below the cost the cast is refused and pays nothing.
    run(&mut world, 60);
    world.assign_pool(lya, true, 500.0);
    world.take_spell_events();
    castle(&mut world);
    world.step();
    assert_eq!(world.spell_refusal_count(SpellRefusal::NotEnoughMana), 1);
    assert!(
        !world
            .take_spell_events()
            .iter()
            .any(|e| matches!(e, SpellEvent::Paid { .. })),
        "a refused cast pays nothing"
    );
}

#[test]
fn a_hero_hall_revives_a_dead_hero_for_lenya_at_the_hall() {
    let Some(fixture) = gold_fixture("p304_golden_fields.map") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mut world = load(&fixture);
    assert!(!world
        .start_campaign(&fixture.stack, 26, Some([100.0, 100.0]))
        .is_empty());
    world.add_hero(&fixture.stack, HUMAN, LYA_RECORD).unwrap();
    let lya = world
        .spawn_hero(&fixture.stack, HUMAN, "HeroLya", [104.0, 100.0])
        .unwrap();
    run(&mut world, 10);
    let halls = world.hero_halls(HUMAN);
    assert!(!halls.is_empty(), "p304 places Hero Halls of pl_Human");
    let hall = halls[0];
    let at = world.entity(hall).unwrap().position;
    assert!(HALL_BUILDINGS.contains(&world.entity(hall).unwrap().kind));
    assert_eq!(
        world.hall_revive_possible(hall, Who::Hero(0)),
        Err(HallRefusal::StillAlive)
    );
    assert_eq!(
        world.hall_revive_possible(hall, Who::Hero(4)),
        Err(HallRefusal::NotInRoster)
    );
    kill(&mut world, lya);
    run(&mut world, 40);
    let before = world.inventory().good(HUMAN, REVIVE_GOODS);
    world
        .inventory_mut()
        .transfer_good(HUMAN, REVIVE_GOODS, 1000);
    assert_eq!(
        world.hall_revive_possible(hall, Who::Hero(0)),
        Ok(()),
        "{:?}",
        world.hall_revivable(HUMAN)
    );
    let offered = world.hall_revivable(HUMAN);
    assert!(offered.contains(&(hall, Who::Hero(0))), "{offered:?}");
    assert!(offered.iter().all(|(_, who)| *who == Who::Hero(0)));
    world.push_command(Command::HallRevive {
        hall,
        who: Who::Hero(0),
    });
    world.step();
    let back = tagged(&world, LYA);
    assert_ne!(back, lya, "a new figure");
    let figure = world.entity(back).unwrap();
    assert_eq!([figure.position[0], figure.position[2]], [at[0], at[2]]);
    let stats = figure.stats.as_ref().unwrap();
    assert!((stats.health - stats.max_health() * 0.1).abs() <= 0.01);
    assert!(stats.mana < 0.01, "no mana on a revival");
    assert_eq!(
        world.inventory().good(HUMAN, REVIVE_GOODS),
        before + 1000 - 250
    );
    assert!(!world.is_corpse(lya));
    assert_eq!(world.entities_tagged(LYA_DEAD).count(), 0);
    assert_eq!(world.skull_ends(HUMAN, Who::Hero(0)), None);
}

#[test]
fn a_hero_hall_revives_the_avatar_for_500_and_refuses_past_the_window() {
    let Some(fixture) = gold_fixture("p304_golden_fields.map") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mut world = load(&fixture);
    assert!(!world
        .start_campaign(&fixture.stack, 26, Some([100.0, 100.0]))
        .is_empty());
    run(&mut world, 10);
    let halls = world.hero_halls(HUMAN);
    assert!(!halls.is_empty());
    let hall = halls[0];
    let at = world.entity(hall).unwrap().position;
    let avatar = tagged(&world, "pl_HumanAvatar");
    world
        .inventory_mut()
        .transfer_good(HUMAN, REVIVE_GOODS, 600);
    kill(&mut world, avatar);
    run(&mut world, 40);
    let before = world.inventory().good(HUMAN, REVIVE_GOODS);
    assert_eq!(world.hall_revive_possible(hall, Who::Avatar), Ok(()));
    let back = world.hall_revive(hall, Who::Avatar).unwrap();
    let figure = world.entity(back).unwrap();
    assert_eq!([figure.position[0], figure.position[2]], [at[0], at[2]]);
    assert_eq!(
        world.inventory().good(HUMAN, REVIVE_GOODS),
        before - 500,
        "500 of lenya"
    );
    assert_eq!(tagged(&world, "pl_HumanAvatar"), back);
    assert_eq!(world.entities_tagged("pl_HumanAvatar_DEAD").count(), 0);
    // Past the 1800-tick window a single player game's hall refuses the avatar.
    kill(&mut world, back);
    let ends = world.skull_ends(HUMAN, Who::Avatar).unwrap();
    while world.tick() <= ends {
        world.step();
    }
    assert_eq!(
        world.hall_revive_possible(hall, Who::Avatar),
        Err(HallRefusal::WindowOver)
    );
    run(&mut world, 20);
    assert!(world.party_fallen(HUMAN), "the skull ended the campaign");
}

#[test]
fn a_hall_that_is_not_a_hall_and_a_poor_player_are_refused() {
    let Some(fixture) = gold_fixture("p304_golden_fields.map") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mut world = load(&fixture);
    assert!(!world
        .start_campaign(&fixture.stack, 26, Some([100.0, 100.0]))
        .is_empty());
    world.add_hero(&fixture.stack, HUMAN, LYA_RECORD).unwrap();
    let lya = world
        .spawn_hero(&fixture.stack, HUMAN, "HeroLya", [104.0, 100.0])
        .unwrap();
    run(&mut world, 10);
    let not_hall = world
        .entities()
        .iter()
        .find(|e| {
            e.alive
                && e.class == sf2_game::EntityClass::Building
                && !HALL_BUILDINGS.contains(&e.kind)
        })
        .map(|e| e.id)
        .expect("a non-hall building on p304");
    assert_eq!(
        world.hall_revive_possible(not_hall, Who::Hero(0)),
        Err(HallRefusal::NotHall)
    );
    let hall = world.hero_halls(HUMAN)[0];
    kill(&mut world, lya);
    run(&mut world, 40);
    let have = world.inventory().good(HUMAN, REVIVE_GOODS);
    world
        .inventory_mut()
        .transfer_good(HUMAN, REVIVE_GOODS, -i32::try_from(have).unwrap_or(0));
    world
        .inventory_mut()
        .transfer_good(HUMAN, REVIVE_GOODS, 249);
    assert_eq!(
        world.hall_revive_possible(hall, Who::Hero(0)),
        Err(HallRefusal::NoGoods {
            cost: 250,
            have: 249
        })
    );
    assert_eq!(
        world.hall_revive(hall, Who::Hero(0)),
        Err(HallRefusal::NoGoods {
            cost: 250,
            have: 249
        })
    );
    assert!(world.is_corpse(lya), "a refusal changes nothing");
}

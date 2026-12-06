// SPDX-License-Identifier: GPL-3.0-or-later
//! The avatar from the player template, the hero roster, equipment and skills on the Gold data
//! (`SF2-HEROES-A-TEMPLATE`, `-A-STATS`, `-A-HEROADD`, `-A-SKILLS`), headless on `p300_westguard`.
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;

use sf2_game::{
    new_game_template, template_id_in, EntityId, HeroRefusal, Pools, SkillRefusal, StatBlock, Who,
    World,
};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;

use crate::westguard::{fixture, load, Fixture};

const HUMAN: &str = "pl_Human";

fn pools(health: u32, mana: u32, armour: u32) -> Pools {
    Pools {
        health,
        mana,
        armour,
    }
}

fn started(fixture: &Fixture, template: u32) -> World {
    let mut world = load(fixture);
    assert!(!world
        .start_campaign(&fixture.stack, template, Some([100.0, 100.0]))
        .is_empty());
    world
}

fn maxima(world: &World, id: EntityId) -> (f32, f32, f32) {
    let stats = world.entity(id).unwrap().stats.as_ref().unwrap();
    (stats.max_health(), stats.max_mana(), stats.armour)
}

fn tagged(world: &World, tag: &str) -> EntityId {
    world.living_tagged(tag).next().expect(tag).id
}

#[test]
fn the_new_game_dialog_names_the_template() {
    let Some(root) = std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty()) else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mount = Installs::with_roots(Some(root.into()), None, None)
        .open_campaign(Campaign::ShadowWars)
        .unwrap();
    for (campaign, template) in [(Campaign::ShadowWars, 26), (Campaign::DragonStorm, 107)] {
        let source = new_game_template(campaign).unwrap();
        let xml = mount
            .read(&source.dialog.to_ascii_lowercase())
            .expect("the dialog");
        assert_eq!(
            template_id_in(&String::from_utf8_lossy(&xml), source.key),
            Some(template),
            "{}",
            source.dialog
        );
    }
    assert_eq!(
        template_id_in("playertemplateid_addon1 = \"105\"", "playertemplateid"),
        None
    );
}

#[test]
fn a_new_shadow_wars_campaign_has_andurielle_at_level_one() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let world = started(&fixture, 26);
    let avatar = world.avatar_xp(HUMAN).unwrap();
    assert_eq!((avatar.level, avatar.xp, avatar.skill_points), (1, 0, 0));
    let rpg = world.player_rpg(HUMAN).unwrap();
    assert!(rpg.heroes.is_empty(), "template 26 names no heroes");
    let sheet = rpg.avatar.as_ref().unwrap();
    assert_eq!(sheet.unit.id, 24);
    assert_eq!(
        sheet.equipment.worn().collect::<Vec<_>>(),
        [(6, 172), (7, 173)]
    );
    assert_eq!(sheet.learned, BTreeSet::from([5]), "Basic Character");
    assert_eq!(
        world.stat_block(HUMAN, Who::Avatar).unwrap(),
        StatBlock {
            base: pools(500, 500, 0),
            equip: pools(110, 110, 10),
        }
    );
    let id = tagged(&world, "pl_HumanAvatar");
    assert_eq!(maxima(&world, id), (610.0, 610.0, 10.0));
    let stats = world.entity(id).unwrap().stats.as_ref().unwrap();
    assert_eq!((stats.health, stats.mana), (610.0, 610.0));
}

#[test]
fn a_chapter_template_brings_its_level_skills_and_heroes() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    // Template 27 `Lvl 04_Norimar`: avatar 25, heroes Bor and Lya.
    let world = started(&fixture, 27);
    let avatar = world.avatar_xp(HUMAN).unwrap();
    assert_eq!((avatar.level, avatar.xp), (4, 270));
    let rpg = world.player_rpg(HUMAN).unwrap();
    assert_eq!(rpg.heroes.len(), 2);
    assert_eq!(rpg.heroes[&0].template, "HeroBor");
    assert_eq!(rpg.heroes[&0].level, 3, "(4 x 4 + 3) / 5");
    assert!(world.living_tagged("pl_HumanHeroBor").next().is_some());
    assert!(world.living_tagged("pl_HumanHeroLya").next().is_some());
}

#[test]
fn heroes_enter_the_roster_then_spawn_and_grow_with_the_avatar() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mut world = started(&fixture, 26);
    let at = [110.0, 110.0];
    assert_eq!(
        world.spawn_hero(&fixture.stack, HUMAN, "HeroBor", at),
        Err(HeroRefusal::NotInRoster),
        "no entry, no figure"
    );
    assert_eq!(world.add_hero(&fixture.stack, HUMAN, 8), Ok(0));
    assert!(world.living_tagged("pl_HumanHeroBor").next().is_none());
    assert_eq!(
        world.add_hero(&fixture.stack, HUMAN, 8),
        Err(HeroRefusal::Present)
    );
    let bor = world.player_rpg(HUMAN).unwrap().heroes[&0].clone();
    // Level 1 beside a level-1 avatar; its one point buys Basic Character, the first automatic
    // node of its record.
    assert_eq!((bor.level, bor.skill_points), (1, 0));
    assert_eq!(bor.sheet.learned, BTreeSet::from([5]));
    assert_eq!(
        bor.sheet.equipment.worn().collect::<Vec<_>>(),
        [(6, 257), (7, 9)]
    );
    let id = world
        .spawn_hero(&fixture.stack, HUMAN, "herobor", at)
        .expect("the name ignores case");
    assert_eq!(tagged(&world, "pl_HumanHeroBor"), id);
    // 500 skill + 12 dagger + 72 chest health; 500 + 8 + 48 mana; 10 armour.
    assert_eq!(maxima(&world, id), (584.0, 556.0, 10.0));
    assert_eq!(
        world.spawn_hero(&fixture.stack, HUMAN, "HeroBor", at),
        Err(HeroRefusal::Spawned)
    );

    // Five heroes fill the party; the sixth plain one is refused, a companion still fits.
    for record in [9, 10, 11, 20] {
        world.add_hero(&fixture.stack, HUMAN, record).unwrap();
    }
    assert_eq!(
        world.add_hero(&fixture.stack, HUMAN, 107),
        Err(HeroRefusal::Full)
    );
    assert_eq!(
        world.add_hero(&fixture.stack, HUMAN, 25),
        Ok(5),
        "Nightsong"
    );

    // 270 xp is level 3: heroes follow to (3 x 4 + 3) / 5 = 3, one point per avatar level that
    // raised them, spent at once on the automatic path.
    let gain = world.add_avatar_xp(HUMAN, 270);
    assert_eq!(gain.levels, 2);
    let rpg = world.player_rpg(HUMAN).unwrap();
    assert_eq!(rpg.heroes[&0].level, 3);
    assert_eq!(rpg.heroes[&0].sheet.learned, BTreeSet::from([5, 6, 7]));
    assert_eq!(world.entity(id).unwrap().level, 3);
    assert_eq!(maxima(&world, id).0, 584.0 + 480.0, "two nodes of 240");

    assert!(world.remove_hero(HUMAN, "HeroBor"));
    assert!(world.living_tagged("pl_HumanHeroBor").next().is_none());
    assert!(!world.remove_hero(HUMAN, "HeroBor"));
}

#[test]
fn the_avatar_learns_with_points_and_equipment_moves_the_pools() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mut world = started(&fixture, 26);
    let id = tagged(&world, "pl_HumanAvatar");
    assert_eq!(
        world.learn_skill(HUMAN, Who::Avatar, 6),
        Err(SkillRefusal::NoPoint)
    );
    world.add_avatar_xp(HUMAN, 80);
    assert_eq!(world.skill_points(HUMAN, Who::Avatar), Some(1));
    assert_eq!(
        world.learn_skill(HUMAN, Who::Avatar, 7),
        Err(SkillRefusal::Requires)
    );
    world.change_health(id, -305.0);
    world.learn_skill(HUMAN, Who::Avatar, 6).expect("Combat");
    assert_eq!(world.skill_points(HUMAN, Who::Avatar), Some(0));
    let stats = world.entity(id).unwrap().stats.as_ref().unwrap();
    assert_eq!(stats.max_health(), 850.0);
    assert_eq!(stats.health, 425.0, "the pool keeps its fill ratio");
    assert_eq!(world.unequip(HUMAN, Who::Avatar, 7), Some(173));
    assert_eq!(maxima(&world, id), (750.0, 670.0, 0.0));
    assert_eq!(world.equip(HUMAN, Who::Avatar, 7, 173), None);
    assert_eq!(maxima(&world, id), (850.0, 770.0, 10.0));
}

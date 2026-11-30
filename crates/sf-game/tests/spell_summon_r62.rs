// SPDX-License-Identifier: GPL-3.0-or-later
//! A spell's summon is a pet of its caster (round 62, the owner's row "Summons by spell are
//! assigned wrong"; the Summon handler 0x007499B0, creation 0x006F65B0): creation task 12, the
//! follow link (0x006B6D10), the pet's own idle job 106 (0x006DEE90), no player order reaches
//! it, and it dies with its caster's mana or sector. Headless. Skips without install/corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::figure::figure_flags;
use sf_game::orders::Order;
use sf_game::units::UnitCatalog;
use sf_game::{Command, GridPlanner, JobId, World};

/// Summon Skeleton (SPELL-01 T2, line 29, job 23): Params {6000 ms upkeep, 1 mana, unit 609}.
const SUMMON_SKELETON: u16 = 31;

fn world() -> Option<World> {
    let (grid, install, map) = (
        greyfell_grid()?,
        install_root()?,
        corpus_map("map/campaign/000_Greyfell.map")?,
    );
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    world.units = Some(units);
    // The battle rules (race rows, faction matrix): without them every figure of one owner is a
    // friend and the pet's hostility to its caster (r68) cannot show.
    world.set_battle_rules(sf_game::BattleRules::from_database(&db));
    Some(world)
}

/// A caster of the player's side casts Summon Skeleton at itself and the spell's figure walks
/// the cast chain until the pet appears. A plain unit, not the avatar: the avatar's death flow
/// respawns it, which would out-race the upkeep test. Returns (caster, pet).
fn summon_for(world: &mut World) -> (u16, u16) {
    let units = world.units.clone().unwrap();
    let at = sf_game::Cell::new(62, 173);
    let mut caster = units
        .build_figure(1402, at, 1, 0)
        .expect("the caster unit builds");
    caster.cell = at;
    caster.destination = at;
    caster.owner = 1;
    let slot = world.free_slot().unwrap();
    world.insert(slot, caster);
    world.start_idle(slot);
    world.set_spellbook(slot, vec![SUMMON_SKELETON]);
    let f = world.figure_mut(slot).unwrap();
    f.stats.mana.base = 100;
    world
        .try_order_cast(slot, SUMMON_SKELETON, slot)
        .expect("the summon is cast");
    let mut planner = GridPlanner;
    let mut pet = None;
    for _ in 0..120 {
        world.step(&mut planner);
        pet = world
            .figures()
            .find(|(s, f)| *s != slot && f.master == slot)
            .map(|(s, _)| s);
        if pet.is_some() {
            break;
        }
    }
    let pet = pet.expect("the summon spawns a figure of the caster's side");
    assert_eq!(
        world.figure(pet).unwrap().owner,
        world.figure(slot).unwrap().owner,
        "the summon is of its caster's owner"
    );
    (slot, pet)
}

#[test]
fn a_summon_is_a_following_pet_of_its_caster() {
    let Some(mut world) = world() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (_hero, pet) = summon_for(&mut world);
    let f = world.figure(pet).unwrap();
    assert_eq!(f.job.task, sf_game::figure::KIND_PET, "creation task 12");
    assert_eq!(f.job.id, JobId::PET_IDLE, "the pet's routine job");
    // r68: the creation writes the master with the follow switch off (0x006F65B0 ->
    // 0x006B6D10(pet, caster, 0)); the pet idle keeps it by the master all the same.
    assert!(
        !f.has_flag(figure_flags::FOLLOW),
        "the master link without the follow flag"
    );
    assert_ne!(f.master, 0, "the pet follows its caster");
    // The pet keeps its battle check: it fights for the owner's side on its own.
    assert!(
        f.job.flags & sf_game::job::job_flags::CHECK_BATTLE
            == sf_game::job::job_flags::CHECK_BATTLE,
        "the pet's idle carries the battle check"
    );
}

/// r68 (owner: "the summon attacks the avatar"): the pet is of its caster's side. Its relation
/// race is its master's (0x006DA2C0 reads the master's race for a figure whose master is set
/// without the follow flag, which is how 0x006F65B0 links a summon), so a skeleton summoned by a
/// human is no enemy of the human - not in the battle check, not in the step check - and it
/// neither strikes its caster nor hunts it. Base: `enemies(pet, caster)` is true (undead vs
/// human) and the pet's battle check takes the caster as its target.
#[test]
fn a_summon_never_turns_on_its_caster() {
    let Some(mut world) = world() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (caster, pet) = summon_for(&mut world);
    let (c, p) = (
        world.figure(caster).unwrap().clone(),
        world.figure(pet).unwrap().clone(),
    );
    assert_eq!(
        world.relation_race_of(&p),
        c.race,
        "the pet is read by its master's race"
    );
    assert!(!world.enemies(&p, &c), "the pet is no enemy of its caster");
    assert!(!world.enemies(&c, &p), "the caster is no enemy of its pet");
    let life = c.stats.life.current();
    let mut planner = GridPlanner;
    for _ in 0..300 {
        world.step(&mut planner);
        let f = world.figure(pet).unwrap();
        assert!(
            !(f.job.target.kind == 1 && f.job.target.index == caster),
            "the pet never takes its caster as its target (job {:?})",
            f.job.id
        );
    }
    assert!(
        world.figure(caster).unwrap().stats.life.current() >= life,
        "the caster took no blow"
    );
    assert!(
        !world.figure(pet).unwrap().has_flag(figure_flags::DEAD),
        "the pet lives (its upkeep is paid)"
    );
}

/// r68: the pet fights for its caster's side - a monster hostile to the caster is the pet's
/// enemy too (the same relation, read by the master's race), and the pet's battle check takes
/// it on. A guard that the fix keeps the pet fighting (the goblin was its enemy on the base too).
#[test]
fn a_summon_fights_its_casters_enemy() {
    let Some(mut world) = world() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (caster, pet) = summon_for(&mut world);
    let at = world.figure(pet).unwrap().cell;
    // A goblin (unit 783, owner 0) two cells away: hostile to the human caster.
    let cell = world
        .spawn_cell(sf_game::Cell::new(at.x + 2, at.y), &[])
        .expect("a free cell by the pet");
    let goblin = world.spawn_figure(783, cell, 0).expect("the goblin spawns");
    let (c, p, g) = (
        world.figure(caster).unwrap().clone(),
        world.figure(pet).unwrap().clone(),
        world.figure(goblin).unwrap().clone(),
    );
    assert!(
        world.enemies(&c, &g),
        "sanity: the goblin is the caster's enemy"
    );
    assert!(world.enemies(&p, &g), "the goblin is the pet's enemy");
    let life = g.stats.life.current();
    let mut planner = GridPlanner;
    let mut engaged = false;
    for _ in 0..400 {
        world.step(&mut planner);
        let f = world.figure(pet).unwrap();
        let g = world.figure(goblin).unwrap();
        if (f.job.target.kind == 1 && f.job.target.index == goblin)
            || g.stats.life.current() < life
            || g.has_flag(figure_flags::DEAD)
        {
            engaged = true;
            break;
        }
    }
    assert!(engaged, "the pet takes on its caster's enemy");
}

#[test]
fn a_summon_takes_no_player_order() {
    let Some(mut world) = world() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (hero, pet) = summon_for(&mut world);
    let cell = world.figure(pet).unwrap().cell;
    // An attack order, a walk, a stop and a follow all refuse the pet.
    let attack = Command::Issue {
        figure: pet,
        order: Order::Attack {
            target: hero,
            all: false,
            forced: false,
        },
        mode: sf_game::orders::OrderMode::Now,
    }
    .apply(&mut world);
    assert!(!matches!(attack, sf_game::CommandResult::Issued(true)));
    Command::Walk {
        figure: pet,
        to: sf_game::Cell::new(cell.x + 5, cell.y),
        run: true,
    }
    .apply(&mut world);
    world.step(&mut GridPlanner);
    assert_eq!(
        world.figure(pet).unwrap().cell,
        cell,
        "the pet did not move"
    );
    let stop = Command::Stop { figure: pet }.apply(&mut world);
    assert_eq!(
        stop,
        sf_game::CommandResult::Done,
        "the command is absorbed"
    );
    assert_ne!(
        world.figure(pet).unwrap().job.task,
        sf_game::figure::KIND_PET + 1,
        "sanity: the pet keeps its kind"
    );
}

#[test]
fn a_summon_dies_when_its_caster_cannot_pay() {
    let Some(mut world) = world() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (caster, pet) = summon_for(&mut world);
    // The upkeep (1 mana every 6000 ms) cannot be paid out of an empty pool: the summon takes
    // the unsummon damage (0x007499B0's upkeep arm) within one upkeep cycle. The pool's base
    // goes to 0 so the regeneration (3 per 64 ticks, FIG-STAT) cannot refill it under the
    // test.
    let f = world.figure_mut(caster).unwrap();
    f.stats.mana.base = 0;
    f.stats.mana.used = 0;
    assert_eq!(world.figure(caster).unwrap().stats.mana.current(), 0);
    let mut planner = GridPlanner;
    let mut died = false;
    for _ in 0..90 {
        world.step(&mut planner);
        if world
            .figure(pet)
            .is_none_or(|f| f.has_flag(figure_flags::DEAD))
        {
            died = true;
            break;
        }
    }
    assert!(died, "the summon dies when the upkeep cannot be paid");
}

#[test]
fn the_casters_death_ends_the_summon_spell() {
    let Some(mut world) = world() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (caster, pet) = summon_for(&mut world);
    // The caster's death ends its spells (the figure-wide end, 0x006FF6F9): the summon's slot
    // is freed, so the upkeep stops. The pet is not its own spell holder; what happens to a
    // masterless pet afterwards is the follow rule's (0x006DF040), not the spell's.
    world.deal_damage(0, caster, 5000);
    assert!(
        world.figure(caster).unwrap().has_flag(figure_flags::DEAD),
        "the caster died"
    );
    let mut planner = GridPlanner;
    for _ in 0..10 {
        world.step(&mut planner);
    }
    assert!(
        world.handlers.spell_table.on_figure(pet).is_empty(),
        "the summon spell ended with its caster"
    );
}

#[test]
fn a_summon_dies_when_its_master_leaves_the_sector() {
    let Some(mut world) = world() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (hero, pet) = summon_for(&mut world);
    // The master far away, in another pathfinding sector (0x006DF040's sector-mismatch arm).
    let far = sf_game::Cell::new(10, 10);
    if world.grid.sector(far) == world.grid.sector(world.figure(pet).unwrap().cell) {
        println!("skip: the test cell is in the summon's sector");
        return;
    }
    world.figure_mut(hero).unwrap().cell = far;
    let mut planner = GridPlanner;
    let mut died = false;
    for _ in 0..30 {
        world.step(&mut planner);
        if world
            .figure(pet)
            .is_none_or(|f| f.has_flag(figure_flags::DEAD))
        {
            died = true;
            break;
        }
    }
    assert!(
        died,
        "a pet whose master left its sector dies, it does not stop following"
    );
}

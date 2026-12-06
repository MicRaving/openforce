// SPDX-License-Identifier: GPL-3.0-or-later
//! The six melee effect classes on the Gold stack (`SF2-RULES-E-MELEE`, `spells::melee_fx`): a
//! Stun freezes a low-level figure for its record's duration, keeps its chain from advancing and
//! drops an order, then thaws; the record's parameter 22 turns a higher level away; Bleed ticks the
//! over-time triple of its follow-up record; Frailty raises the damage a figure takes until its
//! budget is spent; Thunderstrike starts its follow-up record on the target; none of the classes
//! draws from the stream. Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf2_data::layers::LayerStack;
use sf2_game::combat::{AttackEntry, DamageRange, StrikeOptions, TypeNames};
use sf2_game::spells::melee_fx;
use sf2_game::stats::{FigureClass, FigureStats};
use sf2_game::{Command, EntityClass, EntityId, Product, Rng, SpellRefusal, World};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

struct Fixture {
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
            k.ends_with(".map") && k.contains("/p301_")
        })?
        .to_owned();
    let image = mount.read(&key).expect("the map image");
    let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
    Some(Fixture { image, stack })
}

fn world(fixture: &Fixture) -> World {
    let map = sf2_map::Map::parse(&fixture.image).expect("the map parses");
    let mut world = World::load(&map, &fixture.stack, Product::Gold).expect("the world loads");
    world.seed_rng(Rng::from_words(0x1234, 0x5678, 0x9abc));
    world.set_aggro_enabled(false);
    world.load_spells(&fixture.stack);
    world
}

/// Two of `p301`'s figures with hand-set stats: the caster at level 1 and the target at level 1.
fn pair(fixture: &Fixture, health: u16) -> (World, EntityId, EntityId) {
    let mut world = world(fixture);
    let ids: Vec<EntityId> = world
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Figure)
        .map(|e| e.id)
        .take(2)
        .collect();
    assert_eq!(ids.len(), 2, "p301 places figures");
    for id in &ids {
        let mut stats = FigureStats::from_values(health, 100, 0, 1, FigureClass::ClassTwo);
        // The tests count the damage a class deals; the NPC regeneration (`SF2-RULES-A-REGEN`)
        // would add 2 x level every four ticks on top of it.
        stats.regen_held = true;
        assert!(world.attach_stats(*id, stats));
    }
    (world, ids[0], ids[1])
}

fn stats(world: &World, id: EntityId) -> FigureStats {
    world.entity(id).unwrap().stats.clone().unwrap()
}

fn health(world: &World, id: EntityId) -> f32 {
    stats(world, id).health
}

fn set_level(world: &mut World, id: EntityId, level: u16) {
    if let Some(stats) = world.entity_mut(id).and_then(|e| e.stats.as_mut()) {
        stats.level = level;
    }
}

#[test]
fn the_stun_freezes_its_target_for_the_record_duration_and_then_thaws() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let (mut world, caster, target) = pair(&fixture, 500);

    // `src: 0x0083E980` + `SF2-RULES-E-MELEE`: command 0x43 is Stun, record 67 (16 = 6000 ms).
    assert!(world.apply_melee_fx(caster, 0x43, target));
    assert!(world.is_frozen(target), "the target is under the freeze");
    assert!(
        stats(&world, target)
            .statuses
            .contains(&melee_fx::FREEZE_STATUS),
        "the class adds the attack-speed status 0x40 (`src: 0x0089B670`)"
    );
    let start = world.tick();
    let effect = world
        .melee_effects_of(target)
        .into_iter()
        .next()
        .cloned()
        .expect("the freeze effect is kept");
    assert_eq!(effect.end - start, 60, "6000 ms = 60 ticks");

    // An order while frozen is dropped (`src: 0x008C9120`: the chain is held).
    world.push_command(Command::Goto {
        entity: target,
        target: [10.0, 10.0],
    });
    let before = world.entity(target).unwrap().position;
    world.step();
    let after = world.entity(target).unwrap().position;
    assert_eq!(before, after, "the frozen figure does not walk");
    assert_ne!(
        world.running_job(target),
        Some(sf2_game::JobKind::Goto),
        "the walk never started"
    );

    // Stand still until one tick past the end; the effect and its status are gone.
    for _ in 0..60 {
        world.step();
    }
    assert!(!world.is_frozen(target), "the freeze ended");
    assert!(
        !stats(&world, target)
            .statuses
            .contains(&melee_fx::FREEZE_STATUS),
        "the status ends with its effect"
    );
    assert!(world.melee_effects_of(target).is_empty());
}

#[test]
fn the_stun_commands_level_cap_turns_a_higher_level_away() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let (mut world, caster, target) = pair(&fixture, 500);
    // Record 67's `eval(22)` is 80 (kind 5: `round(v x power x power x 0.01 + 0.5)`); a
    // level-8 caster reaches a cap of 52, so a level-52 figure is caught and 53 is not
    // (`src: 0x008B7230` compares the figure's level with the parameter).
    set_level(&mut world, caster, 8);
    set_level(&mut world, target, 52);
    assert!(world.apply_melee_fx(caster, 0x43, target));
    assert!(world.is_frozen(target));

    let (mut world, caster, target) = pair(&fixture, 500);
    set_level(&mut world, caster, 8);
    set_level(&mut world, target, 53);
    assert!(world.apply_melee_fx(caster, 0x43, target));
    assert!(!world.is_frozen(target), "the level cap refuses the freeze");
    assert!(world.melee_effects_of(target).is_empty());

    // Record 71 has 2000 ms (`SF2-SPELLS-MELEE`, chunk 9002).
    let (mut world, caster, target) = pair(&fixture, 500);
    assert!(world.apply_melee_fx(caster, 0x47, target));
    let start = world.tick();
    let effect = world.melee_effects_of(target)[0].clone();
    assert_eq!(effect.end - start, 20, "2000 ms = 20 ticks");
}

#[test]
fn a_frozen_figure_does_not_advance_its_running_job() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let (mut world, caster, target) = pair(&fixture, 500);
    // A walk that takes many ticks: the target keeps its idle job paused while frozen.
    world.push_command(Command::Goto {
        entity: target,
        target: [
            world.entity(target).unwrap().position[0] + 6.0,
            world.entity(target).unwrap().position[2],
        ],
    });
    for _ in 0..3 {
        world.step();
    }
    let job = world.running_job(target);
    let walking = world.entity(target).unwrap().position;

    assert!(world.apply_melee_fx(caster, 0x47, target));
    for _ in 0..10 {
        world.step();
    }
    assert_eq!(
        world.entity(target).unwrap().position,
        walking,
        "the chain freeze holds the walk (job {job:?})"
    );
    assert!(world.is_frozen(target));
    // After the thaw the walk goes on.
    for _ in 0..20 {
        world.step();
    }
    assert!(!world.is_frozen(target));
    assert_ne!(
        world.entity(target).unwrap().position,
        walking,
        "the walk resumed"
    );
}

#[test]
fn bleed_ticks_its_follow_up_records_over_time() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // Record 291 names record 209 at parameter 19: 11 = 8 applications, 12 = 2000 ms,
    // 13 = 10 (kind 1 x power). With a level-1 caster that is 10 damage of type 3 every 20 ticks
    // (`src: 0x008B7630`, `0x008BBFA0`, `0x008BC400`).
    let (mut world, caster, target) = pair(&fixture, 500);
    let before = health(&world, target);
    assert!(world.apply_melee_fx(caster, 0x123, target));
    let effect = world.melee_effects_of(target)[0].clone();
    assert_eq!(
        effect.end,
        u64::MAX,
        "the over-time ends with its last tick"
    );
    let melee_fx::Kind::Bleed {
        amount,
        interval,
        total,
        applied,
        ..
    } = effect.kind
    else {
        panic!("Bleed keeps an over-time effect");
    };
    assert_eq!((amount, interval, total, applied), (10.0, 20, 8, 0));

    // The first application is one interval after the start (not on it).
    for _ in 0..20 {
        world.step();
    }
    assert_eq!(health(&world, target), before, "nothing yet");
    world.step();
    assert_eq!(
        health(&world, target),
        before - 10.0,
        "the first tick landed"
    );

    // Run the rest out: eight applications in all, then the effect removes itself.
    for _ in 0..140 {
        world.step();
    }
    assert_eq!(health(&world, target), before - 80.0);
    assert!(
        world.melee_effects_of(target).is_empty(),
        "the last application ended the effect"
    );
}

#[test]
fn frailty_raises_the_damage_a_figure_takes_until_its_budget_is_spent() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // Record 355: 9 = 150 (kind 1, so x power), 31 = 100 (%), 21 = 20000 ms. A level-1 caster
    // therefore raises every damage entry by 100 % of itself, 150 points in all, for 200 ticks
    // (`src: 0x008A1A90`, `0x008A1BF0`).
    let (mut world, caster, target) = pair(&fixture, 500);
    assert!(world.apply_melee_fx(caster, 0x163, target));
    let effect = world.melee_effects_of(target)[0].clone();
    assert_eq!(effect.end - effect.start, 200);
    let melee_fx::Kind::Frail { percent, budget } = effect.kind else {
        panic!("Frailty keeps a damage effect");
    };
    assert_eq!((percent, budget), (100.0, 150.0));

    let entry = AttackEntry {
        duration_ms: 1000,
        kind: 9,
        damage: vec![DamageRange {
            kind: 9,
            min: 50.0,
            max: 50.0,
        }],
    };
    let names = TypeNames::default();
    let options = StrikeOptions {
        ignore_hit_chance: true,
        difficulty: Default::default(),
    };
    let before = health(&world, target);
    // 50 of damage, raised by 50: 100 taken.
    world
        .strike(caster, target, &entry, &names, options)
        .unwrap();
    assert_eq!(health(&world, target), before - 100.0);
    // 100 of the budget is left: two more blows spend it (50 + 50).
    let before = health(&world, target);
    world
        .strike(caster, target, &entry, &names, options)
        .unwrap();
    assert_eq!(health(&world, target), before - 100.0);
    let before = health(&world, target);
    world
        .strike(caster, target, &entry, &names, options)
        .unwrap();
    assert_eq!(health(&world, target), before - 100.0);
    assert!(
        world.melee_effects_of(target).is_empty(),
        "the budget is spent"
    );
    // With no effect left the blow takes its plain 50.
    let before = health(&world, target);
    world
        .strike(caster, target, &entry, &names, options)
        .unwrap();
    assert_eq!(health(&world, target), before - 50.0);
}

#[test]
fn frailty_ends_with_its_duration() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let (mut world, caster, target) = pair(&fixture, 500);
    assert!(world.apply_melee_fx(caster, 0x163, target));
    for _ in 0..201 {
        world.step();
    }
    assert!(
        world.melee_effects_of(target).is_empty(),
        "20000 ms = 200 ticks"
    );
}

#[test]
fn thunderstrike_starts_the_record_at_parameter_19_on_the_target() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let (mut world, caster, target) = pair(&fixture, 500);
    // Record 259 names record 21 (`CGdSpellDivineBolt`) at parameter 19 (`src: 0x008B61F0`). That
    // class has no interpreter yet, so the world starts it and counts the refusal; the rule this
    // test proves is the start on the target with the caster's power.
    let before = world.spell_refusal_count(SpellRefusal::ClassNotBuilt);
    assert!(world.apply_melee_fx(caster, 0x103, target));
    assert_eq!(
        world.spell_refusal_count(SpellRefusal::ClassNotBuilt),
        before + 1,
        "the follow-up record was started and its class is not built"
    );
}

#[test]
fn the_effect_classes_roll_no_dice_of_their_own() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // `src: 0x008B7230`, `0x0089E830`, `0x008B6A40`, `0x008A1A90`, `0x008B61F0`, `0x008B7630`:
    // the level check is a comparison against the figure's level, so an application is free of the
    // stream. Only the damage a class causes afterwards (Bleed's ticks) draws.
    for spell in [0x43u32, 0x47, 0x103, 0x119, 0x123, 0x126, 0x15B, 0x163] {
        let (mut world, caster, target) = pair(&fixture, 500);
        let before = world.rng().words();
        assert!(world.apply_melee_fx(caster, spell, target), "{spell:#x}");
        assert_eq!(
            world.rng().words(),
            before,
            "{spell:#x} took no draw from the stream"
        );
    }
}

#[test]
fn a_cast_melee_command_stuns_the_figure_its_blow_hits() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // The whole switch: a figure ordered to cast Stun (0x43) walks into reach, its blow lands and
    // the hit step applies the class to the figure it hit (`src: 0x0088F500`, `0x0088E4B0`).
    let (mut world, caster, target) = pair(&fixture, 500);
    // The human team is hostile toward the creeps (`SF2-RULES-C-HATE`), so the cast is accepted.
    world.entity_mut(caster).unwrap().team = Some(4);
    world.entity_mut(target).unwrap().team = Some(3);
    assert!(world.learn_spell(caster, 0x43, 1.0));
    let mut entry = None;
    for resolved in fixture.stack.iter_chunk(9005) {
        if let Some(melee) = sf2_game::combat::AttackEntry::first_melee(
            &sf2_game::combat::AttackEntry::list_of(resolved.record),
            true,
        ) {
            entry = Some(melee.clone());
            break;
        }
    }
    let entry = entry.expect("a unit record with a melee attack");
    world.attach_attack(caster, entry);
    // Stand the target in reach of the caster's own spot.
    let from = {
        let e = world.entity(caster).unwrap();
        [e.position[0], e.position[2]]
    };
    if let Some(e) = world.entity_mut(target) {
        e.position[0] = from[0] + 1.0;
        e.position[2] = from[1];
    }
    world.push_command(Command::Cast {
        caster,
        spell: 0x43,
        target: sf2_game::CastTarget::Figure(target),
    });
    for _ in 0..300 {
        world.step();
        if world.is_frozen(target) {
            break;
        }
    }
    assert!(
        world.is_frozen(target),
        "the blow landed and the follow-up froze the target (chains {:?}, refusals {:?})",
        world.chains_of(caster),
        world.spell_refusals()
    );
    assert!(
        stats(&world, target)
            .statuses
            .contains(&melee_fx::FREEZE_STATUS),
        "the attack-speed status is on the figure the blow hit"
    );
}

#[test]
fn two_identical_runs_agree() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let run = || {
        let (mut world, caster, target) = pair(&fixture, 500);
        world.apply_melee_fx(caster, 0x43, target);
        world.apply_melee_fx(caster, 0x123, target);
        world.apply_melee_fx(caster, 0x163, target);
        for _ in 0..50 {
            world.step();
        }
        world.state_hash()
    };
    assert_eq!(run(), run());
}

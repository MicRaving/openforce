// SPDX-License-Identifier: GPL-3.0-or-later
//! The cast chain and the first spell families on the Gold stack (`SF2-RULES-E-*`): Fire Ball
//! (spell 25) cast by a unit with mana hits its target and splashes, pays its mana, is refused
//! until it is ready again and leaves a damage-over-time effect; a heal restores health up to the
//! maximum; a damage-over-time record ticks as its parameters say; Death ignores armour; a buff
//! lasts its duration; a spell with no class is refused with a counted reason; two identical runs
//! agree. Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf2_data::layers::LayerStack;
use sf2_game::combat::{AttackEntry, DamageRange, PHYSICAL};
use sf2_game::grid::NODE_FREE;
use sf2_game::spells::{case_of, class_of, classes, family_of};
use sf2_game::stats::{FigureClass, FigureStats};
use sf2_game::{
    CastTarget, Command, EntityClass, EntityId, Family, FigureParams, JobEvent, MemorizeRefusal,
    Product, Rng, SpellEvent, SpellRefusal, SpellTable, Who, World, AVATAR_BAR_SLOTS,
};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;

const NODE: f32 = 0.7;
const CREEP: u8 = 3;
const PLAYER_TEAM: u8 = 4;

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

/// A little-endian `u32` at `at`, `None` past the end.
fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    let raw = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
}

/// A little-endian `u16` at `at`, `None` past the end.
fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    let raw = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([raw[0], raw[1]]))
}

/// `n` bytes at virtual address `va`, through the PE section that maps it.
fn section_read(data: &[u8], va: u32, n: usize) -> Option<Vec<u8>> {
    let pe = usize::try_from(u32_at(data, 0x3C)?).ok()?;
    if data.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let sections = usize::from(u16_at(data, pe + 6)?);
    let optional = usize::from(u16_at(data, pe + 20)?);
    let base = u32_at(data, pe + 24 + 28)?;
    let table = pe + 24 + optional;
    for i in 0..sections {
        let off = table + i * 40;
        let vsize = u32_at(data, off + 8)?;
        let vaddr = u32_at(data, off + 12)?;
        let rsize = u32_at(data, off + 16)?;
        let raddr = u32_at(data, off + 20)?;
        let start = base.checked_add(vaddr)?;
        let span = u64::from(vsize.max(rsize));
        if u64::from(va) >= u64::from(start) && u64::from(va) + n as u64 <= u64::from(start) + span
        {
            let from = usize::try_from(raddr.checked_add(va.checked_sub(start)?)?).ok()?;
            return data.get(from..from.checked_add(n)?).map(<[u8]>::to_vec);
        }
    }
    None
}

/// The Gold executable's spell dispatch tables (`SF2-SPELLS-DISPATCH`, `[exe-data]`): the image,
/// the 443 case bytes at `0x0085D378` (index = id - 2) and the 109 jump targets at `0x0085D1C4`.
/// `None` without the install.
fn dispatch_tables() -> Option<(Vec<u8>, Vec<u8>, Vec<u32>)> {
    const BYTE_TABLE: u32 = 0x0085_D378;
    const CASE_TABLE: u32 = 0x0085_D1C4;
    let image = std::fs::read(install()?.join("SpellForce2.exe")).ok()?;
    let bytes = section_read(&image, BYTE_TABLE, classes::ID_COUNT)?;
    let raw = section_read(&image, CASE_TABLE, classes::CASE_COUNT * 4)?;
    let targets = raw
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| u32::from_le_bytes(*w))
        .collect();
    Some((image, bytes, targets))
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

fn place(world: &mut World, id: EntityId, to: [f32; 2]) {
    let ground = world.height_at(to[0], to[1]);
    let e = world.entity_mut(id).unwrap();
    e.position[0] = to[0];
    e.position[2] = to[1];
    if let Some(height) = ground {
        e.ground = Some(height);
        e.position[1] = height + e.offset;
    }
}

fn open_ground(world: &World) -> [f32; 2] {
    let grid = world.nodes();
    for y in (10..grid.height().saturating_sub(10)).step_by(4) {
        'next: for x in (10..grid.width().saturating_sub(10)).step_by(4) {
            for dy in 0..16 {
                for dx in 0..16 {
                    if grid.state(x + dx, y + dy) != Some(NODE_FREE) {
                        continue 'next;
                    }
                }
            }
            let centre = [(x as f32 + 8.0) * NODE, (y as f32 + 8.0) * NODE];
            let crowded = world.entities().iter().any(|e| {
                e.alive
                    && e.class == EntityClass::Building
                    && (e.position[0] - centre[0]).hypot(e.position[2] - centre[1]) < 15.0
            });
            if !crowded {
                return centre;
            }
        }
    }
    panic!("p301 has no open ground");
}

fn keep_figures(world: &mut World, n: usize) -> Vec<EntityId> {
    let ids: Vec<EntityId> = world
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Figure)
        .map(|e| e.id)
        .collect();
    assert!(ids.len() >= n, "p301 places at least {n} figures");
    for id in &ids[n..] {
        world.remove_entity(*id);
    }
    ids[..n].to_vec()
}

/// A caster that pays mana: a hero-class figure of player class with 2000 mana.
fn caster_stats() -> FigureStats {
    let mut stats = FigureStats::from_values(500, 2000, 0, 1, FigureClass::Hero);
    // Health regeneration would blur the arithmetic under test (`SF2-RULES-A-REGEN`).
    stats.regen_block = 1;
    stats
}

/// A target with `health` and `armour` and no mana, not regenerating.
fn target_stats(health: u16, armour: u16) -> FigureStats {
    let mut stats = FigureStats::from_values(health, 0, armour, 1, FigureClass::Other);
    stats.regen_block = 1;
    stats
}

fn health(world: &World, id: EntityId) -> f32 {
    world.entity(id).unwrap().stats.as_ref().unwrap().health
}

fn mana(world: &World, id: EntityId) -> f32 {
    world.entity(id).unwrap().stats.as_ref().unwrap().mana
}

fn set_team(world: &mut World, id: EntityId, team: u8) {
    world.entity_mut(id).unwrap().team = Some(team);
}

/// A caster (player team) and `others` figures (creep team) with the given stats, the first at the
/// centre of open ground, the caster 5 units to its left, the rest at the offsets.
struct Scene {
    world: World,
    caster: EntityId,
    others: Vec<EntityId>,
}

fn scene(fixture: &Fixture, others: &[(u16, u16, [f32; 2])]) -> Scene {
    let mut world = world(fixture);
    let ids = keep_figures(&mut world, others.len() + 1);
    let centre = open_ground(&world);
    let caster = ids[0];
    assert!(world.attach_stats(caster, caster_stats()));
    set_team(&mut world, caster, PLAYER_TEAM);
    place(&mut world, caster, [centre[0] - 5.0, centre[1]]);
    let mut out = Vec::new();
    for (id, (hp, armour, offset)) in ids[1..].iter().zip(others) {
        assert!(world.attach_stats(*id, target_stats(*hp, *armour)));
        set_team(&mut world, *id, CREEP);
        world.set_auto_attack(*id, false);
        place(
            &mut world,
            *id,
            [centre[0] + offset[0], centre[1] + offset[1]],
        );
        out.push(*id);
    }
    world.set_auto_attack(caster, false);
    Scene {
        world,
        caster,
        others: out,
    }
}

/// Step until `ticks` ticks have passed, collecting every spell event.
fn run(world: &mut World, ticks: u32) -> Vec<SpellEvent> {
    let mut events = Vec::new();
    for _ in 0..ticks {
        world.step();
        events.extend(world.take_spell_events());
    }
    events
}

fn paid(events: &[SpellEvent]) -> Vec<(u64, u32, f32, u64)> {
    events
        .iter()
        .filter_map(|e| match e {
            SpellEvent::Paid {
                tick,
                spell,
                mana,
                ready_tick,
                ..
            } => Some((*tick, *spell, *mana, *ready_tick)),
            _ => None,
        })
        .collect()
}

fn damage_of(events: &[SpellEvent], spell: u32, victim: EntityId) -> Vec<(u64, f32)> {
    events
        .iter()
        .filter_map(|e| match e {
            SpellEvent::Damaged {
                tick,
                spell: s,
                target,
                amount,
                ..
            } if *s == spell && *target == victim => Some((*tick, *amount)),
            _ => None,
        })
        .collect()
}

#[test]
fn fire_ball_hits_its_target_splashes_pays_and_is_refused_until_ready() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // The target, a neighbour inside the 5-unit radius, a figure far outside it.
    let Scene {
        mut world,
        caster,
        others,
    } = scene(
        &fixture,
        &[
            (1000, 0, [0.0, 0.0]),
            (1000, 0, [3.0, 0.0]),
            (1000, 0, [20.0, 0.0]),
        ],
    );
    let (victim, bystander, far) = (others[0], others[1], others[2]);
    assert!(
        world.is_hostile(caster, victim),
        "player team against creeps"
    );
    assert!(world.learn_spell(caster, 25, 1.0));
    let before = mana(&world, caster);
    world.push_command(Command::Cast {
        caster,
        spell: 25,
        target: CastTarget::Figure(victim),
    });
    let mut events = run(&mut world, 3);
    // Nothing is paid or hit while the cast job runs (cast time 1000 ms = 10 ticks).
    assert!(paid(&events).is_empty());
    assert_eq!(health(&world, victim), 1000.0);
    events.extend(run(&mut world, 12));
    let pays = paid(&events);
    assert_eq!(pays.len(), 1, "one payment at the end of the cast");
    let (pay_tick, spell, cost, ready) = pays[0];
    assert_eq!(spell, 25);
    // `[data]` record 25: parameter 3 = 180 (kind 4: x level 1), parameter 7 = 9000 ms.
    assert_eq!(cost, 180.0);
    assert_eq!(ready, pay_tick + 90);
    assert!(mana(&world, caster) < before, "the mana was taken");

    // Recast is refused until the ready tick.
    world.push_command(Command::Cast {
        caster,
        spell: 25,
        target: CastTarget::Figure(victim),
    });
    events.extend(run(&mut world, 1));
    assert_eq!(world.spell_refusal_count(SpellRefusal::OnCooldown), 1);

    // The ball flies and lands: the target and the neighbour share the budget.
    events.extend(run(&mut world, 40));
    let impact = events
        .iter()
        .find_map(|e| match e {
            SpellEvent::Impact { found, share, .. } => Some((*found, *share)),
            _ => None,
        })
        .expect("the fire ball landed");
    // `[data]` record 25: budget 8 = 100, cap 2 = 20, count 17 = 10, radius 10 = 5 (all x power 1).
    assert_eq!(impact.0, 2, "the far figure is outside the radius");
    assert_eq!(impact.1, 20.0, "min(100 / 2, 20)");
    assert_eq!(damage_of(&events, 25, victim).len(), 1);
    assert_eq!(damage_of(&events, 25, victim)[0].1, 20.0);
    assert_eq!(damage_of(&events, 25, bystander)[0].1, 20.0);
    assert!(damage_of(&events, 25, far).is_empty());
    assert_eq!(health(&world, far), 1000.0);

    // The follow-up record 36 (parameter 19) burns the primary target: ten hits of 5, ten ticks
    // apart, the first at the impact.
    events.extend(run(&mut world, 120));
    let dot = damage_of(&events, 36, victim);
    assert_eq!(dot.len(), 10, "parameter 11 = 10 applications");
    assert!(dot.iter().all(|(_, amount)| *amount == 5.0));
    assert!(
        dot.windows(2).all(|w| w[1].0 - w[0].0 == 10),
        "parameter 12 = 1000 ms"
    );
    assert!(
        damage_of(&events, 36, bystander).is_empty(),
        "only the primary burns"
    );
    assert_eq!(health(&world, victim), 1000.0 - 20.0 - 50.0);
    assert_eq!(health(&world, bystander), 980.0);

    // After the cooldown the spell can be cast again.
    world.push_command(Command::Cast {
        caster,
        spell: 25,
        target: CastTarget::Figure(victim),
    });
    let again = run(&mut world, 14);
    assert_eq!(paid(&again).len(), 1);
}

#[test]
fn a_heal_restores_health_up_to_the_maximum() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let Scene {
        mut world,
        caster,
        others,
    } = scene(&fixture, &[(500, 0, [0.0, 0.0])]);
    let ally = others[0];
    set_team(&mut world, ally, PLAYER_TEAM);
    assert!(world.learn_spell(caster, 2, 1.0));
    // `[data]` record 2: parameter 9 = 60 (kind 1: x power), 3 = 100, 6 = 1000 ms, 7 = 6000 ms.
    world
        .entity_mut(ally)
        .unwrap()
        .stats
        .as_mut()
        .unwrap()
        .health = 100.0;
    world.push_command(Command::Cast {
        caster,
        spell: 2,
        target: CastTarget::Figure(ally),
    });
    let events = run(&mut world, 14);
    assert_eq!(health(&world, ally), 160.0, "100 + 60");
    assert_eq!(paid(&events)[0].2, 100.0);

    // Near the top the heal stops at the maximum and reports what it really added.
    world
        .entity_mut(ally)
        .unwrap()
        .stats
        .as_mut()
        .unwrap()
        .health = 490.0;
    run(&mut world, 60);
    world.push_command(Command::Cast {
        caster,
        spell: 2,
        target: CastTarget::Figure(ally),
    });
    let events = run(&mut world, 14);
    assert_eq!(health(&world, ally), 500.0);
    assert!(events.iter().any(|e| matches!(
        e,
        SpellEvent::Healed { amount, .. } if *amount == 10.0
    )));

    // A heal on an enemy is refused by the target's side.
    let Scene {
        mut world,
        caster,
        others,
    } = scene(&fixture, &[(500, 0, [0.0, 0.0])]);
    assert!(world.learn_spell(caster, 2, 1.0));
    world.push_command(Command::Cast {
        caster,
        spell: 2,
        target: CastTarget::Figure(others[0]),
    });
    run(&mut world, 2);
    assert_eq!(world.spell_refusal_count(SpellRefusal::WrongTarget), 1);
    // With no target a heal takes the caster.
    world
        .entity_mut(caster)
        .unwrap()
        .stats
        .as_mut()
        .unwrap()
        .health = 10.0;
    world.push_command(Command::Cast {
        caster,
        spell: 2,
        target: CastTarget::None,
    });
    run(&mut world, 14);
    assert_eq!(health(&world, caster), 70.0);
}

#[test]
fn a_damage_over_time_record_ticks_as_its_parameters_say() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // Record 36 has no range and no cost: the caster walks into melee reach (here already in it).
    let Scene {
        mut world,
        caster,
        others,
    } = scene(&fixture, &[(1000, 40, [0.0, 0.0])]);
    let victim = others[0];
    let at = world.entity(victim).unwrap().position;
    place(&mut world, caster, [at[0] - 2.0, at[2]]);
    assert!(world.learn_spell(caster, 36, 1.0));
    let mana_before = mana(&world, caster);
    world.push_command(Command::Cast {
        caster,
        spell: 36,
        target: CastTarget::Figure(victim),
    });
    let events = run(&mut world, 130);
    let hits = damage_of(&events, 36, victim);
    // `[data]` record 36: 11 = 10 ticks, 12 = 1000 ms, 13 = 5 (kind 1: x power 1). Type 4 ignores armour.
    assert_eq!(hits.len(), 10);
    assert!(hits.iter().all(|(_, a)| *a == 5.0));
    assert!(hits.windows(2).all(|w| w[1].0 - w[0].0 == 10));
    assert_eq!(health(&world, victim), 950.0);
    assert!(world.dots_on(victim).is_empty(), "the effect has ended");
    assert_eq!(paid(&events)[0].2, 0.0, "the record carries no mana cost");
    assert!(mana(&world, caster) <= mana_before);
}

#[test]
fn death_ignores_armour_and_a_buff_lasts_its_duration() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let Scene {
        mut world,
        caster,
        others,
    } = scene(&fixture, &[(1000, 100, [0.0, 0.0])]);
    let victim = others[0];
    assert!(world.learn_spell(caster, 60, 1.0));
    // `[data]` record 60: parameter 9 = 80 (kind 1). Armour 100 would stop a physical 80.
    world.push_command(Command::Cast {
        caster,
        spell: 60,
        target: CastTarget::Figure(victim),
    });
    let events = run(&mut world, 14);
    assert_eq!(
        damage_of(&events, 60, victim),
        vec![(events_tick(&events, 60), 80.0)]
    );
    assert_eq!(health(&world, victim), 920.0);

    // Rage (99): parameter 9 = 20, parameter 21 = 10000 ms = 100 ticks; no cast time.
    assert!(world.learn_spell(caster, 99, 1.0));
    world.push_command(Command::Cast {
        caster,
        spell: 99,
        target: CastTarget::None,
    });
    run(&mut world, 1);
    let buffs = world.buffs_of(caster);
    assert_eq!(buffs.len(), 1);
    assert_eq!(buffs[0].strength, 20.0);
    assert_eq!(buffs[0].end - buffs[0].start, 100);
    let events = run(&mut world, 105);
    assert!(world.buffs_of(caster).is_empty());
    assert!(events
        .iter()
        .any(|e| matches!(e, SpellEvent::BuffEnded { spell: 99, .. })));
}

fn events_tick(events: &[SpellEvent], spell: u32) -> u64 {
    events
        .iter()
        .find_map(|e| match e {
            SpellEvent::Damaged { tick, spell: s, .. } if *s == spell => Some(*tick),
            _ => None,
        })
        .expect("the spell did damage")
}

#[test]
fn a_spell_without_a_class_is_refused_and_counted() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let Scene {
        mut world,
        caster,
        others,
    } = scene(&fixture, &[(1000, 0, [0.0, 0.0])]);
    let victim = others[0];
    let target = CastTarget::Figure(victim);
    // A case-0x6C record whose own start does not exist (it is not one of the command ids of the
    // figure-action switch, `SF2-RULES-E-MELEE`): no spell class, refused. (125 and the other
    // switch ids were moved to that family by sf2combat2 and are no longer refused here.)
    let passive = (2_u32..=0x1BC)
        .find(|id| {
            world.spell_table().get(*id).is_some()
                && case_of(*id) == Some(classes::MELEE_SPECIAL_CASE)
                && sf2_game::melee::command_of(*id).is_none()
        })
        .expect("a case-0x6C record that is not a command");
    assert_eq!(class_of(passive), None);
    for spell in [passive, 9999, 33] {
        world.learn_spell(caster, spell, 1.0);
        world.push_command(Command::Cast {
            caster,
            spell,
            target,
        });
    }
    // A known, solved class the caster has not learned.
    world.push_command(Command::Cast {
        caster,
        spell: 60,
        target,
    });
    run(&mut world, 3);
    assert_eq!(
        world.spell_refusal_count(SpellRefusal::MeleeSpecialOrPassive),
        1,
        "a case-0x6C record"
    );
    assert_eq!(world.spell_refusal_count(SpellRefusal::UnknownClass), 0);
    assert_eq!(world.spell_refusal_count(SpellRefusal::UnknownSpell), 1);
    assert_eq!(
        world.spell_refusal_count(SpellRefusal::ClassNotBuilt),
        1,
        "Life Tap"
    );
    assert_eq!(world.spell_refusal_count(SpellRefusal::NotInMemory), 1);
    assert_eq!(health(&world, victim), 1000.0);
    assert_eq!(mana(&world, caster), 2000.0, "a refused cast costs nothing");
}

#[test]
fn not_enough_mana_refuses_the_cast() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let Scene {
        mut world,
        caster,
        others,
    } = scene(&fixture, &[(1000, 0, [0.0, 0.0])]);
    world
        .entity_mut(caster)
        .unwrap()
        .stats
        .as_mut()
        .unwrap()
        .mana = 100.0;
    assert!(world.learn_spell(caster, 25, 1.0));
    world.push_command(Command::Cast {
        caster,
        spell: 25,
        target: CastTarget::Figure(others[0]),
    });
    run(&mut world, 20);
    assert_eq!(
        world.spell_refusal_count(SpellRefusal::NotEnoughMana),
        1,
        "180 > 100"
    );
}

#[test]
fn the_caster_walks_into_range_before_casting() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let Scene {
        mut world,
        caster,
        others,
    } = scene(&fixture, &[(1000, 0, [0.0, 0.0])]);
    let victim = others[0];
    // Heal's range is 20 (`[data]` parameter 5 of record 2); Death's too. Put the caster 25 away.
    let at = world.entity(victim).unwrap().position;
    place(&mut world, caster, [at[0] - 6.0, at[2]]);
    assert!(world.learn_spell(caster, 60, 1.0));
    // Shrink the spell's range to 3 so the caster must close in (a scripted record).
    let mut table: SpellTable = world.spell_table().clone();
    let mut def = table.get(60).unwrap().clone();
    for p in &mut def.record.params {
        if p.id == 5 {
            p.value = 3;
        }
    }
    table.insert(def);
    world.set_spell_table(table);
    world.push_command(Command::Cast {
        caster,
        spell: 60,
        target: CastTarget::Figure(victim),
    });
    let start = world.entity(caster).unwrap().position;
    let events = run(&mut world, 120);
    assert_eq!(paid(&events).len(), 1, "the cast went ahead after the walk");
    let end = world.entity(caster).unwrap().position;
    assert!(
        (end[0] - start[0]) > 1.0,
        "the caster moved toward the target"
    );
    assert_eq!(health(&world, victim), 920.0);
}

#[test]
fn two_identical_runs_agree() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let once = || {
        let Scene {
            mut world,
            caster,
            others,
        } = scene(&fixture, &[(1000, 5, [0.0, 0.0]), (1000, 5, [2.0, 1.0])]);
        world.learn_spell(caster, 25, 1.0);
        world.learn_spell(caster, 99, 1.0);
        world.push_command(Command::Cast {
            caster,
            spell: 25,
            target: CastTarget::Figure(others[0]),
        });
        let mut events = run(&mut world, 60);
        world.push_command(Command::Cast {
            caster,
            spell: 99,
            target: CastTarget::None,
        });
        events.extend(run(&mut world, 120));
        (world.state_hash(), events)
    };
    let (hash_a, events_a) = once();
    let (hash_b, events_b) = once();
    assert_eq!(hash_a, hash_b);
    assert_eq!(events_a, events_b);
    assert!(!events_a.is_empty());
}

#[test]
fn every_shadow_wars_record_resolves_unless_its_case_builds_nothing() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let table = SpellTable::from_stack(&fixture.stack);
    // The Shadow Wars stack: Gold's 307 records plus the add-on layer's (395 in all).
    assert_eq!(
        table.len(),
        395,
        "[data] chunk 9002 of the Shadow Wars stack"
    );
    let (mut named, mut melee) = (0, 0);
    for def in table.iter() {
        let id = def.record.id;
        // Every record's id is inside the dispatch table: the add-on layer's largest id is 0x1BC,
        // the last entry of the byte table.
        let case = case_of(id).expect("[exe-data] 0x0085D378");
        match class_of(id) {
            Some(class) => {
                named += 1;
                // `SF2-SPELLS-CLASSES`: the positive classes' records carry category 2, the damage
                // ones' carry 1 (`[data]`).
                match family_of(class) {
                    Some(Family::Heal) => assert_eq!(def.category, 2, "{class} spell {id}"),
                    // 234 is the one record whose category contradicts its class (a dead entry of the
                    // shipped data, `SF2-SPELLS-DISPATCH`).
                    Some(Family::SingleDamage) if id == 234 => assert_eq!(def.category, 2),
                    Some(Family::SingleDamage | Family::FireBall | Family::OverTime) => {
                        assert_eq!(def.category, 1, "{class} spell {id}");
                    }
                    _ => {}
                }
            }
            None => {
                assert_eq!(
                    case,
                    classes::MELEE_SPECIAL_CASE,
                    "spell {id} (case {case:#04x}) builds no class"
                );
                melee += 1;
            }
        }
    }
    assert_eq!(
        (named, melee),
        (364, 31),
        "[exe-data] 0x0085D378 over [data] chunk 9002 of the Shadow Wars stack"
    );
    // The one record whose shape contradicts its case: 234 carries category 2 (a positive) while
    // its case 0x4D names `CGdSpellSimpleDamage`, and its parameters (9 = 12, 21 = 10000000) are a
    // permanent buff's shape. A dead entry in the shipped data, kept as it ships; the class's
    // effect is a later lane's rule, so its family is not mapped and the loop above skips it.
    let dead = table.get(234).expect("[data] chunk 9002 record 234");
    assert_eq!(class_of(234), Some("CGdSpellSimpleDamage"));
    assert_eq!(case_of(234), Some(0x4D));
    assert_eq!(dead.category, 2);
}

#[test]
fn the_case_tables_are_the_executables() {
    let Some((image, bytes, targets)) = dispatch_tables() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    assert_eq!(bytes, classes::CASE_BYTES, "[exe-data] 0x0085D378");
    assert_eq!(targets.len(), classes::CASE_COUNT);
    // Every case jumps into the dispatcher's own body (0x0085BF60 ..= 0x0085D1BF) except case
    // 0x6C, whose target is the function's exit: `ADD ESP, 0x40; RET`, so it builds nothing.
    let melee = usize::from(classes::MELEE_SPECIAL_CASE);
    let exit = targets.get(melee).copied().expect("the melee case target");
    assert_eq!(
        section_read(&image, exit, 4).as_deref(),
        Some(&[0x83, 0xC4, 0x40, 0xC3][..]),
        "case 0x6C's target is the dispatcher's exit"
    );
    assert!(targets
        .iter()
        .enumerate()
        .filter(|(case, _)| *case != melee)
        .all(|(_, target)| (0x0085_BF60..exit).contains(target)));
}

#[test]
fn every_id_has_a_case_and_only_the_melee_case_builds_nothing() {
    let last = classes::FIRST_ID + classes::ID_COUNT as u16 - 1;
    let (mut named, mut melee) = (0, 0);
    for id in classes::FIRST_ID..=last {
        let case = case_of(u32::from(id)).unwrap_or_else(|| panic!("id {id} has no case"));
        assert!(usize::from(case) < classes::CASE_COUNT, "id {id}");
        match class_of(u32::from(id)) {
            Some(class) => {
                assert!(!class.is_empty() && class != "None", "id {id}");
                named += 1;
            }
            None => {
                assert_eq!(case, classes::MELEE_SPECIAL_CASE, "id {id}");
                melee += 1;
            }
        }
    }
    assert_eq!(
        (named, melee),
        (364, 79),
        "[exe-data] 0x0085D378: ids 2..=0x1BC"
    );
    // Outside the table: the dispatcher's range check exits with no case at all.
    assert_eq!(class_of(1), None);
    assert_eq!(case_of(1), None);
    assert_eq!(class_of(u32::from(last) + 1), None);
    assert_eq!(case_of(u32::from(last) + 1), None);
}

#[test]
fn spell_13_is_the_simple_damage_class() {
    // The tutorial's mandatory cast (`P301`, `tutorial.lua`): id 13 Flash is case 0x01, whose
    // wrapper allocates and calls the second constructor of `CGdSpellSimpleDamage`.
    assert_eq!(case_of(13), Some(0x01));
    assert_eq!(class_of(13), Some("CGdSpellSimpleDamage"));
    assert_eq!(class_of(11), Some("CGdSpellSimpleDamage"));
    // Its effect is built (`SF2-RULES-E-SIMPLE`).
    assert_eq!(
        family_of("CGdSpellSimpleDamage"),
        Some(Family::SingleDamage)
    );
    // The other eleven helper cases the table used to leave `None`.
    for (id, class) in [
        (16, "CGdSpellMeditate"),
        (38, "CGdSpellResurrectionParty"),
        (39, "CGdSpellProjectile"),
        (61, "CGdSpellProjectile"),
        (65, "CGdSpellFakeDemonElfSuck"),
        (76, "CGdSpellSummonHero"),
        (134, "CGdSpellDieTooEffect"),
        (144, "CGdSpellProjectile"),
        (148, "CGdSpellProjectile"),
        (234, "CGdSpellSimpleDamage"),
        (435, "CGdSpellProjectile"),
    ] {
        assert_eq!(class_of(id), Some(class), "spell {id}");
    }
}

/// A scene whose caster is a level-3 hero (a Lya-like figure) and whose target has the given
/// level and health.
fn level_three(fixture: &Fixture, health: u16, target_level: u16) -> (World, EntityId, EntityId) {
    let Scene {
        mut world,
        caster,
        others,
    } = scene(fixture, &[(health, 0, [0.0, 0.0])]);
    let victim = others[0];
    world
        .entity_mut(caster)
        .unwrap()
        .stats
        .as_mut()
        .unwrap()
        .level = 3;
    world
        .entity_mut(victim)
        .unwrap()
        .stats
        .as_mut()
        .unwrap()
        .level = target_level;
    (world, caster, victim)
}

fn cast(world: &mut World, caster: EntityId, spell: u32, victim: EntityId) {
    world.push_command(Command::Cast {
        caster,
        spell,
        target: CastTarget::Figure(victim),
    });
}

#[test]
fn flash_does_the_records_amount_times_the_power_and_kills() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let flash = world(&fixture).spell_table().get(13).unwrap().clone();
    assert_eq!(flash.damage_mask, 4, "type 3");
    assert_eq!(flash.record.eval(9, 3.0, 0), 120.0, "40 x power");
    assert_eq!(flash.record.mana_cost(3), 525.0, "175 x level");
    // Level 1 against level 3: no resist chance. 500 health takes exactly the amount, whatever
    // the armour; 100 health dies.
    for (hp, left, killed) in [(500u16, 380.0, false), (100, 0.0, true)] {
        let (mut world, caster, victim) = level_three(&fixture, hp, 1);
        world
            .entity_mut(victim)
            .unwrap()
            .stats
            .as_mut()
            .unwrap()
            .armour = 1000.0;
        world.learn_spell(caster, 13, 1.0);
        cast(&mut world, caster, 13, victim);
        let events = run(&mut world, 30);
        assert_eq!(paid(&events).len(), 1);
        assert_eq!(paid(&events)[0].2, 525.0);
        let hits = damage_of(&events, 13, victim);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1, if killed { f32::from(hp) } else { 120.0 });
        assert_eq!(
            events
                .iter()
                .any(|e| matches!(e, SpellEvent::Damaged { killed: true, .. })),
            killed
        );
        assert_eq!(!world.entity(victim).unwrap().alive, killed);
        if !killed {
            assert_eq!(health(&world, victim), left);
        }
        assert_eq!(world.spell_refusal_count(SpellRefusal::ClassNotBuilt), 0);
    }
}

#[test]
fn a_physical_simple_damage_rolls_between_two_amounts_and_takes_the_armour_off() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // 172: mask 1 (physical), 9 = 10 x power, 0x17 = 20 x power -> 30..=60 at level 3.
    let def = world(&fixture).spell_table().get(172).unwrap().clone();
    assert_eq!(def.damage_mask, 1);
    let mut seen = Vec::new();
    for seed in 1..=12u16 {
        let (mut world, caster, victim) = level_three(&fixture, 1000, 1);
        world.seed_rng(Rng::from_words(
            seed.wrapping_mul(0x1357),
            seed.wrapping_mul(0x2F1B),
            0x9abc,
        ));
        world
            .entity_mut(victim)
            .unwrap()
            .stats
            .as_mut()
            .unwrap()
            .armour = 20.0;
        world.learn_spell(caster, 172, 1.0);
        place_beside(&mut world, caster, victim);
        cast(&mut world, caster, 172, victim);
        let events = run(&mut world, 30);
        let hits = damage_of(&events, 172, victim);
        assert_eq!(hits.len(), 1, "{events:?}");
        let amount = hits[0].1;
        assert!((10.0..=40.0).contains(&amount), "30..=60 less 20: {amount}");
        seen.push(amount.to_bits());
    }
    seen.dedup();
    assert!(seen.len() > 1, "the number is drawn");
}

#[test]
fn an_untouchable_or_resisting_target_takes_nothing() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // (target level, status, immune): level 100 resists a level-3 caster (chance 100); status
    // 0x55 makes a figure untouchable.
    for (level, status, immune) in [(100u16, None, false), (1, Some(0x55u16), true)] {
        let (mut world, caster, victim) = level_three(&fixture, 500, level);
        if let Some(status) = status {
            world
                .entity_mut(victim)
                .unwrap()
                .stats
                .as_mut()
                .unwrap()
                .statuses
                .insert(status);
        }
        world.learn_spell(caster, 13, 1.0);
        cast(&mut world, caster, 13, victim);
        let events = run(&mut world, 30);
        assert!(damage_of(&events, 13, victim).is_empty());
        assert!(
            events.iter().any(|e| matches!(
                e,
                SpellEvent::Resisted { spell: 13, immune: i, .. } if *i == immune
            )),
            "{events:?}"
        );
        assert_eq!(health(&world, victim), 500.0);
        assert_eq!(paid(&events)[0].2, 525.0, "the cast was paid");
    }
}

/// Put `victim` right beside `caster`, inside melee reach.
fn place_beside(world: &mut World, caster: EntityId, victim: EntityId) {
    let at = world.entity(caster).unwrap().position;
    place(world, victim, [at[0] + 2.0, at[2]]);
}

/// A level-3 caster with a ten-point physical blow beside a tough target.
fn blow_scene(fixture: &Fixture) -> (World, EntityId, EntityId) {
    let (mut world, caster, victim) = level_three(fixture, 5000, 1);
    place_beside(&mut world, caster, victim);
    world.attach_attack(
        caster,
        AttackEntry {
            duration_ms: 1000,
            kind: 1,
            damage: vec![DamageRange {
                kind: PHYSICAL,
                min: 10.0,
                max: 10.0,
            }],
        },
    );
    world.learn_spell(caster, 68, 1.0);
    (world, caster, victim)
}

fn blows(world: &mut World, ticks: u32) -> (Vec<SpellEvent>, Vec<f32>) {
    let mut spells = Vec::new();
    let mut blows = Vec::new();
    for _ in 0..ticks {
        world.step();
        spells.extend(world.take_spell_events());
        blows.extend(world.take_job_events().into_iter().filter_map(|e| match e {
            JobEvent::Blow { damage, .. } => Some(damage),
            _ => None,
        }));
    }
    (spells, blows)
}

#[test]
fn mighty_blow_makes_one_blow_carry_the_bonus() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // Power 3: A = 150, B = 300, 200 %: a 10-point blow gains min(20, 150) -> 30.
    let (mut world, caster, victim) = blow_scene(&fixture);
    cast(&mut world, caster, 68, victim);
    let (events, struck) = blows(&mut world, 40);
    assert_eq!(struck, vec![30.0], "one blow, no hit roll");
    assert_eq!(damage_of(&events, 68, victim).len(), 1);
    assert_eq!(damage_of(&events, 68, victim)[0].1, 30.0);
    assert_eq!(paid(&events).len(), 1);
    assert_eq!(paid(&events)[0].2, 480.0, "160 x level");
    assert_eq!(health(&world, victim), 4970.0);
    // Still cooling down (10 s).
    cast(&mut world, caster, 68, victim);
    blows(&mut world, 2);
    assert_eq!(world.spell_refusal_count(SpellRefusal::OnCooldown), 1);
    // The next plain blow carries no bonus.
    world.push_command(Command::Attack {
        entity: caster,
        target: victim,
    });
    let (_, struck) = blows(&mut world, 30);
    assert_eq!(struck.first(), Some(&10.0), "{struck:?}");
}

#[test]
fn mighty_blow_on_a_long_reach_figure_ends_unpaid() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let (mut world, caster, victim) = blow_scene(&fixture);
    world.set_figure_params(
        victim,
        FigureParams {
            long_reach: true,
            ..FigureParams::default()
        },
    );
    cast(&mut world, caster, 68, victim);
    let (events, struck) = blows(&mut world, 20);
    assert!(struck.is_empty() && paid(&events).is_empty());
    assert_eq!(world.spell_refusal_count(SpellRefusal::WrongTarget), 1);
    assert_eq!(mana(&world, caster), 2000.0);
}

#[test]
fn flash_and_mighty_blow_are_deterministic() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let play = || {
        let (mut world, caster, victim) = blow_scene(&fixture);
        // Level 3 on level 3: a resist chance of 10, so the stream decides.
        world
            .entity_mut(victim)
            .unwrap()
            .stats
            .as_mut()
            .unwrap()
            .level = 3;
        world.learn_spell(caster, 13, 1.0);
        cast(&mut world, caster, 13, victim);
        let first = blows(&mut world, 30);
        cast(&mut world, caster, 68, victim);
        let second = blows(&mut world, 30);
        (first, second, world.state_hash())
    };
    assert_eq!(play(), play());
}

const HUMAN: &str = "pl_Human";
/// The hero records of `PlayerHeroAdd` on P301: Bor and Lya.
const BOR: u32 = 8;
const LYA: u32 = 9;
/// Lya's skill `Magic Advanced` and the spell it grants (`[data 9027]`).
const MAGIC_ADVANCED: u32 = 76;
const FLASH: u32 = 13;

/// P301 as the tutorial reaches `Block16`: a new Shadow Wars avatar, Bor and Lya in the roster,
/// 400 experience (two grants of 200), Lya's figure on open ground beside one creep.
fn p301_level_three(fixture: &Fixture, fill_bar: bool) -> (World, u8, EntityId, EntityId) {
    let mut world = world(fixture);
    let victim = keep_figures(&mut world, 1)[0];
    let centre = open_ground(&world);
    assert!(!world
        .start_campaign(&fixture.stack, 26, Some([centre[0] - 12.0, centre[1]]))
        .is_empty());
    // A campaign start turns the fill switch on (owner decision 2026-12-03,
    // `SF2-SPELLS-MEM-E-FILL`); a test of the manual drag turns it off before any hero exists,
    // so the bar stays empty until the drag.
    if !fill_bar {
        world.set_fill_bar_from_book(false);
    }
    world.add_hero(&fixture.stack, HUMAN, BOR).expect("Bor");
    let at = world.add_hero(&fixture.stack, HUMAN, LYA).expect("Lya");
    world.add_avatar_xp(HUMAN, 200);
    world.add_avatar_xp(HUMAN, 200);
    assert_eq!(world.avatar_xp(HUMAN).unwrap().level, 3);
    let template = world.player_rpg(HUMAN).unwrap().heroes[&at]
        .template
        .clone();
    let lya = world
        .spawn_hero(
            &fixture.stack,
            HUMAN,
            &template,
            [centre[0] - 5.0, centre[1]],
        )
        .expect("Lya's figure");
    assert!(world.attach_stats(victim, target_stats(500, 0)));
    set_team(&mut world, victim, CREEP);
    set_team(&mut world, lya, PLAYER_TEAM);
    place(&mut world, victim, centre);
    for id in world
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Figure && e.alive)
        .map(|e| e.id)
        .collect::<Vec<_>>()
    {
        world.set_auto_attack(id, false);
    }
    (world, at, lya, victim)
}

#[test]
fn p301_lya_memorizes_flash_and_casts_it() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let (mut world, at, lya, victim) = p301_level_three(&fixture, false);
    let hero = Who::Hero(at);
    assert_eq!(at, 1, "the tutorial's Hero = 2");
    assert!(world
        .sheet(HUMAN, hero)
        .unwrap()
        .learned
        .contains(&MAGIC_ADVANCED));
    let stores = world.spell_stores(HUMAN, hero).unwrap();
    assert!(stores.book.contains(FLASH), "{stores:?}");
    assert!(!stores.bar.contains(FLASH), "a grant fills the book only");
    let memory = |world: &World| {
        world
            .entity(lya)
            .unwrap()
            .stats
            .as_ref()
            .unwrap()
            .spells
            .clone()
    };
    assert!(!memory(&world).knows(FLASH));

    cast(&mut world, lya, FLASH, victim);
    run(&mut world, 2);
    assert_eq!(world.spell_refusal_count(SpellRefusal::NotInMemory), 1);

    assert_eq!(
        world.memorize(HUMAN, hero, 3, FLASH),
        Err(MemorizeRefusal::BadSlot),
        "a hero has three"
    );
    assert_eq!(
        world.memorize(HUMAN, hero, 0, 9999),
        Err(MemorizeRefusal::NotInBook)
    );
    world.memorize(HUMAN, hero, 0, FLASH).unwrap();
    assert_eq!(
        world.spell_stores(HUMAN, hero).unwrap().bar.get(0),
        Some(FLASH)
    );
    let entry = *memory(&world).entry(FLASH).unwrap();
    assert_eq!(entry.factor, 1.0);
    assert_eq!(
        entry.ready_tick,
        world.tick() + 50,
        "ready after the recast"
    );
    cast(&mut world, lya, FLASH, victim);
    run(&mut world, 2);
    assert_eq!(world.spell_refusal_count(SpellRefusal::OnCooldown), 1);

    // A second spell in the memory, to meet the global cooldown with.
    world.learn_spell(lya, 172, 1.0);
    run(&mut world, 50);
    let before = health(&world, victim);
    cast(&mut world, lya, FLASH, victim);
    let mut events = Vec::new();
    while paid(&events).is_empty() {
        events.extend(run(&mut world, 1));
        assert!(world.tick() < 400, "{events:?}");
    }
    let (tick, spell, _, ready) = paid(&events)[0];
    assert_eq!((spell, ready), (FLASH, tick + 50));
    assert_eq!(memory(&world).entry(172).unwrap().ready_tick, tick + 20);
    cast(&mut world, lya, 172, victim);
    events.extend(run(&mut world, 5));
    assert_eq!(
        world.spell_refusal_count(SpellRefusal::OnCooldown),
        2,
        "the 2 s global cooldown"
    );
    events.extend(run(&mut world, 20));
    let hits = damage_of(&events, FLASH, victim);
    assert_eq!(hits.len(), 1, "{events:?}");
    assert_eq!(hits[0].1, 120.0, "40 x level 3");
    assert_eq!(health(&world, victim), before - 120.0);

    // Forgetting empties the slot and the memory; the book keeps the spell.
    assert_eq!(world.forget_spell(HUMAN, hero, 0), Ok(Some(FLASH)));
    assert!(!memory(&world).knows(FLASH));
    assert!(world
        .spell_stores(HUMAN, hero)
        .unwrap()
        .book
        .contains(FLASH));
    let refused = world.spell_refusal_count(SpellRefusal::NotInMemory);
    cast(&mut world, lya, FLASH, victim);
    run(&mut world, 2);
    assert_eq!(
        world.spell_refusal_count(SpellRefusal::NotInMemory),
        refused + 1
    );
}

#[test]
fn the_fill_switch_memorizes_the_book_and_is_off_by_default() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // The world's own default stays off; only a campaign start turns the switch on.
    assert!(!world(&fixture).fills_bar_from_book());
    let (mut world, at, lya, _) = p301_level_three(&fixture, false);
    let hero = Who::Hero(at);
    assert!(!world.fills_bar_from_book());
    let before = world.state_hash();
    world.set_fill_bar_from_book(true);
    assert_ne!(world.state_hash(), before);
    let stores = world.spell_stores(HUMAN, hero).unwrap().clone();
    assert!(stores.bar.contains(FLASH), "{stores:?}");
    let stats = world.entity(lya).unwrap().stats.as_ref().unwrap();
    for (_, spell) in stores.bar.iter() {
        assert!(stats.spells.knows(spell));
    }
}

#[test]
fn every_unit_row_with_a_spell_list_seeds_its_figures_memory() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let (mut units, mut rows) = (0u32, 0u32);
    let records: Vec<_> = fixture
        .stack
        .iter_chunk(9005)
        .filter_map(|resolved| {
            let share = sf2_data::tables::UnitShare::of(resolved.record)?;
            let listed = share.listed();
            (!listed.is_empty()).then(|| (share.id().unwrap(), listed))
        })
        .collect();
    let mut world = world(&fixture);
    for (id, listed) in records {
        let figure = world
            .spawn_figure(
                &fixture.stack,
                sf2_game::Spawn {
                    unit: sf2_game::UnitRef { id, category: 1 },
                    level: 4,
                    tag: None,
                    owner: None,
                    at: [10.0, 10.0],
                },
            )
            .expect("an NPC record");
        let memory = &world.entity(figure).unwrap().stats.as_ref().unwrap().spells;
        for row in listed {
            assert_eq!(row.unknown_0x08, 1, "unit {id}");
            let factor = f32::from_bits(row.unknown_0x04);
            assert_eq!(memory.power(row.id, 4), 4.0 * factor, "unit {id}");
            assert!(memory.knows(row.id));
            rows += 1;
        }
        units += 1;
    }
    println!("{units} NPC records seed {rows} spells");
    assert!(rows >= 100, "{rows}");
}

#[test]
fn an_avatar_records_list_starts_in_the_bar() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let templates: Vec<(u32, Vec<u32>)> = fixture
        .stack
        .iter_chunk(9029)
        .filter_map(|resolved| {
            let template = sf2_data::tables::PlayerTemplate::of(resolved.record)?;
            let avatar = fixture.stack.get(9028, template.avatar_id()?)?;
            let listed = sf2_data::tables::Avatar::of(avatar.record)?.listed();
            let spells: Vec<u32> = listed.iter().map(|row| row.id).collect();
            (!spells.is_empty()).then_some((resolved.id, spells))
        })
        .collect();
    let Some((template, spells)) = templates.first() else {
        panic!("no player template names an avatar with a spell list");
    };
    let mut world = world(&fixture);
    let made = world.start_campaign(&fixture.stack, *template, Some([100.0, 100.0]));
    assert!(!made.is_empty());
    let bar = &world.spell_stores(HUMAN, Who::Avatar).unwrap().bar;
    let stats = world.entity(made[0]).unwrap().stats.as_ref().unwrap();
    for spell in spells.iter().take(usize::from(AVATAR_BAR_SLOTS)) {
        assert!(bar.contains(*spell), "template {template}: {spell}");
        assert!(stats.spells.knows(*spell));
    }
}

// ---- the melee command family (`SF2-RULES-E-MELEE`) ------------------------------------------

/// A melee entry whose minimum and maximum the tests know: kind 1, 1000 ms, 10 .. 20 physical.
fn melee_entry() -> AttackEntry {
    AttackEntry {
        duration_ms: 1000,
        kind: 1,
        damage: vec![DamageRange {
            kind: PHYSICAL,
            min: 10.0,
            max: 20.0,
        }],
    }
}

fn follow_ups(events: &[SpellEvent]) -> Vec<u32> {
    events
        .iter()
        .filter_map(|e| match e {
            SpellEvent::FollowUp { spell, .. } => Some(*spell),
            _ => None,
        })
        .collect()
}

#[test]
fn the_melee_commands_raise_the_first_entry_and_pay_their_record() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // command, lowest and highest damage after the raise, mana at level 1, recast in ticks,
    // follow-up record
    let cases: [(u32, f32, f32, f32, u64, Option<u32>); 9] = [
        (68, 30.0, 60.0, 160.0, 100, None), // Mighty Blow: (9, 23, 31) bonus
        (347, 30.0, 60.0, 120.0, 600, Some(347)), // Frozen Blood: the same bonus
        (291, 20.0, 20.0, 80.0, 40, Some(291)), // Bleed: maximum damage
        (67, 10.0, 20.0, 100.0, 300, Some(67)), // Stun
        (71, 10.0, 20.0, 40.0, 100, Some(71)), // Stun (the cheap variant)
        (259, 10.0, 20.0, 0.0, 150, Some(259)), // Thunderstrike
        (281, 10.0, 20.0, 120.0, 70, Some(281)), // Thunderstrike
        (294, 10.0, 20.0, 100.0, 150, Some(294)), // Scythe
        (355, 10.0, 20.0, 100.0, 300, Some(355)), // Frailty
    ];
    for (spell, low, high, mana_cost, recast, follow) in cases {
        let Scene {
            mut world,
            caster,
            others,
        } = scene(&fixture, &[(1000, 0, [0.0, 0.0])]);
        let target = others[0];
        let centre = open_ground(&world);
        place(&mut world, caster, [centre[0] - 1.0, centre[1]]);
        assert!(
            world.spell_table().get(spell).is_some(),
            "record {spell} is in the stack"
        );
        world.attach_attack(caster, melee_entry());
        assert!(world.learn_spell(caster, spell, 1.0));
        let mut expected = *world.rng();
        world.push_command(Command::Cast {
            caster,
            spell,
            target: CastTarget::Figure(target),
        });
        let events = run(&mut world, 12);
        let pays = paid(&events);
        assert_eq!(pays.len(), 1, "spell {spell}: one payment");
        let (pay_tick, paid_spell, mana, ready) = pays[0];
        assert_eq!(paid_spell, spell);
        assert_eq!(mana, mana_cost, "spell {spell}: parameter 3 x level");
        assert_eq!(ready, pay_tick + recast, "spell {spell}: recast");
        let hits = damage_of(&events, spell, target);
        assert_eq!(hits.len(), 1, "spell {spell}: one blow");
        // The special's job ignores the hit chance, rolls the one entry and the reaction:
        // two draws (`src: 0x0088ED20`, `0x0088F500`, `SF2-RULES-A-RNG`).
        let spread = (high - low).trunc() as u16;
        let damage = low + f32::from(expected.draw(spread));
        expected.draw(99);
        assert_eq!(hits[0].1, damage, "spell {spell}: the raised entry's roll");
        assert_eq!(
            world.rng().words(),
            expected.words(),
            "spell {spell}: exactly two draws"
        );
        let follows = follow_ups(&events);
        assert_eq!(
            follows,
            follow.map(|f| vec![f]).unwrap_or_default(),
            "spell {spell}: the job's follow-up"
        );
        // The six effect classes are built (`SF2-RULES-E-MELEE-FX`) and take no draw of their own;
        // Thunderstrike starts its follow-up record's class `CGdSpellDivineBolt` on the target and
        // that class is not built, so it is refused once (259 -> 21, 281 -> 344 -> 21).
        let built = world.spell_refusal_count(SpellRefusal::ClassNotBuilt);
        let expected_refusal = u64::from(matches!(spell, 259 | 281));
        assert_eq!(built, expected_refusal, "spell {spell}: effect class");
        // The payment's cooldown refuses the next order.
        world.push_command(Command::Cast {
            caster,
            spell,
            target: CastTarget::Figure(target),
        });
        let _ = run(&mut world, 1);
        assert_eq!(
            world.spell_refusal_count(SpellRefusal::OnCooldown),
            1,
            "spell {spell}: the cooldown"
        );
    }
}

#[test]
fn an_evisceration_takes_its_parameter_off_the_health_at_once_and_draws_nothing() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let Scene {
        mut world,
        caster,
        others,
    } = scene(&fixture, &[(1000, 0, [0.0, 0.0])]);
    let target = others[0];
    let centre = open_ground(&world);
    place(&mut world, caster, [centre[0] - 1.0, centre[1]]);
    assert!(world.learn_spell(caster, 125, 1.0));
    let before = health(&world, target);
    let rng = *world.rng();
    world.push_command(Command::Cast {
        caster,
        spell: 125,
        target: CastTarget::Figure(target),
    });
    let events = run(&mut world, 12);
    // `[data]` record 125: parameter 9 = 40 (kind 1) -> 40 x power 1, taken straight off the
    // health (`src: 0x0088DEE0`); parameter 3 = 160 (kind 4) and parameter 7 = 0 (recast).
    assert_eq!(health(&world, target), before - 40.0);
    let pays = paid(&events);
    assert_eq!(pays.len(), 1);
    assert_eq!((pays[0].1, pays[0].2), (125, 160.0));
    assert_eq!(
        pays[0].3,
        pays[0].0 + sf2_game::spellmem::GLOBAL_COOLDOWN_TICKS,
        "recast 0: the bar's 2 s global cooldown is the floor"
    );
    assert_eq!(
        world.rng().words(),
        rng.words(),
        "the direct health change draws nothing"
    );
    assert_eq!(
        damage_of(&events, 125, target).len(),
        1,
        "the direct change is reported as the command's damage"
    );
    // The `CGdJobEvisceration` runs the table's 1000 ms = 10 ticks; the chain is back to idle.
    let chain = world.running_chain(caster);
    assert!(matches!(
        chain.map(|c| c.kind),
        None | Some(sf2_game::ChainKind::Idle)
    ));
}

#[test]
fn a_salvo_pays_and_fires_the_ranged_entry() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let Scene {
        mut world,
        caster,
        others,
    } = scene(&fixture, &[(1000, 0, [0.0, 0.0])]);
    let target = others[0];
    // 5 units away: inside record 136's range window (4 = 1, 5 = 20). A melee entry is attached
    // too, so the shot can only use the ranged one; `attach_attack` clears the ranged entry, so
    // the ranged one goes last.
    world.attach_attack(caster, melee_entry());
    world.attach_ranged(
        caster,
        sf2_game::RangedAttack {
            entry: AttackEntry {
                duration_ms: 2500,
                kind: 3,
                damage: vec![DamageRange {
                    kind: PHYSICAL,
                    min: 5.0,
                    max: 20.0,
                }],
            },
            min_range: 0.0,
            max_range: 14.0,
        },
    );
    assert!(world.learn_spell(caster, 136, 1.0));
    world.push_command(Command::Cast {
        caster,
        spell: 136,
        target: CastTarget::Figure(target),
    });
    let events = run(&mut world, 50);
    let pays = paid(&events);
    assert_eq!(pays.len(), 1, "the special pay at the command's start");
    // `[data]` record 136: parameter 3 = 150 (kind 4), parameter 7 = 9000 (kind 3).
    assert_eq!((pays[0].1, pays[0].2), (136, 150.0));
    assert_eq!(pays[0].3, pays[0].0 + 90);
    // The shot uses the ranged entry (5 .. 20), not the melee one.
    let taken = 1000.0 - health(&world, target);
    assert!(
        (5.0..=20.0).contains(&taken),
        "the salvo's arrow took {taken}"
    );
    assert!(
        follow_ups(&events).is_empty(),
        "Salvo's 139 builds no class"
    );
}

#[test]
fn the_other_damage_classes_ask_the_immunity_check() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // Death (60) is a type-7 entry; status 0x52 makes a figure immune to type 7
    // (`src: 0x00814890`, `SF2-RULES-E-SIMPLE`). The fire ball's impact is type 4; status
    // 0x53 makes a figure immune to it. Both classes now run the shared check (`0x0089B1A0`
    // with resist kind 3, `0x008CAB60` / `0x008CED70`).
    for (spell, status) in [(60u32, 0x52u16), (25, 0x53)] {
        let Scene {
            mut world,
            caster,
            others,
        } = scene(&fixture, &[(1000, 0, [0.0, 0.0])]);
        let target = others[0];
        world
            .entity_mut(target)
            .unwrap()
            .stats
            .as_mut()
            .unwrap()
            .statuses
            .insert(status);
        assert!(world.learn_spell(caster, spell, 1.0));
        world.push_command(Command::Cast {
            caster,
            spell,
            target: CastTarget::Figure(target),
        });
        let events = run(&mut world, 60);
        let immune = events
            .iter()
            .any(|e| matches!(e, SpellEvent::Resisted { immune: true, .. }));
        assert!(immune, "spell {spell}: the immunity is reported");
        assert!(damage_of(&events, spell, target).is_empty());
        assert_eq!(health(&world, target), 1000.0, "spell {spell}: no damage");
    }
}

#[test]
fn the_resist_roll_of_a_damage_spell_is_one_draw() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let Scene {
        mut world,
        caster,
        others,
    } = scene(&fixture, &[(1000, 0, [0.0, 0.0])]);
    let target = others[0];
    // Target level 10 against caster level 1: the chance is 100 (`src: 0x008C95D0`).
    world
        .entity_mut(target)
        .unwrap()
        .stats
        .as_mut()
        .unwrap()
        .level = 10;
    assert!(world.learn_spell(caster, 60, 1.0));
    let mut expected = *world.rng();
    world.push_command(Command::Cast {
        caster,
        spell: 60,
        target: CastTarget::Figure(target),
    });
    let events = run(&mut world, 20);
    expected.draw(100); // the resist roll
    let resisted = events
        .iter()
        .any(|e| matches!(e, SpellEvent::Resisted { immune: false, .. }));
    if resisted {
        assert_eq!(health(&world, target), 1000.0);
    } else {
        // The roll of 100 was the one outcome that does not resist; the blow then draws the
        // reaction once (`src: 0x00876C90`).
        expected.draw(99);
        assert_eq!(health(&world, target), 1000.0 - 80.0);
    }
    assert_eq!(
        world.rng().words(),
        expected.words(),
        "one resist draw, then the reaction when the entry lands"
    );
}

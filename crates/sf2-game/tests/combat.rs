// SPDX-License-Identifier: GPL-3.0-or-later
//! The combat rules on the Gold stack (`SF2-RULES-*`): a melee exchange between two figures built
//! from shipped unit records on `p301`, regeneration on the tick, spell cost and cooldown from
//! the shipped spell record, and the shipped ability rows. Without `SPELLFORCE2_INSTALL` the
//! tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf2_data::layers::LayerStack;
use sf2_data::UnitBase;
use sf2_game::combat::{AttackEntry, StrikeOptions, TypeNames, PHYSICAL};
use sf2_game::spellmem::{try_cast, Refusal, SpellRecord};
use sf2_game::stats::{AbilityTable, FigureClass, FigureStats};
use sf2_game::{EntityClass, EntityId, Product, Rng, World};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

struct Fixture {
    mount: ProductMount,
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
    Some(Fixture {
        mount,
        image,
        stack,
    })
}

fn world(fixture: &Fixture) -> World {
    let map = sf2_map::Map::parse(&fixture.image).expect("the map parses");
    let mut world = World::load(&map, &fixture.stack, Product::Gold).expect("the world loads");
    world.seed_rng(Rng::from_words(0x1234, 0x5678, 0x9abc));
    world
}

/// The first two NPC unit records (by id) whose first melee entry has a damage list.
fn two_fighters(stack: &LayerStack, level: u16) -> Vec<(FigureStats, AttackEntry)> {
    let mut out = Vec::new();
    for resolved in stack.iter_chunk(9005) {
        let Some(base) = UnitBase::of(resolved.record) else {
            continue;
        };
        let list = AttackEntry::list_of(resolved.record);
        let Some(melee) = AttackEntry::first_melee(&list, true) else {
            continue;
        };
        let mut stats = FigureStats::from_unit(&base, level).expect("unit numbers");
        stats.class = FigureClass::ClassTwo;
        out.push((stats, melee.clone()));
        if out.len() == 2 {
            break;
        }
    }
    out
}

/// Fight to the death on a fresh world; the log of every blow.
fn fight(fixture: &Fixture) -> (u64, Vec<String>, Vec<(EntityId, f32)>) {
    let mut world = world(fixture);
    let ids: Vec<EntityId> = world
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Figure)
        .map(|e| e.id)
        .take(2)
        .collect();
    assert_eq!(ids.len(), 2, "p301 places figures");
    let fighters = two_fighters(&fixture.stack, 1);
    assert_eq!(fighters.len(), 2);
    for (id, (stats, _)) in ids.iter().zip(&fighters) {
        assert!(world.attach_stats(*id, stats.clone()));
    }
    let names = TypeNames::default();
    let mut log = Vec::new();
    let mut healths = Vec::new();
    for round in 0..400 {
        let (a, v) = if round % 2 == 0 { (0, 1) } else { (1, 0) };
        let attack = &fighters[a].1;
        let Some(strike) = world.strike(ids[a], ids[v], attack, &names, StrikeOptions::default())
        else {
            break;
        };
        if strike.hit {
            // Each entry is inside its rolled bounds: physical loses the victim's armour.
            let armour = fighters[v].0.armour;
            for ((kind, amount), range) in strike.entries.iter().zip(&attack.damage) {
                let floor = if *kind == PHYSICAL {
                    (range.min - armour).max(0.0)
                } else {
                    range.min
                };
                let ceil = if *kind == PHYSICAL {
                    (range.max - armour).max(0.0)
                } else {
                    range.max
                };
                assert!(
                    *amount >= floor && *amount <= ceil,
                    "{amount} not in {floor}..={ceil}"
                );
            }
        }
        log.push(format!("{round}:{strike:?}"));
        healths.push((
            ids[v],
            world.entity(ids[v]).unwrap().stats.as_ref().unwrap().health,
        ));
        world.step();
        if strike.killed {
            assert!(!world.entity(ids[v]).unwrap().alive, "death clears alive");
            assert_eq!(
                world.entity(ids[v]).unwrap().stats.as_ref().unwrap().health,
                0.0
            );
            break;
        }
    }
    (world.state_hash(), log, healths)
}

#[test]
fn a_melee_exchange_stays_in_bounds_and_replays_identically() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let (hash_a, log_a, health_a) = fight(&fixture);
    let (hash_b, log_b, health_b) = fight(&fixture);
    assert_eq!(hash_a, hash_b, "same inputs, same state");
    assert_eq!(log_a, log_b);
    assert_eq!(health_a, health_b);
    assert!(!log_a.is_empty());
    let first = health_a.first().unwrap().1;
    let last = health_a.last().unwrap().1;
    assert!(last < first, "damage landed: {first} -> {last}");
    assert!(
        log_a.last().unwrap().contains("killed: true"),
        "the exchange ends in a death: {}",
        log_a.last().unwrap()
    );
    eprintln!("{} blows, last: {}", log_a.len(), log_a.last().unwrap());
}

#[test]
fn health_and_mana_regenerate_on_their_periods() {
    let Some(fixture) = fixture() else {
        return;
    };
    let mut world = world(&fixture);
    let id = world
        .entities()
        .iter()
        .find(|e| e.class == EntityClass::Figure)
        .unwrap()
        .id;
    let mut stats = FigureStats::from_values(1000, 400, 0, 4, FigureClass::ClassTwo);
    stats.health = 1.0;
    stats.mana = 0.0;
    world.attach_stats(id, stats);
    // Ticks 0..40: health steps at 0,4,...,36 (10 x 8); mana steps at 0,16,32 (3 x 32).
    for _ in 0..40 {
        world.step();
    }
    let got = world.entity(id).unwrap().stats.as_ref().unwrap();
    assert_eq!(got.health, 1.0 + 80.0);
    assert_eq!(got.mana, 96.0);
    // A block counter stops the health regeneration.
    world
        .entity_mut(id)
        .unwrap()
        .stats
        .as_mut()
        .unwrap()
        .regen_block = 1;
    for _ in 0..8 {
        world.step();
    }
    let got = world.entity(id).unwrap().stats.as_ref().unwrap();
    assert_eq!(got.health, 81.0);
}

#[test]
fn a_shipped_spell_pays_its_cost_and_refuses_before_the_ready_tick() {
    let Some(fixture) = fixture() else {
        return;
    };
    // Mighty Blow, id 68: mana 160 per level, recast 10 000 ms.
    let record = SpellRecord::of(fixture.stack.get(9002, 68).expect("spell 68").record)
        .expect("a spell record");
    assert_eq!(record.mana_cost(5), 800.0);
    assert_eq!(record.recast_ticks(5.0, 5), 100);
    let mut caster = FigureStats::from_values(100, 5000, 0, 5, FigureClass::Hero);
    caster.spells.learn(68, 1.0);
    assert!(try_cast(&mut caster, &record, true, 20).is_ok());
    assert_eq!(caster.mana, 4200.0);
    assert_eq!(
        try_cast(&mut caster, &record, true, 119),
        Err(Refusal::OnCooldown { ready_tick: 120 })
    );
    assert!(try_cast(&mut caster, &record, true, 120).is_ok());
    assert_eq!(caster.mana, 3400.0);
}

#[test]
fn the_shipped_ability_rows_load_and_feed_a_figure() {
    let Some(fixture) = fixture() else {
        return;
    };
    let table = AbilityTable::from_mount(fixture.mount.mount());
    assert!(!table.is_empty());
    assert_eq!(table.regeneration(186), Some((0.0, 4.0)));
    assert_eq!(
        table.effect_bonus(475),
        Some(("ARMORPIERCE", 5.0)),
        "add-on 1 layers in"
    );
    let mut stats = FigureStats::from_values(100, 100, 0, 1, FigureClass::Hero);
    stats.grant_ability(&table, 186);
    stats.grant_ability(&table, 475);
    assert!((stats.health_regen_mod - 0.04).abs() < 1e-6);
    assert!((stats.armour_pierce - 0.05).abs() < 1e-6);
}

#[test]
fn every_shipped_unit_attack_list_reads_with_ordered_finite_bounds() {
    let Some(fixture) = fixture() else {
        return;
    };
    let mut entries = 0;
    for chunk in [9005u16, 9006] {
        for resolved in fixture.stack.iter_chunk(chunk) {
            for attack in AttackEntry::list_of(resolved.record) {
                for d in &attack.damage {
                    assert!(
                        d.min.is_finite() && d.max.is_finite(),
                        "unit {}",
                        resolved.id
                    );
                    assert!(
                        d.min <= d.max,
                        "unit {}: {} > {}",
                        resolved.id,
                        d.min,
                        d.max
                    );
                }
                entries += 1;
            }
        }
    }
    assert!(entries > 500, "{entries} attack entries");
}

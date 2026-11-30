// SPDX-License-Identifier: GPL-3.0-or-later
//! The impact records of Mana Drain, Thorns and Thorn Shield (SPELL-007, SPELL-01-38).
//!
//! The engine's handlers create the hit/resist record themselves (0x00729B30):
//! - Mana Drain (0x0073FDF0): a hit is type 3 for 25 ticks, a resist type 11 for 10;
//! - Thorns (0x00749D70): a damage round above 0 is type 3 for 25, a round of 0 type 11 for 10;
//! - Thorn Shield (0x00749BB0): type 3 whose length is the slot's whole new countdown.
//!
//! Before this lane none of the three handlers emitted a record, so the target showed only the
//! cast and the resolve of the chain.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::effects::{kind as fx, EffectAt, VisualEffect};
use sf_game::handlers::{ResistContext, RollSource, SwingContext, SwingRoll};
use sf_game::spells::{relation, school, LineRow, SpellRow};
use sf_game::stats::AttributeId;
use sf_game::{Cell, Figure, GameRng, JobTable, MapGrid, World};

const MANA_DRAIN: u16 = 9001;
const THORNS: u16 = 9002;
const THORN_SHIELD: u16 = 9003;

struct NeverResists;

impl RollSource for NeverResists {
    fn swing(&mut self, _: &mut GameRng, _: &SwingContext) -> SwingRoll {
        SwingRoll { raw: 0, hit: false }
    }
    fn resisted(&mut self, _: &mut GameRng, _: &ResistContext) -> bool {
        false
    }
}

fn row(id: u16, line: u16, rel: u8, params: &[u32]) -> SpellRow {
    let mut p = [0u32; 10];
    p[..params.len()].copy_from_slice(params);
    SpellRow {
        id,
        line,
        mana: 5,
        cast_ms: 1000,
        recast_ms: 2000,
        min_range: 0,
        max_range: 15,
        relation: rel,
        target_kind: 1,
        params: p,
        ..SpellRow::default()
    }
}

/// A caster (1) and a target (2) side by side with the three rows and their lines.
fn world() -> World {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.handlers.rolls = Box::new(NeverResists);
    for (slot, owner) in [(1u16, 1u16), (2, 2)] {
        let mut f = Figure {
            owner,
            race: u8::try_from(owner).unwrap(),
            cell: Cell::new(30 + slot, 32),
            level: 1,
            ..Figure::default()
        };
        for (id, base) in [
            (AttributeId::Life, 100u16),
            (AttributeId::Stamina, 100),
            (AttributeId::Wisdom, 100),
            (AttributeId::Mana, 100),
            (AttributeId::Charisma, 40),
        ] {
            f.stats.get_mut(id).base = base;
        }
        world.insert(slot, f);
        world.start_idle(slot);
    }
    world
        .handlers
        .spells
        .insert_row(row(MANA_DRAIN, 68, relation::ENEMY, &[30]));
    world.handlers.spells.insert_line(LineRow {
        id: 68,
        school: school::MIND,
        ..LineRow::default()
    });
    world
        .handlers
        .spells
        .insert_row(row(THORNS, 61, relation::FRIEND, &[3]));
    world.handlers.spells.insert_line(LineRow {
        id: 61,
        school: school::FIRE,
        ..LineRow::default()
    });
    world
        .handlers
        .spells
        .insert_row(row(THORN_SHIELD, 47, relation::FRIEND, &[10000]));
    world.handlers.spells.insert_line(LineRow {
        id: 47,
        school: school::FIRE,
        ..LineRow::default()
    });
    world
}

fn run(world: &mut World) {
    let mut planner = sf_game::GridPlanner;
    world.step(&mut planner);
}

/// The records of `spell`, oldest first, of the given kind.
fn hits(world: &World, spell: u16, kind: u16) -> Vec<VisualEffect> {
    world
        .visual_effects
        .iter()
        .filter(|(_, e)| e.spell == spell && e.kind == kind)
        .map(|(_, e)| *e)
        .collect()
}

#[test]
fn mana_drain_shows_its_hit_and_its_resist() {
    let mut world = world();
    world
        .add_spell(
            MANA_DRAIN,
            sf_game::spells::SpellTarget::figure(1),
            sf_game::spells::SpellTarget::figure(2),
        )
        .expect("slot");
    run(&mut world);
    let hit = hits(&world, MANA_DRAIN, fx::SPELL_HIT_TARGET);
    assert_eq!(hit.len(), 1, "a hit record");
    assert_eq!((hit[0].target, hit[0].length), (EffectAt::Figure(2), 25));
    assert_eq!(
        world.figure(2).unwrap().stats.mana.current(),
        67,
        "(charisma 40 + 15) * 30 * 2 / 100 = 33 drained"
    );
    // A resisted cast: a resisted record of 10 and no mana lost.
    struct AlwaysResists;
    impl RollSource for AlwaysResists {
        fn swing(&mut self, _: &mut GameRng, _: &SwingContext) -> SwingRoll {
            SwingRoll { raw: 0, hit: false }
        }
        fn resisted(&mut self, _: &mut GameRng, _: &ResistContext) -> bool {
            true
        }
    }
    world.handlers.rolls = Box::new(AlwaysResists);
    world
        .add_spell(
            MANA_DRAIN,
            sf_game::spells::SpellTarget::figure(1),
            sf_game::spells::SpellTarget::figure(2),
        )
        .expect("slot");
    run(&mut world);
    let resisted = hits(&world, MANA_DRAIN, fx::SPELL_TARGET_RESISTED);
    assert_eq!(resisted.len(), 1, "a resisted record");
    assert_eq!(
        (resisted[0].target, resisted[0].length),
        (EffectAt::Figure(2), 10)
    );
}

#[test]
fn thorns_shows_the_hit_on_the_attacker_or_the_resist_when_it_rounds_to_nothing() {
    let mut world = world();
    // The on-hit phase puts the thorn slot on the attacker (source = the shielded figure).
    world
        .add_spell(
            THORNS,
            sf_game::spells::SpellTarget::figure(2),
            sf_game::spells::SpellTarget::figure(1),
        )
        .expect("slot");
    run(&mut world);
    let hit = hits(&world, THORNS, fx::SPELL_HIT_TARGET);
    assert_eq!(hit.len(), 1, "a hit record on the attacker");
    assert_eq!((hit[0].target, hit[0].length), (EffectAt::Figure(1), 25));
    assert!(
        world.figure(1).unwrap().stats.life.current() < 100,
        "the attacker took the thorns"
    );
    // An attacker whose armour rounds the round to 0 gets the resisted record instead.
    if let Some(f) = world.figure_mut(1) {
        // 10^7 / (30100) leaves a factor that rounds Params[0] 3 to 0.
        f.stats.armor.base = 30_000;
    }
    world
        .add_spell(
            THORNS,
            sf_game::spells::SpellTarget::figure(2),
            sf_game::spells::SpellTarget::figure(1),
        )
        .expect("slot");
    run(&mut world);
    let resisted = hits(&world, THORNS, fx::SPELL_TARGET_RESISTED);
    assert_eq!(
        resisted.len(),
        1,
        "a damage round of 0 is a resisted record"
    );
    assert_eq!(
        (resisted[0].target, resisted[0].length),
        (EffectAt::Figure(1), 10)
    );
}

#[test]
fn thorn_shield_shows_a_record_for_its_whole_duration() {
    let mut world = world();
    world
        .add_spell(
            THORN_SHIELD,
            sf_game::spells::SpellTarget::figure(1),
            sf_game::spells::SpellTarget::figure(2),
        )
        .expect("slot");
    run(&mut world);
    let hit = hits(&world, THORN_SHIELD, fx::SPELL_HIT_TARGET);
    assert_eq!(hit.len(), 1, "the shield's own record");
    assert_eq!(
        (hit[0].target, hit[0].length),
        (EffectAt::Figure(2), 100),
        "10000 ms is 100 ticks: the record lasts the new countdown"
    );
    assert!(world.has_spell_line(2, 47), "the shield is on the target");
}

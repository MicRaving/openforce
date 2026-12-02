// SPDX-License-Identifier: GPL-3.0-or-later
//! Unit scenarios of the spell families added by spells2-l1 (SPELL-01-T2): each runs a row as
//! the install has it (Params of the line's first spell) in a small world.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use crate::battle::{BattleRules, RaceBattle};
use crate::figure::{figure_flags, KIND_AVATAR};

struct NeverResists;

impl crate::handlers::RollSource for NeverResists {
    fn swing(
        &mut self,
        _: &mut crate::GameRng,
        _: &crate::handlers::SwingContext,
    ) -> crate::handlers::SwingRoll {
        crate::handlers::SwingRoll { raw: 0, hit: false }
    }
    fn resisted(&mut self, _: &mut crate::GameRng, _: &ResistContext) -> bool {
        false
    }
}

const HERO_RACE: u8 = 1;
const BEAST_RACE: u8 = 2;

fn row(id: u16, line: u16, rel: u8, kind: u8, params: &[u32]) -> SpellRow {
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
        target_kind: kind,
        params: p,
        ..SpellRow::default()
    }
}

/// A hero (1) of race 1 and a beast (2) of race 2 side by side; the two races are enemies.
fn arena() -> World {
    let mut world = World::new(crate::MapGrid::flat(64), crate::JobTable::from_millis(&[]));
    world.handlers.spells = SpellCatalog::builtin();
    world.handlers.rolls = Box::new(NeverResists);
    let race = |faction| RaceBattle {
        faction,
        vis_day: 10,
        vis_night: 10,
        ..RaceBattle::default()
    };
    world.set_battle_rules(BattleRules::from_rows(
        &[(HERO_RACE, race(1)), (BEAST_RACE, race(2))],
        &[((1, 2), -100), ((2, 1), -100), ((1, 1), 100), ((2, 2), 100)],
    ));
    let mut hero = Figure {
        cell: crate::Cell::new(10, 10),
        level: 10,
        owner: 1,
        race: HERO_RACE,
        ..Figure::default()
    };
    hero.stats.life.base = 100;
    hero.stats.mana.base = 100;
    hero.stats.charisma.base = 40;
    hero.job.id = JobId::WARRIOR_NOTHING;
    // Every creation writes the figure's kind (COMBAT-01-35): the caster is the avatar.
    hero.job.task = crate::figure::KIND_AVATAR;
    let mut beast = Figure {
        cell: crate::Cell::new(11, 10),
        level: 1,
        unit_id: 750,
        race: BEAST_RACE,
        ..Figure::default()
    };
    beast.stats.life.base = 100;
    beast.stats.intelligence.base = 20;
    beast.job.id = JobId::WARRIOR_NOTHING;
    world.insert(1, hero);
    world.insert(2, beast);
    world
}

fn run(world: &mut World, ticks: u32) {
    for _ in 0..ticks {
        world.tick += 1;
        world.step_spells();
        world.step_projectiles();
    }
}

fn used(w: &World, f: u16) -> u16 {
    w.figure(f).unwrap().stats.life.used
}

#[test]
fn hypnotize_holds_in_periods_and_a_blow_breaks_it() {
    let mut w = arena();
    // Hypnotize (line 21, job 15): Params {2000, 9, 4}; Dominate's break 1693 (line 165).
    w.handlers
        .spells
        .insert_row(row(21, 21, 1, 1, &[2000, 9, 4]));
    w.handlers.spells.insert_row(row(0x69D, 165, 3, 1, &[2000]));
    w.add_spell(21, SpellTarget::figure(1), SpellTarget::figure(2))
        .unwrap();
    run(&mut w, 1);
    assert!(w.figure(2).unwrap().has_flag(figure_flags::FREEZED));
    assert!(w.has_spell_line(2, 165), "Dominate's break");
    run(&mut w, 5);
    assert!(w.figure(2).unwrap().has_flag(figure_flags::FREEZED));
    w.deal_damage(1, 2, 3);
    assert!(!w.has_spell_line(2, 21), "the blow ends the hypnosis");
    assert!(!w.figure(2).unwrap().has_flag(figure_flags::FREEZED));
}

#[test]
fn charm_makes_the_target_fight_on_the_casters_side() {
    let mut w = arena();
    // Charm (line 122, job 95): Params {4000, 1, 1, 2, 3, 1, 4}.
    w.handlers
        .spells
        .insert_row(row(1436, 122, 1, 1, &[4000, 1, 1, 2, 3, 1, 4]));
    w.handlers.spells.insert_row(row(0x69D, 165, 3, 1, &[2000]));
    let (a, b) = (w.figure(1).cloned().unwrap(), w.figure(2).cloned().unwrap());
    assert!(w.enemies(&a, &b));
    w.add_spell(1436, SpellTarget::figure(1), SpellTarget::figure(2))
        .unwrap();
    run(&mut w, 1);
    assert_eq!(w.figure(2).unwrap().master, 1);
    let (a, b) = (w.figure(1).cloned().unwrap(), w.figure(2).cloned().unwrap());
    assert!(
        !w.enemies(&a, &b),
        "the charmed beast takes the hero's race"
    );
    assert_eq!(w.relation_race(2), HERO_RACE);
}

#[test]
fn roots_keep_a_figure_from_stepping_and_hurt_it() {
    let mut w = arena();
    // Roots (line 189, job 163): Params {2000, 14, 8, 0, 28, 6}.
    w.handlers
        .spells
        .insert_row(row(2971, 189, 1, 1, &[2000, 14, 8, 0, 28, 6]));
    w.add_spell(2971, SpellTarget::figure(1), SpellTarget::figure(2))
        .unwrap();
    run(&mut w, 1);
    assert_eq!(used(&w, 2), 14);
    assert!(w.rooted(2));
    let before = w.figure(2).unwrap().cell;
    w.take_step(
        2,
        crate::Direction::new(0),
        crate::direction::PathCode::default(),
    );
    assert_eq!(w.figure(2).unwrap().cell, before, "a rooted figure stays");
    run(&mut w, 20);
    assert_eq!(used(&w, 2), 28, "a tick of Params[1] every Params[0] ms");
}

#[test]
fn invisibility_hides_from_the_battle_pick() {
    let mut w = arena();
    // Invisibility (line 86, job 70): Params {2000, 30, 0, 1, 2, 3}.
    w.handlers
        .spells
        .insert_row(row(1681, 86, 2, 1, &[2000, 30, 0, 1, 2, 3]));
    w.provoke(1, 2, 5);
    w.figure_mut(2).unwrap().flags |= figure_flags::AGGROED;
    assert_eq!(w.battle_pick(2), Some(1));
    w.add_spell(1681, SpellTarget::figure(1), SpellTarget::figure(1))
        .unwrap();
    run(&mut w, 1);
    assert!(w.hidden_from_enemies(1));
    assert_eq!(
        w.battle_pick(2),
        None,
        "the beast looks past the invisible hero"
    );
}

#[test]
fn invulnerability_takes_every_blow() {
    let mut w = arena();
    // Invulnerability (line 6, job 6): Params {6000}.
    w.handlers.spells.insert_row(row(24, 6, 2, 1, &[6000]));
    w.add_spell(24, SpellTarget::figure(1), SpellTarget::figure(1))
        .unwrap();
    run(&mut w, 1);
    w.deal_damage(2, 1, 40);
    w.deal_spell_damage(2, 1, 40, false);
    assert_eq!(used(&w, 1), 0);
}

#[test]
fn berserk_scales_the_attackers_blow() {
    let mut w = arena();
    // Berserk (line 152, job 109): Params {15000, 300}.
    w.handlers
        .spells
        .insert_row(row(1588, 152, 2, 1, &[15000, 300]));
    w.add_spell(1588, SpellTarget::figure(1), SpellTarget::figure(1))
        .unwrap();
    run(&mut w, 1);
    assert_eq!(w.on_hit_phase(1, 2, 4, true), 12, "Params[1] = 300 %");
    assert_eq!(w.on_hit_phase(1, 2, 4, false), 4, "melee only");
}

/// RACE-01-24: the orc drummer's War Cry (spell 1607, line 148, Params {10000, 125, 10, 10})
/// spurs the caster and the friends around it: their melee blows count 125 percent.
#[test]
fn the_drummers_war_cry_spurs_the_friends_around_it() {
    let mut w = arena();
    w.handlers
        .spells
        .insert_row(row(1607, 148, 2, 1, &[10000, 125, 10, 10]));
    let mut friend = w.figure(1).cloned().unwrap();
    friend.cell = crate::Cell::new(8, 10);
    w.insert(3, friend);
    let mut far = w.figure(1).cloned().unwrap();
    far.cell = crate::Cell::new(40, 40);
    w.insert(4, far);
    w.add_spell(1607, SpellTarget::figure(1), SpellTarget::figure(1))
        .unwrap();
    run(&mut w, 2);
    assert_eq!(w.on_hit_phase(1, 2, 8, true), 10, "the drummer's own blow");
    assert_eq!(w.on_hit_phase(3, 2, 8, true), 10, "a friend in the radius");
    assert_eq!(w.on_hit_phase(4, 2, 8, true), 8, "a friend out of reach");
}

/// SPELL-01-05: an AI figure that casts an aura line (0x94, War Cry) enters job 81 for
/// `Params[0]` ms, announces it, and falls idle; a player-ordered cast (the manual bit) goes on
/// to job 138.
#[test]
fn an_ai_war_cry_enters_job_81_and_a_player_one_does_not() {
    use crate::job::job_flags;
    let mut w = arena();
    w.handlers
        .spells
        .insert_row(row(1607, 148, 2, 1, &[10000, 125, 10, 10]));
    w.handlers.no_mana = true;
    let start = |w: &mut World, manual: bool| {
        let f = w.figure_mut(1).unwrap();
        f.job.id = JobId::CAST_RESOLVE;
        f.job.action_sub = 1607;
        f.job.target = crate::JobTarget {
            kind: 1,
            index: 1,
            ..crate::JobTarget::default()
        };
        // The task byte 10 marks the player's own order (0x006E7170 via 0x006C4DD0).
        f.job.task = if manual { 10 } else { 0 };
        f.job.action_type = 148;
        f.job.flags &= !job_flags::MANUAL_HIT_TARGET;
    };
    start(&mut w, false);
    w.cast_pre_resolve(1);
    let f = w.figure(1).unwrap();
    assert_eq!(f.job.id, JobId::MELEE_ABILITY);
    assert_eq!(
        f.countdown, 100,
        "Params[0] = 10000 ms at 10 ticks a second"
    );
    assert!(
        w.handlers.events.iter().any(|e| matches!(
            e,
            crate::handlers::GameEvent::SpellAdded { origin, .. }
                if *origin == crate::handlers::spell_origin::CAST
        )),
        "a cast's add carries the cast origin"
    );
    assert_eq!(
        w.handlers.spell_origin,
        crate::handlers::spell_origin::EFFECT,
        "the origin is reset after the add"
    );
    assert!(w
        .handlers
        .events
        .contains(&crate::handlers::GameEvent::MeleeAbility {
            figure: 1,
            spell: 1607,
            line: 148,
            ticks: 100,
        }));
    // Job 81 switches to idle when its time is up.
    for _ in 0..110 {
        w.step(&mut crate::GridPlanner);
        if w.figure(1).unwrap().job.id != JobId::MELEE_ABILITY {
            break;
        }
    }
    assert_eq!(w.figure(1).unwrap().job.id, JobId::WARRIOR_NOTHING);
    // The player's own order goes the normal way.
    start(&mut w, true);
    w.cast_pre_resolve(1);
    assert_eq!(w.figure(1).unwrap().job.id, JobId::CAST_POST_RESOLVE);
}

#[test]
fn raise_dead_raises_the_casters_side_from_the_summon_table() {
    let mut w = arena();
    // Raise Dead (line 30, job 52): Params {40, 16, 10}.
    w.handlers
        .spells
        .insert_row(row(32, 30, 2, 5, &[40, 16, 10]));
    w.handlers.spells.set_race_flags(HERO_RACE, 0x10);
    let mut corpse = w.figure(1).cloned().unwrap();
    corpse.cell = crate::Cell::new(12, 12);
    corpse.flags |= figure_flags::DEAD;
    corpse.job.task = 0;
    w.insert(3, corpse);
    w.add_spell(
        32,
        SpellTarget::figure(1),
        SpellTarget::cell(crate::Cell::new(12, 12)),
    )
    .unwrap();
    run(&mut w, 1);
    // Level 10 at 40 %: (1050 * 40) / 10000 = 4 -> unit 0x4E3 + 4.
    let risen = w
        .figures()
        .find(|(_, f)| f.unit_id == 0x4E7)
        .map(|(i, _)| i)
        .expect("a risen undead");
    assert_eq!(w.figure(risen).unwrap().owner, 1);
}

#[test]
fn spark_jumps_to_the_enemies_around_its_target() {
    let mut w = arena();
    // Spark (line 160, job 116): Params {3}.
    w.handlers.spells.insert_row(row(1615, 160, 1, 1, &[3]));
    let mut other = w.figure(2).cloned().unwrap();
    other.cell = crate::Cell::new(12, 10);
    w.insert(3, other);
    w.add_spell(1615, SpellTarget::figure(1), SpellTarget::figure(2))
        .unwrap();
    run(&mut w, 1);
    assert_eq!(used(&w, 2), 3);
    run(&mut w, 7);
    assert_eq!(used(&w, 3), 3, "the jump lands after 5 ticks");
}

#[test]
fn a_chain_jumps_from_figure_to_figure() {
    let mut w = arena();
    // Chain Pain (line 193, job 162): Params {1000, 10, 2, 14, 4}; Pain 14.
    w.handlers
        .spells
        .insert_row(row(2992, 193, 1, 1, &[1000, 10, 2, 14, 4]));
    for (slot, x) in [(3u16, 13u16), (4, 15)] {
        let mut other = w.figure(2).cloned().unwrap();
        other.cell = crate::Cell::new(x, 10);
        w.insert(slot, other);
    }
    w.add_spell(2992, SpellTarget::figure(1), SpellTarget::figure(2))
        .unwrap();
    run(&mut w, 40);
    for f in [2u16, 3, 4] {
        assert_eq!(used(&w, f), 10, "figure {f} took the chain's Pain");
    }
}

#[test]
fn a_pain_cast_by_the_games_own_command_hurts_and_leaves_a_hit_record() {
    // W-F8 ("a Pain cast on a goblin showed nothing"): the command the app's cast click sends,
    // through the real step, lands the damage and puts the hit record (type 3, Pain's line 18,
    // on the target figure) in the effect list the renderer draws from.
    use crate::commands::Command;
    use crate::effects::EffectAt;
    use crate::orders::CastTarget;
    let mut w = arena();
    let result = Command::Cast {
        caster: 1,
        spell: 14,
        target: CastTarget::Figure(2),
        queued: false,
    }
    .apply(&mut w);
    assert!(
        matches!(result, crate::commands::CommandResult::Cast(Ok(()))),
        "{result:?}"
    );
    let mut planner = crate::world::GridPlanner;
    let mut life_at_hit = None;
    for _ in 0..120 {
        w.step(&mut planner);
        let hit = w.visual_effects.iter().any(|(_, r)| {
            r.kind == 3 && r.line == 18 && r.target == EffectAt::Figure(2) && r.spell == 14
        });
        if hit && life_at_hit.is_none() {
            life_at_hit = Some(used(&w, 2));
        }
    }
    // The record and the damage come in the same tick (SPELL-01-13).
    assert_eq!(
        life_at_hit,
        Some(10),
        "Pain's Params[0] came off the goblin's life with the hit record: the player sees it"
    );
}

#[test]
fn an_area_visits_the_figures_by_eight_by_eight_blocks_not_by_slot() {
    // SPELL-01-40 (0x007195D0 / 0x00719230): block row outermost, block column inside, the slot
    // only breaks a tie inside one block.
    let mut w = arena();
    for (slot, x, y) in [(3u16, 17u16, 10u16), (4, 12, 10), (5, 10, 7), (6, 13, 11)] {
        let mut other = w.figure(2).cloned().unwrap();
        other.cell = crate::Cell::new(x, y);
        w.insert(slot, other);
    }
    let order: Vec<u16> = w
        .figures_within(crate::Cell::new(12, 10), 12)
        .into_iter()
        .filter(|f| *f >= 3)
        .collect();
    // (10,7) is block row 0; (12,10) and (13,11) share block (1,1) in slot order; (17,10) is
    // block (2,1).
    assert_eq!(order, vec![5, 4, 6, 3]);
}

#[test]
fn the_ai_heals_a_hurt_friend_and_strikes_an_enemy() {
    let mut w = arena();
    // A beast healer: Healing (line 2) and Pain (line 18) in its unit's book.
    w.handlers.spells.insert_row(row(19, 2, 2, 1, &[15]));
    w.set_spellbook(2, vec![19, 14]);
    w.figure_mut(2).unwrap().stats.mana.base = 100;
    let choice = w.ai_spell_choice(2, 1).unwrap();
    assert_eq!(choice.spell, 14, "nobody is hurt: Pain at the enemy");
    w.figure_mut(2).unwrap().stats.life.used = 50;
    let choice = w.ai_spell_choice(2, 1).unwrap();
    assert_eq!(
        (choice.spell, choice.target),
        (19, 2),
        "the hurt healer heals itself"
    );
    assert!(w.ai_cast(2, 1));
    assert_eq!(w.figure(2).unwrap().next_job.action_sub, 19);
}

/// Owner 2026-11-15 (docs/PARITY.md "Auto-attack"): a hero casts from the spell AI in the mode
/// "attack and cast" (its default, the original's rule 0x0075C5C1) and not in "attack only" or
/// "off"; the avatar never does by default (T-001) and does in "attack and cast".
#[test]
fn the_auto_attack_mode_gates_the_spell_ai() {
    let mut w = arena();
    w.handlers.spells.insert_row(row(19, 2, 2, 1, &[15]));
    w.set_spellbook(2, vec![19, 14]);
    w.figure_mut(2).unwrap().stats.mana.base = 100;
    // A hero (kind 9): default casts; attack only and off do not.
    w.figure_mut(2).unwrap().job.task = crate::heroes::KIND_HERO;
    assert!(w.ai_spell_choice(2, 1).is_some(), "default hero casts");
    for mode in [1u8, 0] {
        w.set_auto_attack(1, mode);
        assert!(w.ai_spell_choice(2, 1).is_none(), "hero mode {mode}");
    }
    w.set_auto_attack(1, 2);
    assert!(w.ai_spell_choice(2, 1).is_some());
    // The avatar (kind 10): never by default, yes in attack and cast.
    w.figure_mut(2).unwrap().job.task = KIND_AVATAR;
    assert!(w.ai_spell_choice(2, 1).is_none(), "default avatar never");
    w.set_auto_attack(0, 2);
    assert!(w.ai_spell_choice(2, 1).is_none(), "avatar off");
    w.set_auto_attack(2, 2);
    assert!(w.ai_spell_choice(2, 1).is_some(), "avatar attack and cast");
}

/// The battle AI scores an offensive spell against the caster's hate table, not only the blow's
/// target (0x0075C5C1 walks the table for each spell action; NPCSPELL-r43): the picked enemy
/// stands out of the spell's reach, a second enemy of the table stands in it, and that one is
/// the cast.
#[test]
fn the_ai_casts_at_the_hated_enemy_in_reach() {
    let mut w = arena();
    let mut bolt = row(2001, 1, 1, 1, &[5]);
    bolt.max_range = 3;
    w.handlers.spells.insert_row(bolt);
    w.set_spellbook(2, vec![2001]);
    w.figure_mut(2).unwrap().stats.mana.base = 100;
    w.figure_mut(1).unwrap().cell = crate::Cell::new(40, 10);
    let mut near = w.figure(1).cloned().unwrap();
    near.cell = crate::Cell::new(13, 10);
    w.insert(3, near);
    crate::combat::add_hate(w.figure_mut(2).unwrap(), 1, 100);
    crate::combat::add_hate(w.figure_mut(2).unwrap(), 3, 100);
    let choice = w
        .ai_spell_choice(2, 1)
        .expect("the enemy of the table in reach");
    assert_eq!(choice.target, 3);
}

/// A melee start after a spell carries the blow in the job record, not the spell it followed
/// (NPCSPELL-r43: the record of job 40 read spell 9/284 after an AI cast).
#[test]
fn a_melee_start_drops_the_spell_it_followed() {
    let mut w = arena();
    {
        let f = w.figure_mut(2).unwrap();
        f.job.action_type = 9;
        f.job.action_sub = 14;
    }
    w.begin_auto_attack(2, 1);
    let job = &w.figure(2).unwrap().job;
    assert_eq!(job.id, crate::JobId::HIT_TARGET);
    assert_eq!(job.action_type, crate::handlers::MELEE_ACTION);
    assert_eq!(job.action_sub, 1);
}

#[test]
fn feet_of_clay_slows_and_restores() {
    let mut w = arena();
    // Feet of Clay (line 210, job 155): Params {2000, 25, 8, 5, 28, 5}.
    w.handlers
        .spells
        .insert_row(row(3053, 210, 1, 5, &[2000, 25, 8, 5, 28, 5]));
    w.add_spell(
        3053,
        SpellTarget::figure(1),
        SpellTarget::cell(crate::Cell::new(11, 10)),
    )
    .unwrap();
    run(&mut w, 1);
    assert_eq!(w.figure(2).unwrap().stats.fight_speed.buff, -25);
    assert!(w.rooted(2));
    run(&mut w, 200);
    assert_eq!(w.figure(2).unwrap().stats.fight_speed.buff, 0);
    assert!(w.handlers.spell_table.is_empty());
}

#[test]
fn mutation_moves_and_restores_the_attributes() {
    let mut w = arena();
    // Mutation (line 199, job 157): Params {30000, 57, 117}.
    w.handlers
        .spells
        .insert_row(row(3008, 199, 1, 1, &[30000, 57, 117]));
    w.add_spell(3008, SpellTarget::figure(1), SpellTarget::figure(2))
        .unwrap();
    run(&mut w, 1);
    assert_ne!(w.figure(2).unwrap().stats.intelligence.buff, 0);
    run(&mut w, 400);
    assert_eq!(w.figure(2).unwrap().stats.intelligence.buff, 0);
}

#[test]
fn an_ordered_cast_is_a_one_shot_and_the_idle_resumes_the_auto_check() {
    // The owner's round-35 finding: "resume auto-attack repeats the last attack or spell
    // forever". The manual hit target mode belongs to the ordered chain (jobs 125/40/39/103/43/
    // 7/138); the idle that follows it drops the bit, and the automatic battle check resumes
    // ([trace T-001] the idle after 138 is 0xA0, and the auto check starts job 40 at tick 6892).
    // Before the fix `set_idle` kept the bit and the order for a surviving target, so the hero
    // re-cast its ordered spell at the spell's cadence for as long as the target lived.
    use crate::job::job_flags;
    use crate::orders::{CastTarget, Order, OrderMode};
    let mut w = arena();
    assert!(w.issue(
        1,
        Order::Cast {
            // Pain level 1 (spell 14, line 18) — the builtin catalog's only row.
            spell: 14,
            target: CastTarget::Figure(2),
        },
        OrderMode::Now,
    ));
    let mut planner = crate::world::GridPlanner;
    // Long past the cast chain and Pain's recast (2000 ms): a looping order would have cast again.
    for _ in 0..160 {
        w.step(&mut planner);
    }
    assert!(
        !w.figure(2).unwrap().has_flag(figure_flags::DEAD),
        "the beast survives the ordered Pain"
    );
    let f = w.figure(1).unwrap();
    assert!(
        f.manual.is_none(),
        "the ordered cast is over after the idle"
    );
    assert_eq!(
        f.job.flags & job_flags::MANUAL_HIT_TARGET,
        0,
        "the idle after the cast clears the manual bit (the ordered chain is a one-shot)"
    );
    // The automatic check took over: the adjacent hostile beast is fought with the blow (job 40),
    // not with another ordered Pain.
    assert!(
        matches!(
            f.job.id,
            JobId::HIT_TARGET | JobId::HUNT_TARGET | JobId::WARRIOR_NOTHING
        ),
        "the auto check resumes, got job {}",
        f.job.id.0
    );
}

#[test]
fn the_portrait_lists_a_buff_and_a_debuff_by_the_spells_cast_type() {
    let mut w = arena();
    let line = |id: u16, portrait: bool| LineRow {
        id,
        text_id: 0,
        school: school::MIND,
        ui_handle: format!("ui_spell_{id}"),
        aura: false,
        portrait,
    };
    w.handlers.spells.insert_line(line(900, true));
    w.handlers.spells.insert_line(line(901, true));
    w.handlers.spells.insert_line(line(902, false));
    // A friend-cast lasting spell (a buff), an enemy-cast one (a debuff), and one of a line
    // without the portrait flag.
    w.handlers
        .spells
        .insert_row(row(900, 900, relation::FRIEND, 1, &[2000]));
    w.handlers
        .spells
        .insert_row(row(901, 901, relation::ENEMY, 1, &[2000]));
    w.handlers
        .spells
        .insert_row(row(902, 902, relation::ENEMY, 1, &[2000]));
    w.add_spell(900, SpellTarget::figure(1), SpellTarget::figure(1))
        .unwrap();
    w.add_spell(901, SpellTarget::figure(1), SpellTarget::figure(2))
        .unwrap();
    w.add_spell(902, SpellTarget::figure(1), SpellTarget::figure(2))
        .unwrap();
    let hero = w.portrait_effects(1);
    assert_eq!(hero.len(), 1, "only the portrait line shows");
    assert_eq!(hero[0].line, 900);
    assert!(!hero[0].debuff, "CastType1 friend is a buff");
    let beast = w.portrait_effects(2);
    assert_eq!(beast.len(), 1);
    assert_eq!(beast[0].line, 901);
    assert!(beast[0].debuff, "CastType1 enemy is a debuff");
}

const FRIEND_RACE: u8 = 3;
const ALLY_AURA: u16 = 1076;
const ALLY_AURA_LINE: u16 = 110;
const ALLY_AURA_PICK: u16 = 9001;
const ALLY_PICK_LINE: u16 = 35;

/// The AllyAuras tests' arena: the hero (slot 1, race 1, the player's) with a beast (slot 2,
/// race 2, an enemy by the faction table), an **ally** (slot 3, race 3, no owner, the same
/// faction as the hero, a unit-table fighter) and an **allied civilian** (slot 4, a worker's
/// task) beside it, and the Aura of Fast Fighting (spell 1076, line 110) cast by the hero: every
/// 1000 ms, kind 1 (a friendly aura), within 9 cells, the sub-spell Weaken 9001 (line 35,
/// strength -20 for 30000 ms) to one figure that does not carry it yet.
fn allied_arena() -> World {
    let mut w = arena();
    let race = |faction| RaceBattle {
        faction,
        vis_day: 10,
        vis_night: 10,
        ..RaceBattle::default()
    };
    w.set_battle_rules(BattleRules::from_rows(
        &[
            (HERO_RACE, race(1)),
            (BEAST_RACE, race(2)),
            (FRIEND_RACE, race(1)),
        ],
        &[((1, 2), -100), ((2, 1), -100), ((1, 1), 100), ((2, 2), 100)],
    ));
    let ally_figure = |cell: crate::Cell, task: u8| {
        let mut f = Figure {
            cell,
            level: 1,
            unit_id: 901,
            owner: 0,
            race: FRIEND_RACE,
            ..Figure::default()
        };
        f.stats.life.base = 100;
        f.job.id = JobId::WARRIOR_NOTHING;
        f.job.task = task;
        f
    };
    w.insert(
        3,
        ally_figure(crate::Cell::new(9, 10), crate::figure::KIND_UNIT),
    );
    w.insert(
        4,
        ally_figure(crate::Cell::new(12, 10), crate::rts::task::WOODCUTTER),
    );
    w.handlers.spells.insert_row(row(
        ALLY_AURA,
        ALLY_AURA_LINE,
        relation::FRIEND,
        1,
        &[1000, 2, 9, 30, 10, 1, u32::from(ALLY_AURA_PICK), 1, 3],
    ));
    w.handlers.spells.insert_row(row(
        ALLY_AURA_PICK,
        ALLY_PICK_LINE,
        relation::FRIEND,
        1,
        &[20, 30000],
    ));
    w.add_spell(ALLY_AURA, SpellTarget::figure(1), SpellTarget::figure(1))
        .unwrap();
    w
}

/// A digest of what an aura run did, wider than [`World::state_hash`] (which keeps the save
/// format and feeds only the tick, the cells, the owners, the job ids and the flags): the random
/// stream's state, and per figure of the arena the sub-spell's line, the strength change it took
/// and the mana it spent. A different pick, a different draw or a sub-spell on another figure
/// changes it, so the off run below can fail - it is not only a pin of the engine's owner rule.
fn aura_digest(w: &World) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |v: u64| {
        for b in v.to_le_bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    let (a, b, c) = w.rng.words();
    for v in [w.tick, u64::from(a), u64::from(b), u64::from(c)] {
        feed(v);
    }
    for figure in 1..=4u16 {
        feed(u64::from(figure));
        feed(u64::from(w.has_spell_line(figure, ALLY_PICK_LINE)));
        let (buff, mana) = w
            .figure(figure)
            .map_or((0, 0), |f| (f.stats.strength.buff, f.stats.mana.used));
        feed(buff as i64 as u64);
        feed(u64::from(mana));
    }
    hash
}

/// The caster's side of a run: the stream's state and what the pick did to the caster (its line,
/// the strength change, the mana paid). Two worlds whose picks agree must agree here.
fn caster_run(w: &World) -> ((u16, u16, u16), bool, i8, u16) {
    let (buff, mana) = w
        .figure(1)
        .map_or((0, 0), |f| (f.stats.strength.buff, f.stats.mana.used));
    (
        w.rng.words(),
        w.has_spell_line(1, ALLY_PICK_LINE),
        buff,
        mana,
    )
}

/// The AllyAuras mod (r70, `Rules::allied_auras`): with the switch on, a friendly aura also
/// reaches an ally - a figure of the caster's friends (0x006FE953) - as well as its own owner's
/// figures; with the switch off only the owner's do, as the engine picks (0x0072FD40's kind-1
/// test). The switch adds candidates, so the caster keeps getting its own aura either way.
#[test]
fn an_allied_figure_takes_the_aura_with_the_switch_on_only() {
    // Off (the engine's rule): the caster is the only kind-1 candidate, the ally none.
    let mut off = allied_arena();
    assert!(!off.rules.allied_auras, "the switch ships off");
    run(&mut off, 30);
    assert!(
        off.has_spell_line(1, ALLY_PICK_LINE),
        "the caster's own aura"
    );
    assert!(
        !off.has_spell_line(3, ALLY_PICK_LINE),
        "the ally stays out while the switch is off (base 756a4c06)"
    );
    // On: the ally is a candidate beside the caster and gets the sub-spell too.
    let mut on = allied_arena();
    on.rules.allied_auras = true;
    run(&mut on, 30);
    assert!(on.has_spell_line(1, ALLY_PICK_LINE));
    assert!(
        on.has_spell_line(3, ALLY_PICK_LINE),
        "the ally takes the aura with the switch on"
    );
    assert_eq!(
        on.figure(3).map(|f| f.stats.strength.buff),
        Some(-20),
        "and the sub-spell's change is on it"
    );
}

/// The switch never widens the pick to an enemy: the beast (race 2, hostile to the caster's
/// faction) is dropped by the kind-1 branch before the friend test is asked.
#[test]
fn an_enemy_never_takes_a_friendly_aura() {
    let mut w = allied_arena();
    w.rules.allied_auras = true;
    run(&mut w, 30);
    assert!(!w.has_spell_line(2, ALLY_PICK_LINE), "the beast is hostile");
    assert_eq!(w.figure(2).map(|f| f.stats.strength.buff), Some(0));
}

/// The mod's civilian filter, kept for the friendly pick: an allied worker is a friend the switch
/// would admit, but a strength aura is no civilian's - the mod's handler (and SFSF's it copies)
/// asks the engine's `isWarrior` first, and a worker is not one. The Healing and Regeneration
/// auras keep reaching it (their branches skip the test), which this test states in the shape the
/// pick reads: the line is a buff line, so the worker stays out with the switch on.
#[test]
fn an_allied_civilian_takes_no_buff_aura() {
    let mut off = allied_arena();
    assert!(!off.rules.allied_auras);
    run(&mut off, 30);
    let mut on = allied_arena();
    on.rules.allied_auras = true;
    run(&mut on, 30);
    assert!(!on.has_spell_line(4, ALLY_PICK_LINE), "the worker's task");
    assert_eq!(on.figure(4).map(|f| f.stats.strength.buff), Some(0));
    assert_eq!(on.figure(4).map(|f| f.stats.mana.used), Some(0));
}

/// With the switch off the rule is the engine's, and the run is what the base build's rule makes
/// of it, figure by figure; the digest pins the whole run too (the picks, the draws, the mana),
/// so a change in the off path fails here even where `state_hash` cannot see it.
#[test]
fn the_switch_off_leaves_the_aura_run_at_the_base_rule() {
    let mut w = allied_arena();
    assert!(!w.rules.allied_auras);
    run(&mut w, 300);
    // The engine's kind-1 pick: the caster alone (its own aura), nobody else.
    assert!(w.has_spell_line(1, ALLY_PICK_LINE));
    assert_eq!(w.figure(1).map(|f| f.stats.strength.buff), Some(-20));
    for slot in [2u16, 3, 4] {
        assert!(
            !w.has_spell_line(slot, ALLY_PICK_LINE),
            "figure {slot} takes nothing with the switch off"
        );
        assert_eq!(w.figure(slot).map(|f| f.stats.strength.buff), Some(0));
    }
    // 300 pulses of 1000 ms: the first pays 3 mana for the caster; once it carries the line the
    // pick finds nobody, so the run's mana is the digest's business, not a fixed sum here.
    assert!(w.figure(1).map(|f| f.stats.mana.used) >= Some(3));
    assert_eq!(
        aura_digest(&w),
        0x4ef2_e818_cf05_0a50,
        "the off run, pinned"
    );
    // The base rule's own run: the same arena with the ally and the civilian taken out of the
    // world. The caster's picks, draws and mana must be identical - with the switch off no ally
    // may enter the pick (an ally that got in would change the count, the draw and the run).
    let mut alone = allied_arena();
    alone.take_figure(3);
    alone.take_figure(4);
    run(&mut alone, 300);
    assert_eq!(
        caster_run(&w),
        caster_run(&alone),
        "the off pick is the base pick: the caster alone"
    );
    // The switch is what moves it: with it on the same arena draws and lands differently.
    let mut on = allied_arena();
    on.rules.allied_auras = true;
    run(&mut on, 300);
    assert_ne!(aura_digest(&on), aura_digest(&w));
}

/// SPELL-01-33: the five siege auras (lines 0xDF and 0xE1..=0xE4) pulse onto the nearest
/// **building** within `Params[2] + 10`, filtered by `Params[5]`, and their `Params[7]` physical
/// damage record lands 20 ticks later (0x0072FD40's line test; 0x006DC880 with 0x14; the effects
/// stage's object arm 0x006DCBA0 -> 0x006D6D80).
fn siege_aura_arena() -> World {
    use crate::rts::construction::{building_flags, BuildingRecord};
    let mut w = arena();
    for (index, cell) in [
        (1u16, crate::Cell::new(13, 10)),
        (2, crate::Cell::new(25, 10)),
    ] {
        w.rts.records.insert(
            index,
            BuildingRecord {
                cell,
                owner: 0,
                kind: 5,
                race: BEAST_RACE,
                flags: building_flags::COMPLETE | building_flags::STANDING,
                health: 100,
                life_current_max: 100,
                life_max: 100,
                ..BuildingRecord::default()
            },
        );
    }
    // Aura Siege Human, level 1 (spell 3310): P0 1000 ms, P2 radius 18, P5 kind 2 (hostile),
    // P7 damage 3; no sub-spell.
    w.handlers.spells.insert_row(row(
        3310,
        223,
        relation::FRIEND,
        1,
        &[1000, 0, 18, 0, 0, 2, 0, 3, 0, 0],
    ));
    w
}

#[test]
fn a_siege_aura_damages_only_the_nearest_hostile_building_and_twenty_ticks_later() {
    let mut w = siege_aura_arena();
    let near = w.rts.records.get(&1).map(|r| r.health).unwrap();
    let far = w.rts.records.get(&2).map(|r| r.health).unwrap();
    w.add_spell(3310, SpellTarget::figure(1), SpellTarget::figure(1))
        .expect("the aura is on its caster");
    // Its first run takes hold and pulses at once; the record flies 20 ticks (0x14).
    run(&mut w, 1);
    assert_eq!(
        w.handlers.spell_table.building_hits.len(),
        1,
        "one damage record a pulse"
    );
    run(&mut w, 19);
    assert_eq!(
        w.rts.records.get(&1).map(|r| r.health),
        Some(near),
        "the record has not landed yet"
    );
    run(&mut w, 2);
    let after = w.rts.records.get(&1).map(|r| r.health).unwrap();
    assert!(
        after < near,
        "the near hostile building took Physical(3): {after} of {near}"
    );
    assert_eq!(
        (near - after) % 3,
        0,
        "the damage is the row's Params[7] (3), the caster is no siege unit"
    );
    assert_eq!(
        w.rts.records.get(&2).map(|r| r.health),
        Some(far),
        "the far building is never picked: one building a pulse, the nearest"
    );
    // The aura keeps pulsing while it runs and the caster lives.
    run(&mut w, 100);
    assert!(
        w.rts.records.get(&1).map(|r| r.health).unwrap() < after,
        "the next pulses land too"
    );
}

#[test]
fn a_siege_aura_leaves_own_buildings_alone() {
    use crate::rts::construction::{building_flags, BuildingRecord};
    let mut w = siege_aura_arena();
    // The only building left is the caster's own: the kind-2 row takes hostiles only.
    w.rts.records.remove(&1);
    w.rts.records.insert(
        3,
        BuildingRecord {
            cell: crate::Cell::new(13, 10),
            owner: 1,
            kind: 5,
            race: HERO_RACE,
            flags: building_flags::COMPLETE | building_flags::STANDING,
            health: 100,
            life_current_max: 100,
            life_max: 100,
            ..BuildingRecord::default()
        },
    );
    w.add_spell(3310, SpellTarget::figure(1), SpellTarget::figure(1))
        .expect("the aura is on its caster");
    run(&mut w, 200);
    assert_eq!(
        w.rts.records.get(&3).map(|r| r.health),
        Some(100),
        "an own building takes no siege damage from a kind-2 aura"
    );
}

/// SPELL-01-33: the five siege lines are job 73 but not `Eng_spell_IsAuraSpell`'s set, so they
/// pass a figure as their cast vehicle and take the handler's object arm.
#[test]
fn the_siege_lines_are_the_auras_object_arm() {
    use crate::spells::magic::{AURA_LINES, SIEGE_AURA_LINES};
    for line in [223u16, 225, 226, 227, 228] {
        assert_eq!(spell_job(line), 73, "line {line} is the aura job");
        assert!(!AURA_LINES.contains(&line), "line {line} is no aura spell");
        assert!(
            SIEGE_AURA_LINES.contains(&line),
            "line {line} is a siege aura"
        );
    }
    assert_eq!(SIEGE_AURA_LINES.len(), 5);
    for line in [88u16, 89, 97, 103, 104, 114, 129] {
        assert!(
            !SIEGE_AURA_LINES.contains(&line),
            "line {line} keeps the figure arm"
        );
    }
}

/// SPELL-01-34: a line with no job (AddSpell's job 0) is a cast that does nothing - accepted,
/// mana paid, no effect, and the slot ends instead of staying in the table (the engine keeps an
/// unprocessed slot; ours ends it so the table cannot leak).
#[test]
fn a_job_zero_line_is_a_cast_with_no_effect() {
    let mut w = arena();
    // Spell Holy Might (line 57, no job in the AddSpell switch).
    w.handlers
        .spells
        .insert_row(row(59, 57, 5, 2, &[15, 3, 60, 0, 2000, 30000]));
    assert_eq!(spell_job(57), 0, "line 57 has no job");
    assert_eq!(w.can_cast(1, 59, 2), Ok(()), "the cast is accepted");
    let life_before = w.figure(2).map(|f| f.stats.life.used).unwrap();
    w.add_spell(59, SpellTarget::figure(1), SpellTarget::figure(2))
        .expect("the spell enters the table");
    run(&mut w, 3);
    assert_eq!(
        w.handlers.spell_table.len(),
        0,
        "no handler runs it; the slot is ended instead of staying"
    );
    assert_eq!(
        w.figure(2).map(|f| f.stats.life.used),
        Some(life_before),
        "nothing happened to the target"
    );
}

/// SPELL-01-34 (SPELL-006): Acid Cloud's race test. The handler (0x0072E370) skips a figure whose
/// race row's Flags byte lacks bit 1 (0x02) before the resist roll; the undead (flags 0x01) are
/// the case the shipped data has, so the cloud must not touch them.
#[test]
fn acid_cloud_spares_a_race_without_the_flag_bit() {
    let mut w = arena();
    // Line 75 (job 64), position kind 5: P0 radius 3, P1 interval, P2 runs, P3 damage 6.
    w.handlers.spells.insert_row(row(
        1,
        75,
        relation::ENEMY,
        5,
        &[3, 1000, 2, 6, 0, 0, 0, 0, 0, 0],
    ));
    w.handlers.spells.set_race_flags(HERO_RACE, 0x72);
    w.handlers.spells.set_race_flags(BEAST_RACE, 0x01);
    // Two targets beside the position: one of a race with bit 1, one undead (flags 0x01).
    let mut marked = w.figure(2).cloned().unwrap();
    marked.cell = crate::Cell::new(12, 10);
    marked.race = HERO_RACE;
    marked.stats.life.base = 100;
    w.insert(3, marked);
    let mut undead = w.figure(2).cloned().unwrap();
    undead.cell = crate::Cell::new(11, 11);
    undead.race = BEAST_RACE;
    undead.stats.life.base = 100;
    w.insert(4, undead);
    let at = crate::Cell::new(11, 10);
    w.add_spell(1, SpellTarget::figure(1), SpellTarget::cell(at))
        .expect("the cloud is in the table");
    run(&mut w, 2);
    let marked_used = w.figure(3).map(|f| f.stats.life.used).unwrap();
    let undead_used = w.figure(4).map(|f| f.stats.life.used).unwrap();
    assert!(
        marked_used > 0,
        "the race with bit 1 takes the cloud (used {marked_used})"
    );
    assert_eq!(
        undead_used, 0,
        "the race without bit 1 (undead, 0x01) is skipped"
    );
}

/// SPELL-01-34 (SPELL-008): Feign Death's spell ends when its lying job runs - job 115's code
/// (0x006DEE90) finds the figure's line 0x56/0x5D spell and calls EndSpell, so the marks and the
/// slot go at once while the figure lies.
#[test]
fn feign_death_ends_when_the_figure_lies_down() {
    let mut w = arena();
    // Line 93 (job 122): P0 the period, P1..P4 the forget bands.
    w.handlers
        .spells
        .insert_row(row(1, 93, relation::ENEMY, 1, &[1000, 20, 30, 40, 50]));
    w.add_spell(1, SpellTarget::figure(1), SpellTarget::figure(2))
        .expect("the spell enters the table");
    run(&mut w, 1);
    assert_eq!(
        w.figure(2).map(|f| f.job.id.0),
        Some(0x73),
        "the target lies in the feign-death job"
    );
    assert!(
        !w.has_spell_line(2, 93),
        "the spell ended with the lying job (base: it stayed until the next Params[0] run)"
    );
    assert_eq!(w.handlers.spell_table.len(), 0, "its slot is gone");
}

/// SPELL-01-34 (SPELL-010): Detect Magic pings a map object's type through the engine's ranges
/// (0x500.. 0x2B, 0x580.. 0x2C, 0x600.. 0x29, 0x680.. 0x2A; 0x00734A20/0x00734CB0), and the
/// sim's object table is that table. A tree (0x200) is no magic source.
#[test]
fn detect_magic_pings_the_magic_object_ranges_only() {
    use crate::rts::objects::ResourceObject;
    let mut w = arena();
    // Detect Magic (line 83, job 30, `CastType2` 4): P0 radius 15.
    w.handlers
        .spells
        .insert_row(row(1, 83, relation::ANY, 4, &[15]));
    w.rts.objects.resources.insert(
        1,
        ResourceObject::placed(0x590, crate::Cell::new(12, 10), 0, 5),
    );
    w.rts.objects.resources.insert(
        2,
        ResourceObject::placed(0x210, crate::Cell::new(9, 10), 0, 5),
    );
    w.add_spell(
        1,
        SpellTarget::figure(1),
        SpellTarget::cell(crate::Cell::new(10, 10)),
    )
    .expect("the detection is in the table");
    run(&mut w, 2);
    let pings: Vec<u8> = w
        .handlers
        .spell_table
        .detections
        .iter()
        .map(|d| d.ping)
        .collect();
    assert_eq!(
        pings,
        vec![0x2C],
        "the lenya herb (0x590) pings, the tree does not"
    );
}

/// The figure arm of the cast gate (SPELL-01-04 step 2, 0x006F8C06 -> 0x006F8D2A ->
/// 0x00750B96): the range test is a look from the target's cell, not a distance - a wall between
/// the two refuses the cast at any distance inside the row's range.
#[test]
fn a_wall_between_caster_and_target_refuses_the_figure_cast_reach() {
    let mut w = arena();
    let row = w.handlers.spells.row(14).cloned().expect("Pain level 1");
    // Three cells apart, in plain view: the reach test passes.
    w.figure_mut(1).unwrap().cell = crate::Cell::new(10, 10);
    w.figure_mut(2).unwrap().cell = crate::Cell::new(13, 10);
    assert!(
        w.cast_reach_ok(1, 2, &row),
        "the look from the beast's cell sees the hero"
    );
    // A wall on the cells between them (a blocked building field shades what lies behind it).
    let sector = w.grid.sector(crate::Cell::new(11, 10));
    for x in 11..=12 {
        let at = crate::Cell::new(x, 10);
        assert!(w.grid.set_dynamic(
            at,
            crate::map::cell_flags::BLOCKED | crate::map::cell_flags::BUILDING_FIELD,
            sector,
            0
        ));
    }
    assert!(
        !w.cast_reach_ok(1, 2, &row),
        "the wall blocks the target's look at the caster"
    );
}

/// Rock Bullet's ten-per-cent tier (0x00745467): six target unit ids take `(damage * 100 + 50) /
/// 1000`; any other unit takes the plain `(factor * Params[0] + 5000) / 10000`.
#[test]
fn rock_bullet_cuts_a_tenth_for_the_six_siege_units() {
    let plain = rock_bullet_damage(0x750);
    assert!(plain > 0, "the plain damage is a real number");
    for unit in [0x8BCu16, 0x8BE, 0x8BF, 0x8C4, 0x8C5, 0x8C9] {
        assert_eq!(
            rock_bullet_damage(unit),
            ((u32::from(plain) * 100 + 50) / 1000) as u16,
            "unit 0x{unit:04X} takes a tenth of {plain}"
        );
    }
}

/// The set-8 double of Rock Bullet (0x00745438): a caster wearing set effect 8 does double damage
/// whenever its `Random(100) < 26` gate passes and the plain damage otherwise - never anything in
/// between; the gate is drawn for a wearer only, so the stream's start is the same in both runs.
#[test]
fn rock_bullet_doubles_for_a_set_eight_caster() {
    let (mut doubled, mut plain) = (0u32, 0u32);
    for seed in 0..=200u16 {
        // A spread of start states (the low bits alone barely move the scaled draw).
        let start = crate::rng::GameRng::from_words(seed.wrapping_mul(40_503), 0x1234, 0xABCD);
        let a = rock_bullet_damage_with(0x750, None, start);
        let b = rock_bullet_damage_with(0x750, Some(8), start);
        assert!(
            b == a || b == a * 2,
            "seed {seed}: {a} -> {b} is neither the plain nor the doubled damage"
        );
        if b == a * 2 {
            doubled += 1;
        } else {
            plain += 1;
        }
    }
    assert!(
        doubled > 0 && plain > 0,
        "the double's gate never opened or never closed ({doubled} doubled, {plain} plain)"
    );
}

/// The damage a rock bullet of row 7 (line 139, Params[0] 1000) puts into its projectile record
/// against a target of `unit`: the record's own payload, so a test reads the row's computed
/// damage instead of the armour-reduced life word.
fn rock_bullet_damage(unit: u16) -> u16 {
    rock_bullet_damage_with(unit, None, crate::rng::GameRng::new_game())
}

fn rock_bullet_damage_with(unit: u16, set: Option<u8>, start: crate::rng::GameRng) -> u16 {
    let mut w = arena();
    w.rng = start;
    w.handlers.spells.insert_row(row(7, 139, 1, 1, &[1000]));
    w.figure_mut(2).unwrap().unit_id = unit;
    if let Some(effect) = set {
        w.figure_mut(1).unwrap().set_bonus = effect;
    }
    w.add_spell(7, SpellTarget::figure(1), SpellTarget::figure(2))
        .expect("Rock Bullet is in the table");
    for _ in 0..5 {
        w.tick += 1;
        w.step_spells();
        let payload = w
            .handlers
            .spell_table
            .deliveries
            .iter()
            .find_map(|d| match d.payload {
                Payload::Physical(n) => Some(n),
                _ => None,
            });
        if let Some(n) = payload {
            return n;
        }
    }
    0
}

/// Unit 0x50E's death ring (0x006FA035): the eight cells around the corpse; an enemy there of a
/// level not above the corpse's and below 51 % life takes its whole current life as a plain blow.
#[test]
fn a_0x50e_corpse_rings_damage_on_a_weakened_enemy_beside_it() {
    let mut w = arena();
    // The beast is the exploding unit, the hero beside it on its left.
    w.figure_mut(2).unwrap().unit_id = 0x50E;
    w.figure_mut(1).unwrap().level = 1;
    w.figure_mut(1).unwrap().stats.life.used = 60;
    assert_eq!(w.figure(1).unwrap().stats.life.current(), 40);
    w.deal_damage(1, 2, 10_000);
    assert!(
        w.figure(2).unwrap().has_flag(figure_flags::DEAD),
        "the 0x50E dies"
    );
    assert!(
        w.figure(1).unwrap().has_flag(figure_flags::DEAD),
        "the ring takes the hero's 40 life from no source"
    );
}

/// A third figure in the arena, a friend of the hero's race, for the shared-slot tests.
fn bystander(w: &mut World) -> u16 {
    let mut third = Figure {
        cell: crate::Cell::new(20, 20),
        level: 1,
        unit_id: 901,
        race: HERO_RACE,
        owner: 1,
        ..Figure::default()
    };
    third.stats.life.base = 100;
    w.insert(3, third);
    3
}

/// `0x00700A1E` keeps a slot of one of the twelve **area lines** when a figure carrying it dies
/// (`0x0072ABC0` -> `0x0072AD90`'s fixed set, `SHARED_SLOT_LINES`): the corpse leaves the list,
/// the slot runs on, and the hold lines let go of the corpse.
#[test]
fn an_area_lines_slot_outlives_the_figure_carrying_it() {
    let mut w = arena();
    let third = bystander(&mut w);
    // Freeze Area (line 0xCF) holds two figures at once: one slot on both lists.
    w.handlers.spell_table.fixture_slot(2, 7, 0xCF);
    w.handlers.spell_table.link(third, 7);
    w.figure_mut(2).unwrap().flags |= figure_flags::FREEZED;
    w.release_spells_on(2);
    assert!(
        w.handlers.spell_table.get(7).is_some(),
        "an area line's slot is kept (0x0072ABC0 answers 1)"
    );
    assert!(
        !w.handlers.spell_table.on_figure(2).contains(&7),
        "the corpse leaves the slot's list (0x006FAD57)"
    );
    assert!(
        w.handlers.spell_table.on_figure(third).contains(&7),
        "the other figure keeps holding it"
    );
    assert!(
        !w.figure(2).unwrap().has_flag(figure_flags::FREEZED),
        "the hold lets go of the corpse (0x0072A5A0)"
    );
    // The set decides, not the holder count: the last holder's death keeps the slot too (the
    // engine ends it only through the spell's own duration).
    w.release_spells_on(third);
    assert!(
        w.handlers.spell_table.get(7).is_some(),
        "an area line's slot is not ended by its last holder's death either"
    );
    assert!(w.handlers.spell_table.on_figure(third).is_empty());
}

/// Everything outside that set is ended at the holder's death even when another figure still
/// carries the slot - a summon's spell above all, whose slot sits on the pet's own list (the
/// figure-wide end `0x006FF6F9`, `spell_summon_r62`'s caster test).
#[test]
fn a_nonshared_lines_slot_ends_with_its_holder() {
    let mut w = arena();
    let third = bystander(&mut w);
    // Hypnotize (line 0x15) is a single-figure line, not one of the twelve.
    w.handlers.spell_table.fixture_slot(2, 8, 0x15);
    w.handlers.spell_table.link(third, 8);
    w.release_spells_on(2);
    assert!(
        w.handlers.spell_table.get(8).is_none(),
        "a non-area line is ended at once (EndSpell), for every holder"
    );
    assert!(w.handlers.spell_table.on_figure(third).is_empty());
    assert!(
        !SHARED_SLOT_LINES.contains(&0x15),
        "the set is the twelve area lines only"
    );
}

/// SPELL-01-45 (0x00729B30, the position resolve 0x00729D80): an effect a spell adds rides the
/// spawner's own target. A spell aimed at a **map position** has no figure to hang the record on,
/// so the record stands on that cell - a ground cast's burst shows where the player aimed.
#[test]
fn an_effect_of_a_ground_spell_stands_where_the_spell_landed() {
    use crate::effects::EffectAt;
    use crate::spells::{SpellSlot, SpellTarget};
    let mut w = arena();
    let at = crate::Cell::new(20, 21);
    let slot = SpellSlot {
        spell: 14,
        line: 18,
        source: SpellTarget::figure(1),
        target: SpellTarget::cell(at),
        ..SpellSlot::default()
    };
    // The handler names no figure (a ground hit): the record takes the spawner's position.
    w.spell_effect(3, &slot, 0, 10);
    let (key, record) = w
        .visual_effects
        .iter()
        .last()
        .map(|(k, r)| (k, *r))
        .expect("a record");
    assert_eq!(record.target, EffectAt::Cell(at), "record {key}");
    assert_eq!(record.spell, 14);
    assert_eq!(record.source, EffectAt::Figure(1));
}

/// SPELL-01-45: a spell aimed at a **figure** keeps its record on the figure, so the drawing side
/// carries it along while the figure walks; a caller that names no figure falls back to the
/// spell's own target.
#[test]
fn an_effect_on_a_figure_follows_the_figure() {
    use crate::effects::EffectAt;
    use crate::spells::{SpellSlot, SpellTarget};
    let mut w = arena();
    let slot = SpellSlot {
        spell: 14,
        line: 18,
        source: SpellTarget::figure(1),
        target: SpellTarget::figure(2),
        ..SpellSlot::default()
    };
    w.spell_effect(3, &slot, 2, 10);
    let record = w.visual_effects.iter().last().map(|(_, r)| *r);
    assert_eq!(
        record.map(|r| r.target),
        Some(EffectAt::Figure(2)),
        "on the figure, not on a cell taken at cast time"
    );
    // The figure walks: the record still names it, so it is drawn at the figure's new cell.
    let before = w.figure(2).unwrap().cell;
    w.figure_mut(2).unwrap().cell = crate::Cell::new(before.x + 3, before.y);
    assert_eq!(
        w.visual_effects
            .iter()
            .filter(|(_, r)| r.target == EffectAt::Figure(2))
            .count(),
        1,
        "still the figure's record after it stepped away"
    );
    // A caller that names no figure takes the spell's own target figure.
    w.spell_effect(3, &slot, 0, 10);
    assert_eq!(
        w.visual_effects.iter().last().map(|(_, r)| r.target),
        Some(EffectAt::Figure(2))
    );
}

/// SPELL-01-47: the target arms of both provoke gates. An owned caster leaves no hate
/// in an unkillable or invalid target; an unowned one does by a spell. A target in job 38 or
/// walking in mode 1 ignores every caster, through a spell and through damage.
#[test]
fn the_provoke_gates_target_arms_keep_the_hate_table_empty() {
    let hate = |w: &World, f: u16| w.figure(f).unwrap().hate.iter().any(|e| e.figure != 0);
    // (target set-up, caster's owner, a spell records, damage records)
    type Setup = fn(&mut Figure);
    let cases: [(Setup, u16, bool, bool); 8] = [
        (|_| {}, 1, true, true),
        (|t| t.flags |= figure_flags::UNKILLABLE, 1, false, false),
        // The unowned arm of the spell gate skips the flag test; the damage path never had one.
        (|t| t.flags |= figure_flags::UNKILLABLE, 0, true, true),
        (|t| t.job.task = 6, 1, false, true),
        (|t| t.job.task = 6, 0, true, true),
        (|t| t.job.id = JobId(38), 0, false, false),
        (|t| t.job.walking_mode = 1, 0, false, false),
        (|t| t.job.walking_mode = 2, 1, true, true),
    ];
    for (n, (setup, owner, by_spell, by_damage)) in cases.into_iter().enumerate() {
        for spell in [true, false] {
            let mut w = arena();
            w.figure_mut(1).unwrap().owner = owner;
            // The target needs an owner of its own when the caster has none.
            w.figure_mut(2).unwrap().owner = 2;
            setup(w.figure_mut(2).unwrap());
            if spell {
                w.spell_aggro(1, 2);
            } else {
                w.deal_damage(1, 2, 3);
            }
            let want = if spell { by_spell } else { by_damage };
            assert_eq!(hate(&w, 2), want, "case {n}, spell {spell}");
        }
    }
}

/// 0x006FE704 reads the job record: the kind byte, and for kind 15 the job id.
#[test]
fn the_valid_target_test_reads_the_job_kind_and_job() {
    let mut f = Figure::default();
    for kind in 0..=40u8 {
        f.job.task = kind;
        assert_eq!(
            crate::spells::valid_spell_target(&f),
            !matches!(kind, 6 | 7 | 22..=24 | 30),
            "kind {kind}"
        );
    }
    f.job.task = 15;
    for job in [68, 69, 134, 135] {
        f.job.id = JobId(job);
        assert!(!crate::spells::valid_spell_target(&f), "job {job}");
    }
    f.job.id = JobId(42);
    assert!(crate::spells::valid_spell_target(&f));
}

/// SPELL-01-48: a figure that dies in a shared hold slot gives up the slot's bits and
/// loses the matching figure flags - Hypnotize Area all three, Freeze Area not "has spells" -
/// unless another slot on it carries the bit. The slot runs on, its target unchanged.
#[test]
fn a_corpse_releases_the_hold_bits_of_its_shared_slot() {
    use crate::spells::{slot_flags, HAS_SPELLS, SHIELDED};
    const ALL: u8 = slot_flags::UNFREEZE
        | slot_flags::CHECK_SPELLS_BEFORE_JOB2
        | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE;
    let held = figure_flags::FREEZED | HAS_SPELLS | SHIELDED;
    for (line, keeps, slot_keeps) in [
        (0xD7, 0, 0),
        (0xCF, HAS_SPELLS, slot_flags::CHECK_SPELLS_BEFORE_JOB2),
        // A shared line without a release keeps everything.
        (0xC8, held, ALL),
    ] {
        for other in [false, true] {
            let mut w = arena();
            w.handlers.spell_table.fixture_slot(2, 7, line);
            w.handlers.spell_table.get_mut(7).unwrap().flags = ALL;
            if other {
                // Another shared slot on the corpse holds the freeze.
                w.handlers.spell_table.fixture_slot(2, 8, 10);
                w.handlers.spell_table.get_mut(8).unwrap().flags = slot_flags::UNFREEZE;
            }
            w.figure_mut(2).unwrap().flags |= held;
            let target = w.handlers.spell_table.get(7).unwrap().target;
            w.release_spells_on(2);
            let want = keeps | if other { figure_flags::FREEZED } else { 0 };
            assert_eq!(
                w.figure(2).unwrap().flags & held,
                want,
                "line {line:#x}, other {other}"
            );
            let slot = w.handlers.spell_table.get(7).expect("the slot runs on");
            assert_eq!(slot.flags & ALL, slot_keeps, "line {line:#x}");
            assert_eq!(slot.target, target, "nothing re-targets it");
            assert!(w.handlers.spell_table.on_figure(2).iter().all(|i| *i != 7));
        }
    }
}

/// The dispel's branch without an aura on the target (0x007353D0's tail): the bands run against
/// the level table's `AbilityMax` for the target's level. A band that "ends" leaves the dispel to
/// its second run; a kept one deletes it at once, and above `Params[2]` no number is drawn.
#[test]
fn a_dispel_without_an_aura_runs_the_bands_on_the_level_table() {
    for (ability_max, stays) in [(3u8, true), (20, false)] {
        for white in [true, false] {
            let mut w = arena();
            let (id, line) = if white { (1184, 96) } else { (1195, 112) };
            w.handlers
                .spells
                .insert_row(row(id, line, 1, 1, &[3, 5, 8, 20_000]));
            let mut table = crate::experience::XpCatalog::default();
            // The beast is level 1: the largest row at or below it answers, not a later one.
            table.insert_ability_max(1, ability_max);
            table.insert_ability_max(2, 1);
            w.xp.catalog = Some(std::sync::Arc::new(table));
            w.add_spell(id, SpellTarget::figure(1), SpellTarget::figure(2))
                .unwrap();
            let stream = w.rng;
            run(&mut w, 1);
            assert_eq!(w.has_spell_line(2, line), stays, "AbilityMax {ability_max}");
            assert_eq!(w.rng, stream, "neither side of the bands draws");
            run(&mut w, 400);
            assert!(!w.has_spell_line(2, line), "it runs out");
        }
    }
}

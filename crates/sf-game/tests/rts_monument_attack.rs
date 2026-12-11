// SPDX-License-Identifier: GPL-3.0-or-later
//! Attacking a monument or bindstone: the order, job 8, the power drain and what an emptied
//! stone takes with it (RTS-01-48).
//!
//! The engine's rule (read at the cited addresses):
//! - an attack order on a target record of kind 3 (a map object) arms **job 8**
//!   WalkToAttackMonument (`0x006FAF7A` -> `0x006C5580(8)`), which arrives in job 40 as every
//!   walk-to-attack job does (FIG-JOB-07);
//! - the blow lands in `0x006B7D70`: for an object of kind `0x301` or `0x303..=0x309` the slot's
//!   **current power** loses the blow's weapon damage (`0x00754CB0`, saturating), and only a slot
//!   whose power is above 0 is hit at all (`0x00755180`);
//! - a slot the blow empties is reset (`0x006BB6E0`): owner 0, the board places it was the last
//!   holder of unbound with their living figures killed, the productions cancelled, and a
//!   non-bindstone gives its former holder back 10 units of maximum rune power
//!   (`0x006A2B10` with 10, capped at 10000).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::job::{job_flags, JobId, JobTable};
use sf_game::map::MapGrid;
use sf_game::rts::objects::SpecialObject;
use sf_game::rts::{Monument, ProductionItem};
use sf_game::{Cell, Figure, World};

const PLAYER: u16 = 1;

fn world() -> World {
    let jobs = JobTable::from_millis(&[
        (JobId::WARRIOR_NOTHING, 500),
        (JobId::NOTHING, 500),
        (JobId::GOTO, 790),
        (JobId::WALK_TO_ATTACK_MONUMENT, 790),
        (JobId::HIT_TARGET, 1300),
    ]);
    World::new(MapGrid::flat(64), jobs)
}

/// A slot of `kind` at `cell` held by `owner` with `power` of its `max`.
fn monument(world: &mut World, id: u16, kind: u16, cell: Cell, owner: u16, power: u16) -> u16 {
    let mut m = Monument::placed(&SpecialObject {
        id,
        kind,
        cell,
        angle: 0,
        capacity: 1,
    });
    m.owner = owner;
    m.power = power;
    m.power_max = 60;
    world.rts.monuments.insert(id, m);
    id
}

/// A fighter with a fixed 3-damage weapon and a 3..3 blow band: every blow takes exactly 3.
fn fighter(world: &mut World, index: u16, cell: Cell, owner: u16) {
    let mut f = Figure {
        owner,
        cell,
        ..Figure::default()
    };
    f.stats.strength.base = 100;
    f.stats.life.base = 50;
    f.stats.stamina.base = 50;
    f.stats.walk_speed.base = 100;
    f.melee.min_damage = 3;
    f.melee.max_damage = 3;
    f.melee.min_range = 1;
    f.melee.max_range = 1;
    f.job.id = JobId::WARRIOR_NOTHING;
    f.job.flags = job_flags::CHECK_BATTLE;
    world.insert(index, f);
}

fn step_until(world: &mut World, ticks: u32, done: impl Fn(&World) -> bool) -> bool {
    let mut planner = sf_game::GridPlanner;
    for _ in 0..ticks {
        if done(world) {
            return true;
        }
        world.step(&mut planner);
    }
    done(world)
}

#[test]
fn an_attack_order_on_an_enemy_monument_starts_job_8_and_walks_to_it() {
    let mut w = world();
    let m = monument(&mut w, 7, 0x303, Cell::new(20, 20), 2, 60);
    fighter(&mut w, 9, Cell::new(14, 20), PLAYER);
    assert!(w.order_attack_monument(9, m));
    let next = w.figure(9).unwrap().next_job;
    assert_eq!(next.id, JobId::WALK_TO_ATTACK_MONUMENT);
    assert_eq!(next.target.kind, 3, "an object target");
    assert_eq!(next.target.index, m);
    // The walk goal is a standing place beside the stone, not its own (solid) cell.
    let at = Cell::new(next.walk_to.0, next.walk_to.1);
    assert_ne!(at, Cell::new(20, 20));
    assert!(sf_game::path::heuristic(at, Cell::new(20, 20)) <= 3);
    // A figure of the stone's own owner cannot be ordered against it (the relation test
    // 0x0069B5E0: the same clan byte, like the building order's 0x006DA2C0).
    fighter(&mut w, 10, Cell::new(14, 22), 2);
    assert!(!w.order_attack_monument(10, m));
}

#[test]
fn three_blows_empty_the_stones_power_and_the_slot_is_reset() {
    let mut w = world();
    // Nine power, a 3-damage blow: the third blow empties it.
    let m = monument(&mut w, 7, 0x303, Cell::new(20, 20), 2, 9);
    let held = w.spawn_figure(0, Cell::new(24, 24), 2).unwrap();
    if let Some(f) = w.figure_mut(held) {
        f.board_place = 1;
        f.stats.life.base = 100;
    }
    assert!(w.bind_monument_place(2, m, 1));
    w.rts.power.insert(2, (5000, 8000));
    fighter(&mut w, 9, Cell::new(14, 20), PLAYER);
    assert!(w.order_attack_monument(9, m));
    let empty = |w: &World| w.rts.monuments.get(&m).is_some_and(|s| s.power == 0);
    assert!(step_until(&mut w, 400, empty), "the blows empty the slot");
    let slot = w.rts.monuments.get(&m).unwrap().clone();
    assert_eq!(slot.power, 0, "the current power is spent");
    assert_eq!(slot.power_max, 60, "the maximum is untouched by the blows");
    // The reset: no owner, no exit, no production, the bound place's figure dead.
    assert_eq!(slot.owner, 0);
    assert!(slot.exit.is_none());
    assert!(slot.queue.is_empty());
    assert!(w.rts.bound_places.get(&m).is_none_or(Vec::is_empty));
    assert!(
        w.figure(held)
            .is_none_or(|f| f.has_flag(sf_game::figure::figure_flags::DEAD)),
        "the last holder's bound figure dies with the stone"
    );
    // A non-bindstone gives its former holder 10 units of maximum rune power back (capped at
    // 10000; a unit is 100, RTS-01-05). The current regains its own unit per 60 steps.
    let (_, max_after) = w.rts.power.get(&2).copied().unwrap_or_default();
    assert_eq!(max_after, 9000);
    // The attacker has nothing left to hit: it stands down, and a further blow changes nothing.
    assert!(step_until(&mut w, 60, |w| w
        .figure(9)
        .is_some_and(|f| f.job.id == JobId::WARRIOR_NOTHING)));
    assert_eq!(w.rts.monuments.get(&m).unwrap().power, 0);
    // RTS-01-123 corrects RTS-01-48's "still a legal order": the kind-3 arm tests the slot's
    // current power (0x00755180) before the slot pick and the relation test, so a 0-power stone
    // refuses the order itself - no job 8, no walk. (The slot's own regrowth may have raised the
    // current above 0 during the idle wait; set it back so the test reads the rule.)
    if let Some(slot) = w.rts.monuments.get_mut(&m) {
        slot.power = 0;
    }
    assert!(
        !w.order_attack_monument(9, m),
        "a slot at 0 power refuses the order (0x00755180, RTS-01-123)"
    );
    assert!(
        w.figure(9)
            .is_some_and(|f| f.job.id != JobId::WALK_TO_ATTACK_MONUMENT
                && f.next_job.id != JobId::WALK_TO_ATTACK_MONUMENT),
        "no job 8 is armed for an empty stone"
    );
}

#[test]
fn a_destroyed_bindstone_gives_no_maximum_power_back() {
    let mut w = world();
    let m = monument(&mut w, 8, 0x301, Cell::new(20, 20), 2, 3);
    w.rts.power.insert(2, (5000, 8000));
    fighter(&mut w, 9, Cell::new(14, 20), PLAYER);
    assert!(w.order_attack_monument(9, m));
    assert!(step_until(&mut w, 400, |w| w
        .rts
        .monuments
        .get(&m)
        .is_some_and(|s| s.owner == 0)));
    assert_eq!(w.rts.power.get(&2).copied(), Some((5000, 8000)));
    // A bindstone's claim would have added a bind point; the loss keeps the former holder's
    // list (CAMPAIGN-01-15) - nothing to assert here beyond the slot itself.
    let slot = w.rts.monuments.get(&m).unwrap();
    assert_eq!(slot.power, 0);
    assert_eq!(slot.power_max, 60);
}

/// RTS-01-122: the script arm. A script's `AttackTarget` with `FriendlyFire = TRUE` passes the
/// attack-anything byte, so a stone the attacker's own side holds accepts the order - the one
/// engine path onto a friendly stone (`0x006F85B2`'s kind-3 arm skips `0x0069B5E0`).
#[test]
fn a_friendly_fire_attack_order_takes_an_own_monument_and_drains_it() {
    let mut w = world();
    let m = monument(&mut w, 7, 0x303, Cell::new(20, 20), PLAYER, 9);
    fighter(&mut w, 9, Cell::new(14, 20), PLAYER);
    // The plain order is refused: the stone is the fighter's own side (0x0069B5E0).
    assert!(!w.order_attack_monument(9, m));
    assert!(w.figure(9).unwrap().next_job.id != JobId::WALK_TO_ATTACK_MONUMENT);
    // With the attack-anything byte it is taken, and the blows land (job 8 -> job 40).
    assert!(w.order_attack_monument_checked(9, m, true));
    assert_eq!(
        w.figure(9).unwrap().next_job.id,
        JobId::WALK_TO_ATTACK_MONUMENT
    );
    let empty = |w: &World| w.rts.monuments.get(&m).is_some_and(|s| s.power == 0);
    assert!(
        step_until(&mut w, 400, empty),
        "a friendly stone's power is drained (0x006B7D70 has no owner test)"
    );
    // A stone of another player's side needs no byte, as before.
    let theirs = monument(&mut w, 8, 0x303, Cell::new(30, 30), 2, 9);
    fighter(&mut w, 10, Cell::new(24, 30), PLAYER);
    assert!(w.order_attack_monument(10, theirs));
}

#[test]
fn a_destroyed_monument_loses_its_production() {
    let mut w = world();
    let m = monument(&mut w, 7, 0x303, Cell::new(20, 20), 2, 3);
    assert!(w.queue_production(2, m, ProductionItem::Worker).is_ok());
    assert!(w.rts.monuments.get(&m).is_some_and(|s| !s.queue.is_empty()));
    fighter(&mut w, 9, Cell::new(14, 20), PLAYER);
    assert!(w.order_attack_monument(9, m));
    assert!(step_until(&mut w, 400, |w| w
        .rts
        .monuments
        .get(&m)
        .is_some_and(|s| s.owner == 0)));
    assert!(w.rts.monuments.get(&m).unwrap().queue.is_empty());
    assert_eq!(w.rts.monuments.get(&m).unwrap().progress, 0);
}

/// A destroyed stone's power pair: the blows leave the current at 0 and the maximum as it was, and
/// nothing raises it back by granting the slot. A later claim writes only the maximum (0x00755740's
/// intact-slot case, RTS-01-04), so the reclaimed stone heals from 0 at 2 % a step.
#[test]
fn a_claim_after_destruction_starts_at_zero_power() {
    let mut w = world();
    let m = monument(&mut w, 7, 0x303, Cell::new(20, 20), 2, 3);
    fighter(&mut w, 9, Cell::new(14, 20), PLAYER);
    assert!(w.order_attack_monument(9, m));
    assert!(step_until(&mut w, 400, |w| w
        .rts
        .monuments
        .get(&m)
        .is_some_and(|s| s.owner == 0)));
    // Give the stone to the player without the claim's validator: the power pair is unchanged.
    w.grant_monument(PLAYER, m).unwrap();
    let slot = w.rts.monuments.get(&m).unwrap();
    assert_eq!(slot.owner, PLAYER);
    assert_eq!(slot.power, 0, "a grant does not raise the current power");
    assert_eq!(slot.power_max, 60);
}

/// RTS-01-66: each blow raises the engine's per-blow event, the drained stone is nobody's and
/// production there is refused with the owner gone; the stone itself stays.
#[test]
fn blows_raise_the_hit_event_and_a_lost_stone_takes_no_production() {
    let mut w = world();
    let m = monument(&mut w, 7, 0x303, Cell::new(20, 20), 2, 9);
    fighter(&mut w, 9, Cell::new(14, 20), PLAYER);
    assert!(w.order_attack_monument(9, m));
    let empty = |w: &World| w.rts.monuments.get(&m).is_some_and(|s| s.power == 0);
    assert!(step_until(&mut w, 400, empty));
    let hits: Vec<u16> = w
        .rts
        .events
        .iter()
        .filter_map(|e| match e {
            sf_game::rts::RtsEvent::MonumentHit { object, power, .. } if *object == m => {
                Some(*power)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        hits,
        vec![6, 3, 0],
        "one event per blow, with the power left"
    );
    assert!(w
        .rts
        .events
        .iter()
        .any(|e| matches!(e, sf_game::rts::RtsEvent::MonumentLost { player: 2, .. })));
    let slot = w
        .rts
        .monuments
        .get(&m)
        .expect("the stone is never destroyed");
    assert_eq!(slot.owner, 0);
    assert!(w.queue_production(2, m, ProductionItem::Worker).is_err());
}

/// melee44 (COMBAT-01-R37-melee44-2): the walk to a stone ends on the slot cell it took (0x006DEB30
/// walks to the slot; the arrival switch 0x007693A0 is job 8 -> 40), not a cell short of it: the
/// blows start with the attacker standing exactly on its slot, whatever its weapon band.
#[test]
fn the_blows_on_a_stone_start_on_the_slot_cell() {
    let mut w = world();
    let m = monument(&mut w, 7, 0x303, Cell::new(20, 20), 2, 600);
    for (k, from) in [Cell::new(10, 20), Cell::new(20, 10), Cell::new(30, 22)]
        .into_iter()
        .enumerate()
    {
        let idx = 9 + k as u16;
        fighter(&mut w, idx, from, PLAYER);
        assert!(w.order_attack_monument(idx, m));
    }
    let slots: Vec<Cell> = (9..12u16)
        .map(|i| {
            let n = w.figure(i).unwrap().next_job;
            Cell::new(n.walk_to.0, n.walk_to.1)
        })
        .collect();
    for (k, slot) in slots.iter().enumerate() {
        let idx = 9 + k as u16;
        assert!(step_until(&mut w, 600, |w| w.figure(idx).is_some_and(
            |f| { f.job.id == JobId::HIT_TARGET && f.job.target.kind == 3 }
        )));
        assert_eq!(w.figure(idx).unwrap().cell, *slot, "attacker {idx}");
    }
}

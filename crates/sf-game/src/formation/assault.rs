// SPDX-License-Identifier: GPL-3.0-or-later
//! Two conveniences on the formation object (ours, FORMATION-01-10 and -11): dissolving a
//! formation by a command of its own, and the option "Formations fight on the way".
//!
//! The original has neither: it has no command that dissolves a formation (FORMATION-01-03), and a
//! formation that walks does not fight (FORMATION-01-07, 0x0075AECF). With the option off nothing
//! here runs and a world is bit for bit the one without it.

use crate::battle::AttackKind;
use crate::figure::{figure_flags, Cell};
use crate::job::{job_flags, JobId};
use crate::orders::{Order, OrderMode};
use crate::path::heuristic;
use crate::world::World;

/// Ticks a fighting march may go without any member's blow before the fight is called off.
pub const STALL_LIMIT: u16 = 150;
/// Ticks after a call-off in which the march goes on and no member picks a fight.
pub const DEAF_TICKS: u16 = 150;
/// How far (the octagonal estimate) a member may be from its slot when the leader walks on after a
/// fight.
const REGROUP: u32 = 3;

/// A formation that walks an attack-move (ours, FORMATION-01-11). Its presence in
/// [`World::formation_assaults`] is the march; the counters only bound the leader's waiting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Assault {
    /// Ticks of fighting without a blow, decaying while nobody fights.
    pub stall: u16,
    /// Ticks still to walk without picking a fight.
    pub deaf: u16,
    /// Ticks the leader has waited for the members to come back to their slots.
    pub regroup: u16,
    /// A fight was fought since the members last stood together.
    pub fought: bool,
}

/// The jobs in which a member is busy with a fight: the walk or aim after an enemy, the blow, the
/// shot, the cast and the stagger of a hit taken.
fn fight_job(job: JobId) -> bool {
    matches!(
        job.0,
        7 | 39 | 40 | 43 | 71 | 74 | 81 | 103 | 111 | 125 | 138
    )
}

/// The fight jobs in which the member is in reach of its target (no walk after it).
fn striking_job(job: JobId) -> bool {
    matches!(job.0, 7 | 40 | 43 | 71 | 74 | 81 | 103 | 138)
}

impl World {
    /// Dissolve every formation a figure of `group` belongs to (ours, FORMATION-01-10; the
    /// release is the engine's DissolveFormation, 0x0070CE65). The members stay where they
    /// stand: one on the formation's own walk to its slot is stopped, one that fights goes on.
    /// Hold position and follower role are untouched. Returns whether anything was dissolved.
    pub fn dissolve_formation(&mut self, group: &[u16]) -> bool {
        let ids: std::collections::BTreeSet<u16> = group
            .iter()
            .filter_map(|&i| self.figure(i).map(|f| f.formation))
            .filter(|&id| id != 0 && self.formations.get(id).is_some())
            .collect();
        for &id in &ids {
            let members: Vec<u16> = self
                .formations
                .get(id)
                .map(|f| f.members.keys().copied().collect())
                .unwrap_or_default();
            // The last two leave together (RemoveFigure), so the list is taken first.
            for &member in &members {
                self.leave_formation(member);
            }
            self.formation_assaults.remove(&id);
            for member in members {
                let walking = self.figure(member).is_some_and(|f| {
                    f.job.id == JobId::GOTO
                        && f.next_job.flags & job_flags::MANUAL_JOB_CHANGE == 0
                        && f.manual.is_none()
                });
                if walking {
                    self.order_stop(member);
                }
            }
        }
        !ids.is_empty()
    }

    /// Whether a formation's attack-move makes it fight on the way (ours, FORMATION-01-11).
    pub fn formation_fight(&self) -> bool {
        self.formation_fight
    }

    /// Switch "Formations fight on the way" (a setting and world state, FORMATION-01-11). Off
    /// ends every march that fights: the formations walk on as the engine's do.
    pub fn set_formation_fight(&mut self, on: bool) {
        self.formation_fight = on;
        if !on {
            self.formation_assaults.clear();
        }
    }

    /// The attack-move of a group (command tool, Ctrl + right click). With the option on and the
    /// group one whole formation in the target's region, the formation walks there as such and
    /// fights on the way; otherwise every figure gets its own attack-move, which takes it out of
    /// its formation.
    pub fn order_group_attack_move(&mut self, group: &[u16], to: Cell) {
        if self.formation_fight {
            if let Some(id) = self.group_formation(group) {
                let walks = self
                    .formation(id)
                    .is_some_and(|f| !f.has_flag(super::flag::TEMPORARY));
                if walks
                    && self
                        .formation_leader(id)
                        .is_some_and(|l| self.grid.sector(l) == self.grid.sector(to))
                {
                    self.formation_walk(id, to, 1);
                    self.formation_assaults.insert(id, Assault::default());
                    return;
                }
            }
        }
        for &figure in group {
            self.issue(figure, Order::AttackMove { to }, OrderMode::Now);
        }
    }

    /// A member's turn on a fighting march, before the slot is looked at: whether it is busy
    /// fighting (then it is not steered). A member that is not busy takes on the best enemy it
    /// sees, as a figure on an attack-move does (`route_turn`); a blade does not go for an enemy
    /// in another walk region, which it could never reach.
    pub(crate) fn formation_assault_turn(&mut self, fig: u16) -> bool {
        let Some(me) = self.figure(fig) else {
            return false;
        };
        let Some(assault) = self.formation_assaults.get(&me.formation) else {
            return false;
        };
        if assault.deaf > 0 {
            return false;
        }
        if fight_job(me.job.id) {
            return true;
        }
        if me.hold || me.manual.is_some() || me.next_job.flags & job_flags::MANUAL_JOB_CHANGE != 0 {
            return false;
        }
        let cell = me.cell;
        let Some((target, kind)) = self.battle_pick_action(fig) else {
            return false;
        };
        let reachable = kind != AttackKind::Melee
            || self
                .figure(target)
                .is_some_and(|t| self.grid.sector(t.cell) == self.grid.sector(cell));
        reachable && self.engage_in_sight(fig)
    }

    /// Whether a figure on a fighting march may run its battle check although the formation has
    /// not arrived (0x0075AECF's guard, ours for FORMATION-01-11): only to go on with a fight.
    pub(crate) fn formation_may_fight(&self, formation: u16, job: JobId) -> bool {
        fight_job(job)
            && self
                .formation_assaults
                .get(&formation)
                .is_some_and(|a| a.deaf == 0)
    }

    /// The trigger's question for a fighting march, once a tick: does the leader wait this tick?
    /// It waits while a member fights and, after a fight, while a member is far from its slot;
    /// both waits are bounded, so an enemy or a slot that cannot be reached never hangs it.
    pub(crate) fn formation_assault_waits(&mut self, id: u16) -> bool {
        let Some(mut a) = self.formation_assaults.get(&id).copied() else {
            return false;
        };
        let Some(form) = self.formations.get(id) else {
            self.formation_assaults.remove(&id);
            return false;
        };
        let members: Vec<u16> = form.members.keys().copied().collect();
        let arrived = form.arrived();
        let far = members.iter().any(|&m| {
            self.figure(m)
                .zip(form.slot_cell(m))
                .is_some_and(|(f, slot)| heuristic(f.cell, slot) > REGROUP)
        });
        if a.deaf > 0 {
            a.deaf -= 1;
            self.formation_assaults.insert(id, a);
            if arrived {
                self.formation_assaults.remove(&id);
            }
            return false;
        }
        let busy: Vec<u16> = members
            .iter()
            .copied()
            .filter(|&m| self.figure(m).is_some_and(|f| fight_job(f.job.id)))
            .collect();
        if !busy.is_empty() {
            let striking = busy
                .iter()
                .any(|&m| self.figure(m).is_some_and(|f| striking_job(f.job.id)));
            a.fought = true;
            a.regroup = 0;
            a.stall = if striking {
                0
            } else {
                a.stall.saturating_add(1)
            };
            if a.stall >= STALL_LIMIT {
                for m in busy {
                    self.call_off_member(m);
                }
                a.stall = 0;
                a.deaf = DEAF_TICKS;
                a.fought = false;
                self.formation_assaults.insert(id, a);
                return false;
            }
            self.formation_assaults.insert(id, a);
            return true;
        }
        a.stall = a.stall.saturating_sub(1);
        let mut wait = false;
        if a.fought {
            if far && a.regroup < STALL_LIMIT {
                a.regroup += 1;
                wait = true;
            } else {
                a.fought = false;
                a.regroup = 0;
            }
        }
        if arrived && !wait {
            self.formation_assaults.remove(&id);
        } else {
            self.formation_assaults.insert(id, a);
        }
        wait
    }

    /// Stop a member's fight without taking it out of its formation.
    fn call_off_member(&mut self, fig: u16) {
        if let Some(f) = self.figure_mut(fig) {
            f.manual = None;
            f.flags &= !(figure_flags::GOT_AGGRO | figure_flags::RETREATING);
        }
        self.enter_idle(fig);
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::battle::{BattleRules, RaceBattle};
    use crate::figure::Figure;
    use crate::formation::kind;
    use crate::job::JobTable;
    use crate::map::{cell_flags, MapGrid};
    use crate::savegame::FormationTable;
    use crate::stats::AttributeId;
    use crate::world::GridPlanner;

    const PLAYER: u8 = 1;
    const BEAST: u8 = 2;

    fn world() -> World {
        let row = |faction| RaceBattle {
            faction,
            vis_day: 20,
            vis_night: 8,
            hear_range: 3,
            aggro_range: 50,
            blunt: 100,
            slash: 100,
            ..RaceBattle::default()
        };
        let jobs = JobTable::from_millis(&[
            (JobId::WARRIOR_NOTHING, 500),
            (JobId::GOTO, 790),
            (JobId::HIT_TARGET, 1300),
            (JobId::HUNT_TARGET, 790),
        ]);
        let mut w = World::new(MapGrid::flat(96), jobs);
        w.set_battle_rules(BattleRules::from_rows(
            &[(PLAYER, row(1)), (BEAST, row(2)), (0, row(1))],
            &[
                ((1, 2), -100),
                ((2, 1), -100),
                ((1, 1), 100),
                ((2, 2), 100),
                ((0, 2), -100),
                ((2, 0), -100),
            ],
        ));
        w
    }

    fn soldier(owner: u16, race: u8, x: u16, y: u16, life: u16) -> Figure {
        let mut f = Figure {
            owner,
            race,
            unit_id: 1,
            cell: Cell::new(x, y),
            ..Figure::default()
        };
        f.stats.get_mut(AttributeId::WalkSpeed).base = 100;
        f.stats.life.base = life;
        for a in [
            AttributeId::Stamina,
            AttributeId::Strength,
            AttributeId::Dexterity,
            AttributeId::Agility,
        ] {
            f.stats.get_mut(a).base = 50;
        }
        f.level = 5;
        f.melee.min_range = 1;
        f.melee.max_range = 1;
        f.melee.min_damage = 8;
        f.melee.max_damage = 12;
        f.melee.speed = 100;
        f.job.id = JobId::WARRIOR_NOTHING;
        f.job.task = 11;
        f.job.flags = job_flags::CHECK_BATTLE;
        f.countdown = 3;
        f
    }

    /// Four soldiers at x 20..23 as a loose formation, ordered nowhere yet.
    fn squad(fight: bool) -> (World, Vec<u16>) {
        let mut w = world();
        w.set_formation_fight(fight);
        for i in 1..=4u16 {
            w.insert(i, soldier(1, PLAYER, 19 + i, 20, 400));
        }
        let group = vec![1, 2, 3, 4];
        assert!(w.toggle_formation(&group, kind::LOOSE));
        run(&mut w, 5);
        (w, group)
    }

    fn run(w: &mut World, ticks: u32) {
        for _ in 0..ticks {
            w.step(&mut GridPlanner);
        }
    }

    fn leader(w: &World) -> (u16, u16) {
        w.formations.iter().next().unwrap().leader
    }

    fn alive(w: &World, i: u16) -> bool {
        w.figure(i)
            .is_some_and(|f| !f.is_free() && !f.has_flag(figure_flags::DEAD))
    }

    fn arrived_at(w: &World, to: Cell) -> bool {
        w.formations
            .iter()
            .next()
            .is_some_and(|f| f.arrived() && f.leader == (to.x, to.y))
    }

    #[test]
    fn dissolving_a_walking_formation_leaves_the_figures_standing_where_they_are() {
        let (mut w, group) = squad(false);
        w.order_group_walk(&group, Cell::new(60, 20), true);
        run(&mut w, 40);
        assert!(w.dissolve_formation(&group));
        assert!(w.formations.is_empty());
        assert!(group.iter().all(|&i| w.figure(i).unwrap().formation == 0));
        assert!(FormationTable::of(&w).is_empty(), "nothing left to save");
        run(&mut w, 30);
        let there: Vec<Cell> = group.iter().map(|&i| w.figure(i).unwrap().cell).collect();
        run(&mut w, 100);
        let after: Vec<Cell> = group.iter().map(|&i| w.figure(i).unwrap().cell).collect();
        assert_eq!(there, after);
        assert!(
            there.iter().all(|c| c.x < 50),
            "nobody went on to the target"
        );
        assert!(!w.dissolve_formation(&group), "nothing to dissolve now");
    }

    #[test]
    fn dissolving_does_not_stop_a_fight_and_takes_the_last_two_together() {
        let (mut w, _) = squad(false);
        w.insert(9, soldier(0, BEAST, 20, 21, 400));
        let id = w.figure(1).unwrap().formation;
        w.leave_formation(3);
        w.leave_formation(4);
        w.begin_auto_attack(1, 9);
        assert_eq!(w.formation(id).unwrap().members.len(), 2);
        // One of the two selected: the whole formation goes.
        assert!(w.dissolve_formation(&[1]));
        assert!(w.formations.is_empty());
        assert_eq!(w.figure(2).unwrap().formation, 0);
        assert_eq!(w.figure(1).unwrap().job.id, JobId::HIT_TARGET);
        assert_eq!(w.figure(1).unwrap().job.target.index, 9);
    }

    #[test]
    fn a_fighting_march_meets_wins_reforms_and_arrives() {
        let (mut w, group) = squad(true);
        w.insert(9, soldier(0, BEAST, 36, 22, 40));
        let to = Cell::new(56, 20);
        w.order_group_attack_move(&group, to);
        assert!(group.iter().all(|&i| w.figure(i).unwrap().formation != 0));
        let mut fought = false;
        for _ in 0..1500 {
            run(&mut w, 1);
            fought |= group
                .iter()
                .any(|&i| w.figure(i).unwrap().job.id == JobId::HIT_TARGET);
        }
        assert!(fought, "a member took the enemy on");
        assert!(!alive(&w, 9), "and won");
        assert!(arrived_at(&w, to), "{:?}", w.formations.iter().next());
        assert!(w.formation_assaults.is_empty(), "the march is over");
        let f = w.formations.iter().next().unwrap();
        assert_eq!(f.members.len(), 4, "nobody is lost");
        for &i in &group {
            assert_eq!(w.figure(i).map(|f| f.cell), f.slot_cell(i), "member {i}");
        }
    }

    #[test]
    fn the_leader_waits_while_a_member_fights() {
        let (mut w, group) = squad(true);
        w.insert(9, soldier(0, BEAST, 27, 21, 20000));
        w.order_group_attack_move(&group, Cell::new(60, 20));
        run(&mut w, 100);
        let at = leader(&w);
        assert!(group
            .iter()
            .any(|&i| fight_job(w.figure(i).unwrap().job.id)));
        run(&mut w, 100);
        assert_eq!(leader(&w), at);
    }

    #[test]
    fn an_enemy_that_cannot_be_reached_does_not_hang_the_march() {
        let (mut w, group) = squad(true);
        // A beast walled in on all sides, beside the way.
        w.insert(9, soldier(0, BEAST, 32, 26, 400));
        for x in 30..=34 {
            for y in 24..=28 {
                if x == 30 || x == 34 || y == 24 || y == 28 {
                    w.grid.or_flags(Cell::new(x, y), cell_flags::BLOCKED);
                }
            }
        }
        w.grid.recompute_path_bits();
        let to = Cell::new(56, 20);
        w.order_group_attack_move(&group, to);
        run(&mut w, 2500);
        assert!(arrived_at(&w, to), "{:?}", w.formations.iter().next());
        assert!(alive(&w, 9));
    }

    #[test]
    fn a_member_that_dies_on_the_way_leaves_and_the_rest_go_on() {
        let (mut w, group) = squad(true);
        let to = Cell::new(56, 20);
        w.order_group_attack_move(&group, to);
        run(&mut w, 60);
        w.figure_mut(2).unwrap().flags |= figure_flags::DEAD;
        run(&mut w, 1500);
        assert!(arrived_at(&w, to));
        assert_eq!(w.formations.iter().next().unwrap().members.len(), 3);
    }

    #[test]
    fn a_plain_walk_does_not_fight_and_ends_a_fighting_march() {
        let (mut w, group) = squad(true);
        w.order_group_attack_move(&group, Cell::new(56, 20));
        assert!(!w.formation_assaults.is_empty());
        w.order_group_walk(&group, Cell::new(56, 20), true);
        assert!(w.formation_assaults.is_empty());
        w.insert(9, soldier(0, BEAST, 36, 21, 400));
        for _ in 0..600 {
            run(&mut w, 1);
            if !w.formations.iter().next().unwrap().arrived() {
                assert!(group
                    .iter()
                    .all(|&i| w.figure(i).unwrap().job.id != JobId::HIT_TARGET));
            }
        }
    }

    #[test]
    fn with_the_option_off_an_attack_move_breaks_the_formation_as_before() {
        let (mut w, group) = squad(false);
        w.order_group_attack_move(&group, Cell::new(56, 20));
        assert!(w.formations.is_empty());
        assert!(w.formation_assaults.is_empty());
        assert!(group.iter().all(|&i| w.figure(i).unwrap().route.is_some()));
    }

    #[test]
    fn switching_the_option_off_ends_the_fighting_march() {
        let (mut w, group) = squad(true);
        w.order_group_attack_move(&group, Cell::new(56, 20));
        w.set_formation_fight(false);
        assert!(w.formation_assaults.is_empty());
        assert!(group.iter().all(|&i| w.figure(i).unwrap().formation != 0));
    }
}

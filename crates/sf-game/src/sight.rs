// SPDX-License-Identifier: GPL-3.0-or-later
//! The sight pass: how a monster notices an enemy before anyone has hit it (FIG-JOB-T5).
//!
//! Once per tick, before the figure-job loop (CORE-01-06 stage 3), the battle AI visits every
//! sixteenth figure: the ones whose index is the tick modulo 16, so each figure comes round once
//! every 16 ticks. For each of them, in index order:
//!
//! 1. Its hate table cools down ([`cool_hate`]).
//! 2. It looks around: every hostile, attackable figure within its vision range (the race's day
//!    and night rows blended by the daylight) that it can perceive is weighed by distance `d`
//!    (the engine's step distance). Within the race's *aggression range* (a percentage of the
//!    vision range) the enemy is engaged at once: aggro 12,000 and hate 100, which is what the
//!    battle check acts on. Farther out the aggro only grows, by `(d - near) * 2000 / (vis - near)
//!    + 500` per visit, and a monster does not start a fight on aggro alone.
//!
//! A player's figure is only flagged AGGROED by what it sees; it never builds aggro from sight.
//!
//! With the strategy AI on, the pass also raises the clan alarm (AI-01-16): clan mates within
//! hearing pass an alarm on, a looker whose clan names an enemy clan is alarmed by a figure of
//! that clan, every hostile pair marks the seen figure in its per-figure seen-by-clan mask, and
//! the looker's action-target byte is cleared.
//!
//! Beyond the hearing range a figure is perceived only in the line of sight (AI-01-21,
//! [`crate::ai::SightField`]). A figure with the strategy AI's bit 0x40 (a scout or a lookout)
//! builds no aggro from sight. Left out (named in the spec): the event 0x18 broadcast of the
//! alarm, whose receiver is unread, and the clan mask's own readers, of which the engine has none.

use crate::combat::{add_aggro, cool_hate, set_aggro};
use crate::figure::{figure_flags, Figure};
use crate::path::heuristic;
use crate::world::World;
use std::collections::BTreeSet;

/// The pass visits figures whose index equals the tick modulo `sim.sight_stride` (a rule: the
/// world's [`crate::rules::Rules`]).
/// Figure flag: not a target for anything (bit 17).
const NOT_TARGETABLE: u32 = crate::figure::figure_flags::TOWER;
/// Figure flags that keep a figure out of the pass (0x007635D3: bits 19 and 28).
const SIGHT_EXCLUDED: u32 = 0x0008_0000 | figure_flags::VIP;
/// A looker with this flag ignores the player's figures (bit 24).
const IGNORES_PLAYERS: u32 = 0x0100_0000;

fn alive(f: &Figure) -> bool {
    !f.is_free() && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
}

/// One figure's look around, before it is applied (`World::look`): the ranges it looked with,
/// the enemies it perceived with their step distances, its friends, and the player's figures a
/// scout reports. The default is the answer of a figure that does not look.
#[derive(Clone, Debug, Default, PartialEq)]
struct Look {
    vis: u32,
    near: u32,
    hear: u32,
    calm: bool,
    tower: bool,
    seen: Vec<(u16, u32)>,
    friends: Vec<u16>,
    reports: Vec<u16>,
}

impl World {
    /// The daylight the battle AI reads now (0 = night, 256 = full day).
    pub fn daylight(&self) -> u16 {
        crate::daytime::daylight(self.tick, None)
    }

    /// One tick of the sight pass (CGdAiBattleDevelopement slot 1, 0x007635D3). Does nothing
    /// without battle rules.
    pub fn sight_pass(&mut self) {
        if self.battle.is_none() {
            return;
        }
        let rules = self.rules;
        let phase = (self.tick % rules.sight_stride) as u16;
        let lookers: Vec<u16> = self
            .figures()
            .map(|(i, _)| i)
            .filter(|i| i % rules.sight_stride as u16 == phase)
            .collect();
        for &index in &lookers {
            if let Some(f) = self.figure_mut(index) {
                if alive(f) {
                    cool_hate(f, &rules);
                }
            }
        }
        let light = self.daylight();
        // The figures the lookers look past (Invisibility line 0x56 / Feign Death 0x5D) are the
        // same for every looker, and nothing in a look changes the spell table: read them once
        // per pass instead of once per (looker, figure) pair (ours, perf3-r40; the pass's
        // `hidden_from_enemies` was the whole of its cost for a dense fight).
        let hidden: BTreeSet<u16> = self
            .figures()
            .filter(|(i, _)| self.hidden_from_enemies(*i))
            .map(|(i, _)| i)
            .collect();
        // One figure index for the whole pass (audit P2): no cell moves between looks
        // (the looks are pure reads; `cool_hate` above touches only hate tables), so a
        // looker enumerates only its vision box instead of the whole figure table. The
        // box ids come back in index order, as the sweep visited them.
        let figindex = crate::figure_index::FigureIndex::build(self);
        // The looks themselves are pure reads (no RNG, no writes) that end in a small answer
        // per looker; they are shared out among the cores and applied here in index order
        // (ours, simcore-r46; `crate::parallel`). The answers are those of looking one after
        // another: a look reads only the world and `hidden`.
        // The answers come back in the figures' index order; the pass's lookers are a subset of
        // them (their slots are the world's own keys), so a looker's answer is found by bisection
        // and its `None` (a figure that does not look) is the default one.
        let looks: Vec<Option<Look>> = if std::env::var_os("OPENFORCE_SIGHT_SERIAL").is_some() {
            self.figures()
                .map(|(i, f)| {
                    if lookers.binary_search(&i).is_ok() {
                        self.look(
                            i,
                            f,
                            light,
                            &hidden,
                            crate::figure_index::CandidateSource::Indexed(&figindex),
                        )
                    } else {
                        None
                    }
                })
                .collect()
        } else {
            crate::parallel::map_figures(
                self,
                |slot| lookers.binary_search(&slot).is_ok(),
                |slot, me| {
                    self.look(
                        slot,
                        me,
                        light,
                        &hidden,
                        crate::figure_index::CandidateSource::Indexed(&figindex),
                    )
                },
            )
        };
        // The answers are the lookers' own, in the lookers' order (the serial form above keeps
        // every figure's slot with a `None` for the others; the parallel form returns only the
        // lookers').
        let serial = looks.len() == self.figures().count();
        let slots: Vec<u16> = if serial {
            self.figures().map(|(i, _)| i).collect()
        } else {
            lookers.clone()
        };
        for (at, index) in lookers.into_iter().enumerate() {
            let found = if serial {
                slots
                    .binary_search(&index)
                    .ok()
                    .and_then(|at| looks.get(at))
                    .and_then(Option::clone)
                    .unwrap_or_default()
            } else {
                looks.get(at).and_then(Option::clone).unwrap_or_default()
            };
            self.apply_look(index, found);
        }
    }

    /// What one figure's look around found (step 2 of the pass): the enemies it perceived with
    /// their step distances, the friends it perceived, and the player's figures a scout reports.
    /// `None` when the figure does not look at all. Pure: no RNG draw, no write.
    fn look(
        &self,
        index: u16,
        me: &Figure,
        light: u16,
        hidden: &BTreeSet<u16>,
        source: crate::figure_index::CandidateSource<'_>,
    ) -> Option<Look> {
        let rules = self.battle.as_ref()?;
        if !alive(me) || me.flags & SIGHT_EXCLUDED != 0 {
            return None;
        }
        let tower = me.flags & NOT_TARGETABLE != 0;
        let row = rules.race(me.race).unwrap_or_default();
        let (vis, near) = if tower {
            (u32::from(me.range_max), u32::from(me.range_max))
        } else {
            let vis = u32::from(rules.vis_range(me.race, light));
            (vis, u32::from(row.aggro_range) * vis / 100)
        };
        if vis == 0 {
            return None;
        }
        let hear = u32::from(row.hear_range);
        let mine = me.cell;
        let ignores_players = me.has_flag(IGNORES_PLAYERS);
        let calm = me.ai_flags & crate::ai::ai_flags::SCOUT != 0;
        let scout = calm || me.activity == 4;
        // The vision range culls first, before the invisibility test: a figure out of sight is
        // not weighed at all, so `hidden_from_enemies` (a spell-table lookup) runs only for the
        // few figures in range instead of for every figure on the map (ours, perf3-r40). The
        // predicate is unchanged, only its order.
        // Only the vision box can hold a figure within `vis` (the engine distance is at
        // least the Chebyshev distance), in the sweep's index order (audit P2); the
        // predicates below are the sweep's, in the sweep's order.
        let mut cand: Vec<u16> = Vec::new();
        source.gather(self, mine, vis, &mut cand);
        // The engine's look enumerates its vision box with the area iterator (0x007183F0 /
        // 0x007195D0 / 0x00718F50): 8x8-cell blocks, block row outermost and block column
        // inside, a block's figures in its list's order (SPELL-01-40). The sim keeps no bucket
        // lists, so the figure id stands in for that last tie. The lists the look stores
        // (friends, seen) therefore stand in the engine's last-look order, which the battle
        // check walks (0x0075E6C3, 0x0075C5C1's head; FIG-JOB-59).
        cand.sort_by_key(|&other| {
            self.figure(other).map_or((u16::MAX, u16::MAX, other), |f| {
                (f.cell.y >> 3, f.cell.x >> 3, other)
            })
        });
        let others: Vec<(u16, u32)> = cand
            .iter()
            .filter_map(|&other| {
                let t = self.figure(other)?;
                (other != index
                    && alive(t)
                    && t.flags & NOT_TARGETABLE == 0
                    && !(ignores_players && t.owner != 0))
                    .then_some((other, heuristic(mine, t.cell)))
            })
            .filter(|(_, d)| *d <= vis)
            // Invisible and feigning figures are not seen (0x0075AECF: 0x56, 0x5D).
            .filter(|(other, _)| !hidden.contains(other))
            .collect();
        let mut field: Option<crate::ai::SightField> = None;
        let mut seen: Vec<(u16, u32)> = Vec::new();
        let mut friends: Vec<u16> = Vec::new();
        for (other, d) in others {
            let Some(t) = self.figure(other) else {
                continue;
            };
            let hostile = self.enemies(me, t);
            let friendly = !hostile && self.friends(me, t);
            // A hero takes the figures of its own owner for friends (0x007635D3, 0x005BE500).
            let same_side = !hostile
                && !friendly
                && me.job.task == crate::heroes::KIND_HERO
                && me.owner == t.owner;
            if (hostile && t.flags & figure_flags::VIP != 0) || !(hostile || friendly || same_side)
            {
                continue;
            }
            let heard = tower || d <= hear;
            let perceived = heard || {
                let cell = t.cell;
                if field.is_none() {
                    field = self.figure_sight_field(index, vis.min(u32::from(u16::MAX)) as u16);
                }
                field.as_ref().is_some_and(|f| f.sees(cell))
            };
            if !perceived {
                continue;
            }
            if hostile {
                seen.push((other, d));
            } else {
                friends.push(other);
            }
        }
        let reports = if scout {
            seen.iter()
                .filter(|(other, _)| self.figure(*other).is_some_and(|t| t.owner != 0))
                .map(|(other, _)| *other)
                .collect()
        } else {
            Vec::new()
        };
        Some(Look {
            vis,
            near,
            hear,
            calm,
            tower,
            seen,
            friends,
            reports,
        })
    }

    /// Apply one look's answer, in the pass's index order: the lists, the clan alarm, the aggro.
    fn apply_look(&mut self, index: u16, look: Look) {
        // The rules the aggro write reads (round 47).
        let rules = self.rules;
        // The lists are made anew on every look (0x007635D3 clears both before its checks).
        self.ai.sight.clear(index);
        let Some(me) = self.figure(index) else {
            return;
        };
        let noting = me.owner != 0 && !look.tower;
        if self.ai.enabled {
            let ids: Vec<u16> = look.seen.iter().map(|(o, _)| *o).collect();
            self.sight_alarm(index, look.vis, look.hear, &ids);
        }
        self.ai.sight.set_friends(index, look.friends);
        if !look.reports.is_empty() {
            self.ai.sight.set_scout_seen(index, look.reports);
        }
        let seen = look.seen;
        if seen.is_empty() || (look.calm && !noting) {
            return;
        }
        self.ai
            .sight
            .set_seen(index, seen.iter().map(|(o, _)| *o).collect());
        let Some(me) = self.figure_mut(index) else {
            return;
        };
        if noting {
            // A player's figure only takes note (0x00700590 with 4).
            me.flags |= figure_flags::AGGROED;
            return;
        }
        let (vis, near) = (look.vis, look.near);
        for (enemy, d) in seen {
            if d > near {
                let gain = (d - near) * 2000 / (vis - near) + 500;
                add_aggro(me, index, enemy, u16::try_from(gain).unwrap_or(u16::MAX));
            } else {
                set_aggro(me, index, enemy, rules.provoked_aggro, &rules);
            }
        }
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
    use crate::figure::Cell;
    use crate::job::{job_flags, JobId, JobTable};
    use crate::map::MapGrid;

    const PLAYER: u8 = 1;
    const BEAST: u8 = 2;

    fn rules() -> BattleRules {
        let row = |faction| RaceBattle {
            faction,
            vis_day: 12,
            vis_night: 12,
            hear_range: 3,
            aggro_range: 60,
            ..RaceBattle::default()
        };
        BattleRules::from_rows(
            &[(PLAYER, row(1)), (BEAST, row(2))],
            &[((1, 2), -100), ((2, 1), -100), ((1, 1), 100), ((2, 2), 100)],
        )
    }

    fn figure(owner: u16, race: u8, x: u16, y: u16) -> Figure {
        let mut f = Figure {
            owner,
            race,
            cell: Cell::new(x, y),
            ..Figure::default()
        };
        f.stats.life.base = 100;
        f.job.id = JobId::WARRIOR_NOTHING;
        f.job.flags = job_flags::CHECK_BATTLE;
        f
    }

    fn world() -> World {
        let jobs = JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500)]);
        let mut w = World::new(MapGrid::flat(64), jobs);
        w.set_battle_rules(rules());
        w
    }

    #[test]
    fn a_monster_builds_aggro_for_an_enemy_in_view_and_engages_it_up_close() {
        let mut w = world();
        // Vision 12, aggression range 60 % = 7 cells.
        w.insert(16, figure(0, BEAST, 20, 20));
        w.insert(3, figure(1, PLAYER, 28, 20));
        w.tick = 32;
        w.sight_pass();
        let e = w.figure(16).unwrap().hate[0];
        assert_eq!(
            (e.figure, e.aggro, e.hate),
            (3, 900, 0),
            "(8 - 7) * 2000 / 5 + 500"
        );
        // 16 ticks later it has cooled by 5 % and grown again.
        w.tick = 48;
        w.sight_pass();
        assert_eq!(w.figure(16).unwrap().hate[0].aggro, 855 + 900);
        // Within the aggression range it engages.
        w.figure_mut(3).unwrap().cell = Cell::new(25, 22);
        w.tick = 64;
        w.sight_pass();
        let e = w.figure(16).unwrap().hate[0];
        assert_eq!((e.aggro, e.hate), (12_000, 100));
    }

    #[test]
    fn only_every_sixteenth_figure_looks_and_players_only_take_note() {
        let mut w = world();
        w.insert(17, figure(0, BEAST, 20, 20));
        w.insert(3, figure(1, PLAYER, 22, 20));
        w.tick = 32;
        w.sight_pass();
        assert_eq!(w.figure(17).unwrap().hate[0].figure, 0, "not its turn");
        w.tick = 33;
        w.sight_pass();
        assert_eq!(w.figure(17).unwrap().hate[0].aggro, 12_000);
        w.tick = 35;
        w.sight_pass();
        let hero = w.figure(3).unwrap();
        assert_eq!(hero.hate[0].figure, 0);
        assert!(hero.has_flag(figure_flags::AGGROED));
    }

    #[test]
    fn out_of_view_and_friends_are_ignored() {
        let mut w = world();
        w.insert(16, figure(0, BEAST, 20, 20));
        w.insert(1, figure(1, PLAYER, 40, 20));
        w.insert(2, figure(0, BEAST, 21, 20));
        w.tick = 16;
        w.sight_pass();
        assert!(w.figure(16).unwrap().hate.iter().all(|e| e.figure == 0));
    }

    #[test]
    fn a_monster_that_sees_the_hero_runs_at_it_on_its_next_idle_check() {
        let mut w = world();
        w.insert(16, figure(0, BEAST, 20, 20));
        w.insert(3, figure(1, PLAYER, 24, 20));
        // A figure walks only with the engine's may-move word: kinds 9..=12 (0x0075BB20), so a
        // walking monster is a kind-11 warrior; a kind-0 creature stands down (COMBAT-01-40).
        w.figure_mut(16).unwrap().job.task = 11;
        w.figure_mut(16).unwrap().countdown = 1;
        w.tick = 15;
        w.step(&mut crate::world::GridPlanner);
        let f = w.figure(16).unwrap();
        assert_eq!(f.job.id, JobId::HUNT_TARGET, "{:?}", f.job);
        assert_eq!(f.job.target.index, 3);
    }

    // ---- audit P2 differential: the indexed look against the whole-table reference.

    /// A tiny seeded LCG (the test's own, so the worlds are the same everywhere).
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }

        fn below(&mut self, n: u32) -> u32 {
            self.next() % n
        }

        fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
            &xs[self.below(xs.len() as u32) as usize]
        }
    }

    /// A seeded world of `n` figures on a 96-wide grid: mixed owners and races, edge and
    /// off-grid cells, dead/reserved/VIP/tower marks, player-ignoring and scout looks,
    /// tower lookers with a weapon range - the shapes `look` branches on.
    fn random_sight_world(seed: u64, n: u16) -> World {
        let jobs = JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500)]);
        let mut w = World::new(MapGrid::flat(96), jobs);
        w.set_battle_rules(rules());
        let mut rng = Lcg(seed);
        for id in 1..=n {
            let (x, y) = match rng.below(20) {
                0 => (0, rng.below(96) as u16),
                1 => (95, rng.below(96) as u16),
                2 => (rng.below(96) as u16, 0),
                3 => (rng.below(96) as u16, 95),
                4 => ((90 + rng.below(25)) as u16, rng.below(96) as u16),
                _ => (rng.below(96) as u16, rng.below(96) as u16),
            };
            let owner = *rng.pick(&[0u16, 1, 2, 1]);
            let race = *rng.pick(&[PLAYER, BEAST, PLAYER]);
            let mut f = figure(owner, race, x, y);
            match rng.below(20) {
                0 => f.flags |= figure_flags::DEAD,
                1 => f.flags |= figure_flags::RESERVED_ONLY,
                2 => f.flags |= figure_flags::VIP,
                3 => f.flags |= figure_flags::TOWER,
                4 => f.flags |= 0x0100_0000,
                5 => f.flags |= 0x0008_0000,
                _ => {}
            }
            if rng.below(5) == 0 {
                f.flags |= figure_flags::TOWER;
                f.range_max = 5 + rng.below(26) as u8;
            }
            if rng.below(6) == 0 {
                f.job.task = crate::heroes::KIND_HERO;
            }
            if rng.below(7) == 0 {
                f.activity = 4;
            }
            if rng.below(7) == 0 {
                f.ai_flags = crate::ai::ai_flags::SCOUT;
            }
            if rng.below(6) == 0 && id > 1 {
                f.master = 1 + rng.below(u32::from(id - 1)) as u16;
            }
            if rng.below(11) == 0 {
                f.owner = 0xFFFF;
            }
            // A couple of same-cell figures, so buckets hold more than one id.
            if id > 2 && rng.below(9) == 0 {
                f.cell = Cell::new(48, 48);
            }
            w.insert(id, f);
        }
        w
    }

    /// Every figure's look, at three light levels, indexed against linear: the whole
    /// answer (vision ranges, seen/friends/reports in order) must be identical.
    #[test]
    fn the_indexed_look_matches_the_linear_look_on_random_worlds() {
        use crate::figure_index::{CandidateSource, FigureIndex};
        for seed in [3u64, 11, 99, 2024] {
            let mut w = random_sight_world(seed, 160);
            let run = |w: &World, ctx: &str| {
                let idx = FigureIndex::build(w);
                let hidden: BTreeSet<u16> = w
                    .figures()
                    .filter(|(i, _)| w.hidden_from_enemies(*i))
                    .map(|(i, _)| i)
                    .collect();
                let ids: Vec<u16> = w.figures().map(|(i, _)| i).collect();
                for light in [0u16, 140, 256] {
                    for &id in &ids {
                        let me = w.figure(id).unwrap();
                        let indexed =
                            w.look(id, me, light, &hidden, CandidateSource::Indexed(&idx));
                        let linear = w.look(id, me, light, &hidden, CandidateSource::Linear);
                        assert_eq!(indexed, linear, "{ctx}: looker {id} at light {light}");
                    }
                }
            };
            run(&w, "fresh");
            // Move a few figures, then look again with a rebuilt index (the pass
            // rebuilds per tick, so this is the shape production takes).
            let ids: Vec<u16> = w.figures().map(|(i, _)| i).collect();
            for &id in ids.iter().step_by(9) {
                if let Some(f) = w.figure_mut(id) {
                    f.cell = Cell::new((id * 5) % 96, (id * 7) % 96);
                }
            }
            run(&w, "mutated");
        }
    }
}

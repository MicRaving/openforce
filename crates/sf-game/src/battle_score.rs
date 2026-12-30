// SPDX-License-Identifier: GPL-3.0-or-later
//! The battle check's one comparison (0x0075C5C1, AI-01-17): every action the figure holds,
//! weapons first and then the spell book, is scored against every entry of its candidate list, and
//! **one** best runs over all of them. A cast wins only when it is the cheaper action.
//!
//! - **The slots** are the figure's fifteen action slots in the order the re-arm fills them
//!   (0x006FF9F5): the blow (10000), the second one-handed weapon (0x2711) or the shot (0x2712),
//!   then the spell book.
//! - **The score** of a candidate is `(gap + 1) * (distance / 5 + 1)`, doubled for a worker, tenfold
//!   for a hated enemy the figure's last look did not see, times the action's own factor (blow 10,
//!   shot 8, a spell its filter's weight), times what the target's own holds and shields add.
//! - **The jitter** is one `rand(5)` per scored candidate, `score * (10 + r) / 10`, in this very
//!   order; an area spell draws once for the whole action. A score of 0 becomes the largest
//!   number: the candidate was scored (and drew), but cannot win.
//! - **The compare** is cost per hate when the best and the candidate both carry a hate word, the
//!   raw cost otherwise. Only a strictly better candidate replaces the best, so the first of equals
//!   stays - in list order, not by distance.
//!
//! The numbers are the engine's 32-bit words and wrap as they do.

use crate::battle::{blow_reach, out_of_reach, AttackKind, NOT_TARGETABLE};
use crate::combat::aggro_of;
use crate::figure::{figure_flags, Cell, Figure, KIND_AVATAR, KIND_PET};
use crate::figure_index::CandidateSource;
use crate::handlers::distance_squared;
use crate::job::JobId;
use crate::path::heuristic;
use crate::spells::ai::AiCast;
use crate::spells::{alive, relation, valid_spell_target};
use crate::world::World;

/// How many action slots a figure has (the loop bound of 0x0075C5C1).
const ACTION_SLOTS: usize = 15;
/// The blow's and the shot's factors (0x0075C5C1: `* 10`, `<< 3`).
const MELEE_SCORE: u32 = 10;
const RANGED_SCORE: u32 = 8;
/// A hated enemy outside the figure's seen list costs ten times as much.
const UNSEEN_SCORE: u32 = 10;
/// The hypnoses that make a target no worthy one for a weapon (lines 0x15 and 0xD7).
const HELD_LINES: [u16; 2] = [0x15, 0xD7];
/// The score of a candidate that cannot win, and of "no best yet" (0x0075E340 reads 0 as it).
const NONE: u32 = u32::MAX;
/// The hate a list entry keeps without the may-hunt word (0x0075B7CE's closing pass).
const HATE_FLOOR: u32 = 1000;

/// One entry of the check's enemy list (`+0x1000`): the figure and its hate word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Enemy {
    pub figure: u16,
    pub hate: u32,
}

/// The candidate list of one check.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BattleList {
    /// The entries the scoring walks, in the engine's order: attackers of a damaged own
    /// building, the hate table's slots, the friends' enemies; for an owned figure with none of
    /// these, the enemies it merely sees.
    pub enemies: Vec<Enemy>,
    /// The decision's may-hunt word (`+0x129D8`): an entry carries hate.
    pub may_hunt: bool,
    /// Every enemy the figure knows, the seen ones included whether they are scored or not - the
    /// vector at `+0xACD0` the area spells count.
    pub known: Vec<u16>,
}

impl BattleList {
    fn know(&mut self, figure: u16) {
        if !self.known.contains(&figure) {
            self.known.push(figure);
        }
    }

    /// The entry of `figure`, added with no hate when the list has none (0x0075DCC0).
    fn entry(&mut self, figure: u16) -> Option<&mut Enemy> {
        self.know(figure);
        let at = match self.enemies.iter().position(|e| e.figure == figure) {
            Some(at) => at,
            None => {
                self.enemies.push(Enemy { figure, hate: 0 });
                self.enemies.len() - 1
            }
        };
        self.enemies.get_mut(at)
    }
}

/// What the comparison chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Weapon(u16, AttackKind),
    Cast(AiCast),
}

/// The running best of one check (`+0x3F54`, `+0x3F50`, `+0x3F44`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Best {
    pub cost: u32,
    pub hate: u32,
    pub action: Option<Action>,
    /// The best is an enemy in the figure's own region that no free cell leads to.
    pub no_way: bool,
}

impl Default for Best {
    fn default() -> Self {
        Best {
            cost: NONE,
            hate: 0,
            action: None,
            no_way: false,
        }
    }
}

impl Best {
    /// The action the check may act on: a scored best, not one that cannot be reached.
    pub fn choice(&self) -> Option<Action> {
        // 0x0075AECF acts only on a best below 0xFFFFFFFE.
        self.action.filter(|_| self.cost < NONE - 1)
    }

    /// Whether a candidate with `hate` is worth scoring at all: the best's hate per cost must not
    /// be above it (only an unowned, sane figure asks).
    fn worth(&self, hate: u32) -> bool {
        hate != 0 && self.hate / self.cost.max(1) <= hate
    }

    fn offer(&mut self, cost: u32, hate: u32, no_way: bool, amok: bool, action: Action) {
        let better = if self.hate == 0 || hate == 0 || amok {
            cost < self.cost
        } else {
            cost.wrapping_mul(self.hate) < self.cost.wrapping_mul(hate)
        };
        if better || (no_way && cost <= self.cost) {
            *self = Best {
                cost,
                hate,
                action: Some(action),
                no_way,
            };
        }
    }
}

/// `score * (10 + r) / 10`, with 0 turned into "cannot win" (both draw sites of 0x0075C5C1).
fn jitter(score: u32, roll: u16) -> u32 {
    match score.wrapping_mul(u32::from(roll) + 10) / 10 {
        0 => NONE,
        cost => cost,
    }
}

impl World {
    /// The check's candidate list for `index` (0x0075F14C), without `except`.
    pub(crate) fn battle_list(
        &self,
        index: u16,
        except: Option<u16>,
        source: &CandidateSource<'_>,
    ) -> BattleList {
        let mut list = BattleList::default();
        let (Some(rules), Some(me)) = (self.battle.as_ref(), self.figure(index)) else {
            return list;
        };
        let amok = self.runs_amok(index);
        let warrior = (9..=12).contains(&me.job.task);
        let tower = me.flags & NOT_TARGETABLE != 0;
        let avatar = me.job.task == KIND_AVATAR || crate::experience::is_avatar(me);
        // A defensive follower (H11, ours) counts only the enemies engaged with it.
        let defensive = me.master != 0 && me.role == crate::stance::FollowerRole::Defensive;
        let vis = u32::from(rules.vis_range(me.race, self.daylight()));
        let current =
            (me.job.target.kind == 1 && me.job.target.index != 0).then_some(me.job.target.index);
        // A figure with the untargetable bit is no candidate, whoever names it (0x006FED30), nor is
        // a VIP. The own table asks no hostility: an entry naming a friend counts, which keeps a
        // scripted `AttackTarget` on a friend going (SCRIPT-02-37).
        let live = |t: &Figure| {
            alive(t) && t.flags & NOT_TARGETABLE == 0 && !t.has_flag(figure_flags::VIP)
        };
        let usable = |t: &Figure| live(t) && (amok || self.enemies(me, t));
        // 35 cells from the checker's own cell (0x0075B500 with `+0x129D2`, COMBAT-01-40).
        let radius = self.rules.candidate_radius * self.rules.candidate_radius + 1;
        let near = |t: &Figure| distance_squared(me.cell, t.cell) <= radius;

        // The attackers of a damaged building of the figure's side (0x0075E491). The avatar runs no
        // such scan; T-001 has no start of a monster from it, so an unowned figure is kept out.
        if vis > 0 && !defensive && !avatar && me.owner != 0 {
            for other in self.building_defenders(index) {
                if other != index && Some(other) != except && self.figure(other).is_some_and(usable)
                {
                    list.entry(other);
                }
            }
        }

        // The own table while AGGROED, a pet's master's in place of its own (0x0075E982). A warrior
        // counts an entry with aggro alone too, but only hate gives the may-hunt word.
        if me.has_flag(figure_flags::AGGROED) {
            let table = (me.job.task == KIND_PET && me.master != 0)
                .then(|| self.figure(me.master))
                .flatten()
                .map_or(&me.hate, |m| &m.hate);
            for e in table.iter().filter(|e| {
                e.figure != 0
                    && e.figure != index
                    && Some(e.figure) != except
                    && (e.hate != 0 || (warrior && e.aggro != 0))
                    && (!defensive || e.aggro >= self.rules.engaged_aggro)
            }) {
                if !self
                    .figure(e.figure)
                    .is_some_and(|t| live(t) && near(t) && !self.hidden_from_enemies(e.figure))
                {
                    continue;
                }
                if let Some(entry) = list.entry(e.figure) {
                    entry.hate = u32::from(e.hate) + u32::from(e.aggro / 10);
                }
                list.may_hunt |= e.hate != 0 || Some(e.figure) == current;
            }
            // The enemy the figure is on weighs double, which keeps it there on a tie.
            if let Some(entry) = list.enemies.iter_mut().find(|e| Some(e.figure) == current) {
                entry.hate = entry.hate.wrapping_mul(2);
            }
        }

        // A warrior takes over the enemies its friends are engaged with, each friend's weight times
        // the race's `AggressionAdaptation` added to the entry (0x0075B7CE, RACE-01-12).
        let mut cand: Vec<u16> = Vec::new();
        if warrior && !tower && !defensive {
            let adaptation = u32::from(
                rules
                    .race(me.race)
                    .unwrap_or_default()
                    .aggression_adaptation,
            );
            // The friends the figure perceived on its last look, in that look's order
            // (0x0075E6C3 walks the stored vector; 0x0075B7CE reads the friend list).
            let friends: Vec<u16> = self.ai.sight.friends_of(index).to_vec();
            for friend in friends {
                let Some(fr) = self.figure(friend) else {
                    continue;
                };
                if friend == index || !alive(fr) || self.enemies(me, fr) {
                    continue;
                }
                for e in fr.hate.iter().filter(|e| {
                    e.figure != 0 && e.figure != index && Some(e.figure) != except && e.aggro > 9999
                }) {
                    if !self.figure(e.figure).is_some_and(|t| {
                        usable(t) && near(t) && !self.hidden_from_enemies(e.figure)
                    }) {
                        continue;
                    }
                    let weight = u32::from(e.hate) + u32::from(e.aggro / 10);
                    if let Some(entry) = list.entry(e.figure) {
                        entry.hate = entry.hate.wrapping_add(adaptation * weight / 100);
                    }
                    list.may_hunt |= e.hate != 0;
                }
            }
        }

        // The closing pass of 0x0075B7CE: without the may-hunt word a small hate counts for
        // nothing, and a hurt enemy weighs more - up to twice at its last breath.
        for e in &mut list.enemies {
            if !list.may_hunt && e.hate < HATE_FLOOR {
                e.hate = 0;
                continue;
            }
            let Some(t) = self.figure(e.figure) else {
                continue;
            };
            let max = u32::from(t.stats.life.max());
            let life = u32::try_from(t.stats.life.current()).unwrap_or(0);
            let scaled = (max * 2).saturating_sub(life).wrapping_mul(e.hate);
            if let Some(hate) = scaled.checked_div(max) {
                e.hate = hate;
            }
        }

        // The enemies an owned figure merely sees (0x0075C5C1's head: `+0x3F34` and an empty list
        // take the seen vector over). They carry no hate, so they are fought where they stand but
        // not hunted. T-001 has no start of the avatar from them; it answers the ones that are on
        // it (below).
        let scored = !list.enemies.is_empty();
        if vis > 0 && !defensive && me.owner != 0 && !avatar {
            // The seen vector the last look filled, in that look's order (0x0075C5C1's head
            // takes it over in order; the engine stores it in the look's visit order).
            let seen: Vec<u16> = self.ai.sight.seen_by(index).to_vec();
            for other in seen {
                if other == index
                    || Some(other) == except
                    || !self
                        .figure(other)
                        .is_some_and(|t| usable(t) && heuristic(me.cell, t.cell) <= vis)
                    || self.hidden_from_enemies(other)
                {
                    continue;
                }
                if scored {
                    list.know(other);
                } else {
                    list.entry(other);
                }
            }
        }

        // An enemy in the figure's own blow's reach that hunts or hits it is taken up while nothing
        // else is (ours, M-A L1: what is left of the seen vector for the avatar and a monster).
        if current.is_none() {
            let (_, blow_max) = blow_reach(me);
            source.gather(self, me.cell, blow_max + 1, &mut cand);
            for &other in &cand {
                let on_me = other != index
                    && Some(other) != except
                    && self.figure(other).is_some_and(|t| {
                        usable(t)
                            && crate::battle::in_blow_reach(me, distance_squared(me.cell, t.cell))
                            && matches!(t.job.id, JobId::HUNT_TARGET | JobId::HIT_TARGET)
                            && t.job.target.kind == 1
                            && t.job.target.index == index
                            && aggro_of(t, index) > self.rules.engaged_aggro
                    });
                if !on_me {
                    continue;
                }
                if let Some(entry) = list.entry(other) {
                    entry.hate = entry.hate.max(1);
                }
            }
        }
        list
    }

    /// The comparison over the figure's slots (see the module docs). `spells` is the spell part of
    /// the slot list ([`World::ai_spell_slots`]); `draw` the generator - a question that must not
    /// move the world's stream passes one that answers 0.
    pub(crate) fn battle_compare(
        &self,
        index: u16,
        list: &BattleList,
        weapons: bool,
        spells: &[u16],
        source: &CandidateSource<'_>,
        draw: &mut dyn FnMut(u16) -> u16,
    ) -> Best {
        let mut best = Best::default();
        let Some(me) = self.figure(index) else {
            return best;
        };
        let amok = self.runs_amok(index);
        let shot = self.ranged_reach(me);
        let mut slots = 0usize;
        if weapons {
            // The blow is a slot of its own for a figure that holds one; a figure with neither a
            // blow nor a shot (a bare record) keeps the blow.
            let blow = me.has_blow_action() || shot.is_none();
            let kinds = [
                (blow, AttackKind::Melee, blow_reach(me)),
                (me.dual_wields, AttackKind::Melee, blow_reach(me)),
                (shot.is_some(), AttackKind::Ranged, shot.unwrap_or((1, 1))),
            ];
            for (_, kind, reach) in kinds.into_iter().filter(|(held, ..)| *held) {
                slots += 1;
                for e in &list.enemies {
                    let Some((score, t)) = self.common_score(me, index, list, e, reach, &best)
                    else {
                        continue;
                    };
                    let (score, no_way) =
                        self.weapon_score(me, list, e.figure, t, kind, reach, score, source);
                    let score = score.wrapping_mul(self.line_factor(e.figure));
                    let cost = jitter(score, draw(5));
                    best.offer(cost, e.hate, no_way, amok, Action::Weapon(e.figure, kind));
                }
            }
        }
        for &spell in spells.iter().take(ACTION_SLOTS.saturating_sub(slots)) {
            self.score_spell(index, me, list, spell, source, &mut best, draw);
        }
        best
    }

    /// The part of the score every action shares: the reach gap, the distance, the worker's double
    /// and the unseen enemy's tenfold. `None` when the entry is not scored (and draws nothing).
    fn common_score(
        &self,
        me: &Figure,
        index: u16,
        list: &BattleList,
        e: &Enemy,
        (min, max): (u32, u32),
        best: &Best,
    ) -> Option<(u32, &Figure)> {
        let t = self.figure(e.figure)?;
        // 0x005BE4D0, 0x006FE704, 0x006FED30.
        if !alive(t) || !valid_spell_target(t) || t.flags & NOT_TARGETABLE != 0 {
            return None;
        }
        // An unowned, sane figure weighs only an entry with hate, and only one that can still beat
        // the best.
        if me.owner == 0 && !self.runs_amok(index) && !best.worth(e.hate) {
            return None;
        }
        let mut score = Self::reach_score(me.cell, t, min, max);
        // The seen list is the last look's; before the first look nothing is known to be unseen, and
        // a list taken over from it (no may-hunt word) is seen.
        if list.may_hunt && self.unseen(index, e.figure) {
            score = score.wrapping_mul(UNSEEN_SCORE);
        }
        Some((score, t))
    }

    /// `(gap + 1) * (distance / 5 + 1)`, doubled for a worker (0x00679CC0).
    fn reach_score(from: Cell, t: &Figure, min: u32, max: u32) -> u32 {
        let gap = out_of_reach(distance_squared(from, t.cell), min, max);
        let score = (gap + 1).wrapping_mul(heuristic(from, t.cell) / 5 + 1);
        if crate::rts::engine_is_civilian(t.job.task) {
            score.wrapping_mul(2)
        } else {
            score
        }
    }

    /// Whether the figure's last look saw other enemies but not `other`.
    fn unseen(&self, index: u16, other: u16) -> bool {
        let seen = self.ai.sight.seen_by(index);
        !seen.is_empty() && !seen.contains(&other)
    }

    /// What the target's own holds and shields multiply a score by: only a figure under a spell is
    /// asked (flag 0x40), the percentage is divided first (0x007633E6).
    fn line_factor(&self, target: u16) -> u32 {
        u32::try_from(self.target_line_weight(target) / 100).unwrap_or(1)
    }

    /// The weapon arms of 0x0075C5C1: the blow's ten and the shot's eight. A hypnotised target is
    /// no blow's while there is another enemy, and costs a shot a hundredfold; a blow's target in
    /// another region scores nothing, one that no free cell leads to is `true` in the answer.
    #[allow(clippy::too_many_arguments)]
    fn weapon_score(
        &self,
        me: &Figure,
        list: &BattleList,
        target: u16,
        t: &Figure,
        kind: AttackKind,
        (min, max): (u32, u32),
        score: u32,
        source: &CandidateSource<'_>,
    ) -> (u32, bool) {
        let held = HELD_LINES.iter().any(|l| self.has_spell_line(target, *l));
        match kind {
            AttackKind::Ranged => {
                let score = score.wrapping_mul(RANGED_SCORE);
                let score = if held { score.wrapping_mul(100) } else { score };
                (score, false)
            }
            AttackKind::Melee => {
                if self.grid.sector(me.cell) != self.grid.sector(t.cell) {
                    return (0, false);
                }
                if out_of_reach(distance_squared(me.cell, t.cell), min, max) != 0
                    && self.walled_in(t.cell, source)
                {
                    return (0, true);
                }
                if held && list.enemies.len() > 1 {
                    return (0, false);
                }
                (score.wrapping_mul(MELEE_SCORE), false)
            }
        }
    }

    /// Whether no free cell next to `cell` could be stood on to hit it (0x00750C25 answers 0xFFFF).
    fn walled_in(&self, cell: Cell, source: &CandidateSource<'_>) -> bool {
        let mut near: Vec<u16> = Vec::new();
        source.gather(self, cell, 1, &mut near);
        let held: Vec<Cell> = near
            .iter()
            .filter_map(|i| self.figure(*i))
            .filter(|f| crate::collision::holds_cell(f))
            .map(|f| f.cell)
            .collect();
        crate::path::approach_goals(&self.grid, cell, 1, 1, self.grid.sector(cell), |c| {
            held.contains(&c)
        })
        .is_empty()
    }

    /// One spell slot: the area arm (one score, one draw), the siege auras' building arm (no draw)
    /// or the walk over the enemy or the friend list.
    #[allow(clippy::too_many_arguments)]
    fn score_spell(
        &self,
        index: u16,
        me: &Figure,
        list: &BattleList,
        spell: u16,
        source: &CandidateSource<'_>,
        best: &mut Best,
        draw: &mut dyn FnMut(u16) -> u16,
    ) {
        let Some(row) = self.handlers.spells.row(spell) else {
            return;
        };
        // The slot's own test (0x0075ACE7 -> 0x0075ADD5): the mana, the recast, no silence. A slot
        // that fails it is passed over without a draw.
        if self.can_cast_at(index, spell, me.cell).is_err() {
            return;
        }
        let tower = me.flags & NOT_TARGETABLE != 0;
        let cast = |target: u16, cost: u32, at: Option<Cell>| {
            Action::Cast(AiCast {
                spell,
                target,
                cost: u64::from(cost),
                at,
            })
        };
        if crate::spells::magic::SIEGE_AURA_LINES.contains(&row.line) {
            if let Some(cost) = self.siege_aura_score(index, row, list) {
                if cost < best.cost {
                    *best = Best {
                        cost,
                        hate: 0,
                        action: Some(cast(index, cost, None)),
                        no_way: false,
                    };
                }
            }
            return;
        }
        if crate::spells::ai::is_area_spell(row) && !tower {
            if let Some((score, goal)) = self.area_spell_score(index, row, list) {
                let cost = jitter(score, draw(5));
                if cost < best.cost {
                    // The best's hate word stays what it was: the area arm does not write it.
                    best.cost = cost;
                    best.action = Some(cast(index, cost, Some(goal)));
                    best.no_way = false;
                }
            }
            return;
        }
        // The line's own radius gate, where one names it: the action is refused as a whole.
        if self.ai_gate(index, row).is_none() {
            return;
        }
        let amok = self.runs_amok(index);
        let reach = (u32::from(row.min_range), u32::from(row.max_range));
        if row.relation == relation::FRIEND {
            // The friend list (`+0x5C`, 0x0075E6C3): every friend in sight, however far - the reach
            // gap prices it - and the figure itself at its end.
            let vis = self
                .battle
                .as_ref()
                .map_or(0, |r| u32::from(r.vis_range(me.race, self.daylight())));
            let mut near: Vec<u16> = Vec::new();
            source.gather(self, me.cell, vis, &mut near);
            near.retain(|&i| i != index);
            near.push(index);
            for target in near {
                let Some(t) = self.figure(target) else {
                    continue;
                };
                if !(target == index || self.friends(me, t))
                    || !alive(t)
                    || !valid_spell_target(t)
                    || (target != index && heuristic(me.cell, t.cell) > vis)
                    || list.enemies.iter().any(|e| e.figure == target)
                {
                    continue;
                }
                let score = Self::reach_score(me.cell, t, reach.0, reach.1)
                    .wrapping_mul(self.spell_weight(index, target, row))
                    .wrapping_mul(self.line_factor(target));
                let cost = jitter(score, draw(5));
                best.offer(cost, 0, false, amok, cast(target, cost, None));
            }
            return;
        }
        for e in &list.enemies {
            let Some((score, _)) = self.common_score(me, index, list, e, reach, best) else {
                continue;
            };
            let score = score
                .wrapping_mul(self.spell_weight(index, e.figure, row))
                .wrapping_mul(self.line_factor(e.figure));
            let cost = jitter(score, draw(5));
            best.offer(cost, e.hate, false, amok, cast(e.figure, cost, None));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::battle::{BattleRules, RaceBattle};
    use crate::figure::KIND_UNIT;
    use crate::spells::SpellRow;

    const ME: u16 = 1;
    const BOLT: u16 = 2001;
    const DEATH: u16 = 2002;

    /// A caster of race 4 at (10, 10) that hates figures 2 and 3, both one cell off, alike.
    fn world() -> World {
        let mut w = World::new(crate::MapGrid::flat(64), crate::JobTable::from_millis(&[]));
        let race = |faction| RaceBattle {
            faction,
            vis_day: 20,
            vis_night: 20,
            ..RaceBattle::default()
        };
        w.set_battle_rules(BattleRules::from_rows(
            &[(4, race(1)), (5, race(2))],
            &[((1, 1), 100), ((1, 2), -100), ((2, 1), -100), ((2, 2), 100)],
        ));
        let figure = |owner, race, x, y| {
            let mut f = Figure {
                cell: Cell::new(x, y),
                owner,
                race,
                level: 10,
                ..Figure::default()
            };
            f.stats.life.base = 100;
            f.stats.mana.base = 100;
            f
        };
        let mut me = figure(1, 4, 10, 10);
        me.job.task = KIND_UNIT;
        me.unit_id = 7;
        me.melee.min_damage = 1;
        me.melee.max_damage = 2;
        crate::combat::add_hate(&mut me, 2, 100);
        crate::combat::add_hate(&mut me, 3, 100);
        me.flags |= figure_flags::AGGROED;
        w.insert(ME, me);
        w.insert(2, figure(2, 5, 11, 10));
        w.insert(3, figure(2, 5, 9, 10));
        for (id, line) in [(BOLT, 1), (DEATH, 3)] {
            w.handlers.spells.insert_row(SpellRow {
                id,
                line,
                relation: relation::ENEMY,
                target_kind: 1,
                max_range: 15,
                mana: 10,
                ..SpellRow::default()
            });
        }
        w
    }

    /// The comparison with the rolls `rolls` (0 after them): what it chose and how often it drew.
    fn compare(w: &World, spells: &[u16], rolls: &[u16]) -> (Option<Action>, usize) {
        let list = w.battle_list(ME, None, &CandidateSource::Linear);
        let mut drawn = 0;
        let best = w.battle_compare(
            ME,
            &list,
            true,
            spells,
            &CandidateSource::Linear,
            &mut |n| {
                assert_eq!(n, 5, "rand(5), both sites");
                drawn += 1;
                rolls.get(drawn - 1).copied().unwrap_or(0)
            },
        );
        (best.choice(), drawn)
    }

    fn weapon(target: u16) -> Option<Action> {
        Some(Action::Weapon(target, AttackKind::Melee))
    }

    fn cast_of(action: Option<Action>) -> Option<(u16, u16)> {
        match action {
            Some(Action::Cast(c)) => Some((c.spell, c.target)),
            _ => None,
        }
    }

    /// One draw per scored candidate and slot, the slots in the re-arm's order: the blow's
    /// two, the second hand's two, then each spell's two.
    #[test]
    fn every_scored_candidate_draws_once_weapons_before_spells() {
        let mut w = world();
        assert_eq!(compare(&w, &[], &[]), (weapon(2), 2));
        w.figure_mut(ME).unwrap().dual_wields = true;
        assert_eq!(compare(&w, &[], &[]).1, 4);
        assert_eq!(compare(&w, &[BOLT, DEATH], &[]).1, 8);
        w.figure_mut(ME).unwrap().dual_wields = false;
        // The rolls land in that order: the third and fourth are the first spell's, so a high
        // third one hands the bolt's win from enemy 2 to enemy 3.
        assert_eq!(cast_of(compare(&w, &[BOLT], &[]).0), Some((BOLT, 2)));
        let high = [0, 0, 5, 0];
        assert_eq!(cast_of(compare(&w, &[BOLT], &high).0), Some((BOLT, 3)));
    }

    /// Two enemies as dear and as hated: the first of the list stays unless its roll is the
    /// higher one.
    #[test]
    fn the_roll_decides_between_equals_and_the_first_one_stays() {
        let w = world();
        assert_eq!(compare(&w, &[], &[3, 3]).0, weapon(2));
        assert_eq!(compare(&w, &[], &[5, 0]).0, weapon(3));
        assert_eq!(compare(&w, &[], &[0, 5]).0, weapon(2));
    }

    /// SIM171-OPEN (FIG-JOB-59): the two lists the sight pass fills are stored in the look's
    /// visit order (0x007183F0 / 0x007195D0 / 0x00718F50: 8x8-cell blocks, block row outermost,
    /// block column inside; SPELL-01-40), and the battle check walks them in that stored order
    /// (0x0075E6C3 for the friends, 0x0075C5C1's head for the merely seen), not in id order.
    #[test]
    fn the_sight_lists_are_walked_in_the_looks_visit_order() {
        let mut w = World::new(crate::MapGrid::flat(64), crate::JobTable::from_millis(&[]));
        let race = |faction| RaceBattle {
            faction,
            vis_day: 20,
            vis_night: 20,
            ..RaceBattle::default()
        };
        w.set_battle_rules(BattleRules::from_rows(
            &[(4, race(1)), (5, race(2))],
            &[((1, 1), 100), ((1, 2), -100), ((2, 1), -100), ((2, 2), 100)],
        ));
        let at = |owner, race, x, y| {
            let mut f = Figure {
                cell: Cell::new(x, y),
                owner,
                race,
                ..Figure::default()
            };
            f.stats.life.base = 100;
            f
        };
        let mut me = at(1, 4, 10, 10);
        me.job.task = KIND_UNIT;
        w.insert(ME, me);
        // Two merely seen enemies: id 2 in block x=2, id 3 in block x=1 (y=1 for both), so the
        // look visits 3 before 2 while the id order is the other way round.
        w.insert(2, at(2, 5, 17, 10));
        w.insert(3, at(2, 5, 9, 10));
        // Two friends: id 4 in block x=2 and id 5 in block x=1, so the look visits 5 before 4.
        // Friend 4 hates 42 and friend 5 hates 41: the check's order is 41, 42 when it walks
        // the friends in the look's order (id order would give 42, 41).
        let rules = crate::rules::Rules::default();
        let mut friend4 = at(1, 4, 17, 11);
        crate::combat::set_aggro(&mut friend4, 4, 42, 12_000, &rules);
        w.insert(4, friend4);
        let mut friend5 = at(1, 4, 9, 11);
        crate::combat::set_aggro(&mut friend5, 5, 41, 12_000, &rules);
        w.insert(5, friend5);
        w.insert(41, at(2, 5, 30, 30));
        w.insert(42, at(2, 5, 31, 30));
        w.tick = u64::from(ME);
        w.sight_pass();
        assert_eq!(
            w.ai.sight.seen_by(ME),
            &[3, 2],
            "the seen vector is in the look's block order"
        );
        assert_eq!(
            w.ai.sight.friends_of(ME),
            &[5, 4],
            "the friend vector is in the look's block order"
        );
        let list = w.battle_list(ME, None, &CandidateSource::Linear);
        let ids: Vec<u16> = list.enemies.iter().map(|e| e.figure).collect();
        assert_eq!(ids, [41, 42], "the friends' enemies follow the friend list");
        assert_eq!(
            list.known,
            [41, 42, 3, 2],
            "the merely seen follow the seen list"
        );
    }

    /// A spell is cast only when it is the cheaper action: a blow beside the enemy costs 10, the
    /// bolt 2, and Death at a level-40 enemy 18.
    #[test]
    fn a_cast_must_be_cheaper_than_the_blow() {
        let mut w = world();
        assert_eq!(cast_of(compare(&w, &[BOLT], &[]).0), Some((BOLT, 2)));
        for enemy in [2, 3] {
            w.figure_mut(enemy).unwrap().level = 40;
        }
        assert_eq!(compare(&w, &[DEATH], &[]).0, weapon(2));
        assert_eq!(cast_of(compare(&w, &[DEATH, BOLT], &[]).0), Some((BOLT, 2)));
    }

    /// A slot that fails its own test (no mana) is passed over without a draw; a candidate that
    /// scores nothing (the hypnotised one of two) draws and cannot win.
    #[test]
    fn a_refused_slot_draws_nothing_and_a_zero_score_still_draws() {
        let mut w = world();
        w.figure_mut(ME).unwrap().stats.mana.used = 95;
        assert_eq!(compare(&w, &[BOLT], &[]), (weapon(2), 2));
        w.handlers.spell_table.fixture_slot(2, 60, HELD_LINES[0]);
        assert_eq!(compare(&w, &[], &[]), (weapon(3), 2));
    }

    /// The check itself moves the world's stream by its draws; the question does not.
    #[test]
    fn only_the_check_moves_the_stream() {
        let mut w = world();
        let before = w.rng;
        assert_eq!(w.battle_pick(ME), Some(2));
        assert_eq!(w.rng, before, "a question draws nothing");
        w.figure_mut(ME).unwrap().job.flags |= crate::job::job_flags::CHECK_BATTLE;
        w.battle_check(ME);
        assert_ne!(w.rng, before, "the check draws");
    }
}

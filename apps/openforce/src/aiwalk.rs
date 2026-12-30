// SPDX-License-Identifier: GPL-3.0-or-later
//! The honest campaign player in the real window (H15): the headless walker's planner and hero
//! tactics (`sf-walk`) driven by the running game, so a recorded walkthrough follows the quest
//! chain with no assist. The player's `sf-ai` seat (economy, army, rune heroes) is the game's own
//! computer-player table (`Game::add_computer`, `control_avatar = false`); this module picks the
//! goals and orders the avatar, and answers the dialogs the window shows.

use std::collections::BTreeMap;

use sf_game::World;
use sf_scriptapi::model::Model;
use sf_walk::order;
use sf_walk::plan::{self, Chooser, Goal};
use sf_walk::player::HeroTactics;

/// Ticks between two planner decisions (the headless walker's `DECIDE_EVERY`).
pub const DECIDE_EVERY: u64 = 10;
/// Ticks a goal may take before the planner moves on (the headless walker's `GOAL_LIMIT`).
const GOAL_LIMIT: u64 = 2400;
/// Ticks before a still-standing goal's order is sent again.
const REORDER_EVERY: u64 = 200;

/// The goal the player is working on.
struct Active {
    goal: Goal,
    deadline: u64,
    last_order: u64,
    dialogs_before: usize,
    /// The closest the avatar has come to the goal's cell (the walker's progress measure).
    best_distance: Option<u32>,
}

/// The avatar's distance to a goal's cell (the larger axis step), `None` when the goal's subject
/// is gone.
fn goal_distance(world: &World, avatar: u16, goal: &Goal) -> Option<u32> {
    let here = world.figure(avatar)?.cell;
    let at = order::goal_cell(world, goal)?;
    Some(u32::from(here.x.abs_diff(at.x).max(here.y.abs_diff(at.y))))
}

/// Progress extends the goal's deadline (the rule of the headless walker, `sf-walk`): every new
/// minimum distance pushes the deadline `GOAL_LIMIT` ticks out from `tick`, so a long walk that
/// is still closing in is not cut off; a goal the avatar stops approaching, or whose subject is
/// gone (`distance` `None`), keeps its deadline and times out as before.
fn extend_on_progress(active: &mut Active, distance: Option<u32>, tick: u64) {
    if let Some(distance) = distance {
        if active.best_distance.is_none_or(|best| distance < best) {
            active.best_distance = Some(distance);
            active.deadline = tick + GOAL_LIMIT;
        }
    }
}

/// The campaign player's planner and tactics, driven by the game window.
pub struct AutoPlayer {
    avatar: u16,
    chooser: Chooser,
    tactics: HeroTactics,
    chests: Vec<plan::Chest>,
    active: Option<Active>,
    last_quests: BTreeMap<u32, u32>,
    /// How often each answer was taken at a choice (the walker's least-taken policy).
    taken: BTreeMap<(u32, Vec<u32>, u32), u32>,
    /// Dialogs that opened (the app increments this on `DialogStarted`).
    dialogs: usize,
    /// Whether a dialog window was open at the last decision (edge detection).
    dialog_open: bool,
    /// The last note (for the log).
    pub last_note: String,
}

impl AutoPlayer {
    /// A player for `avatar` with the map's chests (the app's own chest list).
    pub fn new(avatar: u16, chests: Vec<plan::Chest>) -> AutoPlayer {
        AutoPlayer {
            avatar,
            chooser: Chooser::new(),
            tactics: HeroTactics::new(),
            chests,
            active: None,
            last_quests: BTreeMap::new(),
            taken: BTreeMap::new(),
            dialogs: 0,
            dialog_open: false,
            last_note: String::new(),
        }
    }

    /// Observe whether the dialog window is open; a rising edge counts as a dialog opened (the
    /// window's own dialog controller opens it on `DialogStarted`).
    pub fn observe_dialog(&mut self, open: bool) {
        if open && !self.dialog_open {
            self.dialogs += 1;
        }
        self.dialog_open = open;
    }

    pub fn casts(&self) -> u32 {
        self.tactics.casts
    }

    pub fn retreats(&self) -> u32 {
        self.tactics.retreats
    }

    /// One planner decision (every [`DECIDE_EVERY`] ticks): drop a finished goal, choose the next
    /// from the script state and order it, then run the hero's own tactics.
    pub fn decide(
        &mut self,
        world: &mut World,
        model: &Model,
        quests: &BTreeMap<u32, u32>,
        avatar: u16,
    ) {
        self.avatar = avatar;
        // The AI has no post-mortem screen: it asks for the respawn as the walker does
        // (CAMPAIGN-01-16), so a death does not end the recording.
        if let Some(f) = world.figure(avatar) {
            if f.has_flag(sf_game::figure::figure_flags::DEAD) {
                world.request_respawn(f.owner);
            } else if f.has_flag(sf_game::figure::figure_flags::RESERVED_ONLY) {
                // It waits inside its bindstone (CAMPAIGN-01-16c): nothing to decide yet.
                return;
            }
        }
        if *quests != self.last_quests {
            self.last_quests = quests.clone();
            self.chooser.note_epoch();
        }
        if let Some(a) = self.active.as_mut() {
            let distance = goal_distance(world, avatar, &a.goal);
            extend_on_progress(a, distance, world.tick);
        }
        if let Some(a) = &self.active {
            if self.done(world, a) || world.tick >= a.deadline {
                self.active = None;
            }
        }
        if self.active.is_none() {
            if let Some(c) = self
                .chooser
                .choose(world, avatar, model, &self.chests, true)
            {
                self.last_note = format!("goal: {}", c.goal.describe());
                self.active = Some(Active {
                    goal: c.goal,
                    deadline: world.tick + GOAL_LIMIT,
                    last_order: 0,
                    dialogs_before: self.dialogs,
                    best_distance: None,
                });
            }
        }
        if let Some(a) = self.active.as_mut() {
            if a.last_order == 0 || world.tick >= a.last_order + REORDER_EVERY {
                let goal = a.goal.clone();
                order::order_goal(world, avatar, &goal);
                a.last_order = world.tick.max(1);
            }
        }
        // A chest the avatar has walked to is opened through the sim's own command, as in the
        // headless walker; the goal then reads done (its store is empty).
        if let Some(handle) = self.active.as_ref().and_then(|a| match a.goal {
            Goal::Chest { handle, .. } => Some(handle),
            _ => None,
        }) {
            let _ = world.open_chest(avatar, handle);
        }
        let target = self.active.as_ref().and_then(|a| match &a.goal {
            Goal::Kill(slot) => Some(*slot),
            _ => None,
        });
        if let Some(note) = self.tactics.hero_step(world, avatar, target) {
            self.last_note = note;
        }
    }

    /// Whether a goal is reached (the headless walker's check, minus the object dialog, which the
    /// window's own dialog handles).
    fn done(&self, world: &World, a: &Active) -> bool {
        match &a.goal {
            Goal::Talk(_) => self.dialogs > a.dialogs_before,
            Goal::Reach { x, y, range } => world.figure(self.avatar).is_some_and(|f| {
                let (dx, dy) = (
                    u32::from(f.cell.x.abs_diff(*x)),
                    u32::from(f.cell.y.abs_diff(*y)),
                );
                dx * dx + dy * dy <= u32::from(*range) * u32::from(*range)
            }),
            Goal::Kill(slot) => world
                .figure(*slot)
                .is_none_or(|f| f.is_free() || f.has_flag(sf_game::figure::figure_flags::DEAD)),
            Goal::Loot(corpse) => world.loot.corpse_items(*corpse).is_empty(),
            Goal::Claim { object, .. } => {
                let owner = world.figure(self.avatar).map_or(0, |f| f.owner);
                world
                    .rts
                    .monuments
                    .get(object)
                    .is_some_and(|m| m.owner == owner)
            }
            Goal::Chest { handle, .. } => world
                .loot
                .chest_items(*handle)
                .is_none_or(<[u16]>::is_empty),
            // The walker's own rule (`sf_walk::MapRun::done`): the building is gone when the
            // table no longer holds it, and a portal goal is never "done" - the map change ends
            // the walk. These two arms were missing here after walk2-final added the goals, and
            // main did not build.
            Goal::Demolish { building, .. } => {
                world.buildings.iter().all(|(index, _)| index != *building)
            }
            Goal::Portal { .. } => false,
        }
    }

    /// Which offered answer to take: the least-taken at this choice, so repeated talks walk every
    /// branch (the headless walker's policy). Returns the option's index.
    pub fn choose_answer(&mut self, npc: u32, options: &[u32]) -> Option<usize> {
        if options.is_empty() {
            return None;
        }
        let key = |id: u32| (npc, options.to_vec(), id);
        let pick = *options
            .iter()
            .min_by_key(|id| self.taken.get(&key(**id)).copied().unwrap_or(0))?;
        *self.taken.entry(key(pick)).or_default() += 1;
        options.iter().position(|id| *id == pick)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active() -> Active {
        Active {
            goal: Goal::Reach {
                x: 0,
                y: 0,
                range: 0,
            },
            deadline: GOAL_LIMIT,
            last_order: 0,
            dialogs_before: 0,
            best_distance: None,
        }
    }

    #[test]
    fn a_walk_that_keeps_closing_in_is_not_cut_at_the_goal_limit() {
        let mut a = active();
        // 300 cells of approach, one cell per 10 ticks: the walk runs past GOAL_LIMIT (2400).
        let mut tick = 0;
        for i in 0..300u64 {
            tick = 10 * (i + 1);
            extend_on_progress(&mut a, Some(300 - i as u32), tick);
        }
        assert!(tick > GOAL_LIMIT, "the walk must outlast the budget");
        assert!(tick < a.deadline, "closing in keeps the deadline out");
        assert_eq!(a.deadline, tick + GOAL_LIMIT);
    }

    #[test]
    fn a_goal_the_avatar_stops_approaching_times_out() {
        let mut a = active();
        extend_on_progress(&mut a, Some(20), 10);
        assert_eq!(a.deadline, 10 + GOAL_LIMIT);
        // No new minimum (equal and further distances) leaves the deadline where it was.
        extend_on_progress(&mut a, Some(20), 500);
        extend_on_progress(&mut a, Some(25), 900);
        assert_eq!(a.deadline, 10 + GOAL_LIMIT);
        // At tick 2500 the stalled goal is past its deadline (2410), so decide drops it.
        assert!(2500 >= a.deadline, "the stalled goal is dropped");
    }

    #[test]
    fn a_goal_whose_subject_is_gone_gets_no_extension() {
        let mut a = active();
        extend_on_progress(&mut a, None, 100);
        assert_eq!(a.deadline, GOAL_LIMIT);
        assert_eq!(a.best_distance, None);
    }
}

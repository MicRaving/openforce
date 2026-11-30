// SPDX-License-Identifier: GPL-3.0-or-later
//! The job handlers that only re-arm a wait, and the idle tail of a masterless figure
//! (FIG-JOB-52, FIG-JOB-53).
//!
//! Two engine handlers share one body byte for byte (0x006E3FD0, job 108 AnimalIdle, and
//! 0x006E7C80, job 140 CheckBattleSleep): the wait is re-armed from the job table row of the
//! figure's *current* job, the animation length takes the same number, and the two sub-tick
//! remainders are cleared. Without it a loaded figure whose countdown was saved at 0 never
//! leaves the handler and stands frozen (`World::rearm_job`).
//!
//! The idle handler (0x006EEEB0, job 42) ends with a tail for a figure without an owner
//! (0x006DF1F0): among the ten entries of its own hate table, the nearest one whose aggro word is
//! not 0 and which is not farther than the figure's vision is turned to, and the job's WAR flag is
//! raised; with none the flag is cleared again (`World::masterless_facing_tail`).

use crate::job::job_flags;
use crate::path::heuristic;
use crate::visibility::{SPELL_LINE_FOG, SPELL_LINE_ILLUMINATE};
use crate::world::World;

/// The six siege units (`0x006B34D0`, the same list [`crate::visibility`] uses): their sight is
/// blended at the full-day light (0x006FE2F4).
const SIEGE_UNITS: [u16; 6] = [0x8BC, 0x8BE, 0x8BF, 0x8C4, 0x8C5, 0x8C9];
/// The vision the Fog line leaves (0x006FE2F4: `FUN_00704F50(vis, 3)` = min).
const FOG_VISION: u16 = 3;

impl World {
    /// Re-arm the current job's wait (0x006E3FD0 for job 108 AnimalIdle, 0x006E7C80 for job 140
    /// CheckBattleSleep, the same 79-byte body): the countdown and the animation length become the
    /// job table row of the figure's **current** job, and both sub-tick remainders go to 0. The
    /// handler draws no random extra - job 42's idle handler (0x006EEEB0) is the one that adds
    /// `rand() & 1` - and it changes no flag.
    ///
    /// The load path is why this matters: the engine's record carries the countdown, so a save
    /// written while a figure waited in 108 or 140 loads with that countdown; a 0 there runs the
    /// handler on the next tick and the re-arm is what stops the figure from standing on 0 for
    /// ever.
    pub(crate) fn rearm_job(&mut self, index: u16) {
        let Some(job) = self.figure(index).map(|f| f.job.id) else {
            return;
        };
        let dwell = self.jobs.dwell(job);
        if let Some(f) = self.figure_mut(index) {
            f.countdown = dwell;
            f.anim_length = dwell;
            f.countdown_carry = 0;
            f.anim_carry = 0;
        }
    }

    /// The last step of the idle handler for a figure without an owner (0x006DF1F0): the figure
    /// turns to the nearest figure of its own hate table that is no farther than its vision, and
    /// the current job's WAR flag goes up; when no entry qualifies the flag is cleared.
    ///
    /// The engine reads the radius from 0x006FE2F4: the race's day/night vision blended by the
    /// daylight the clock gives (0x0066D940 - the same number the sight pass uses), the full day
    /// for one of the six siege units and for a figure carrying an Illuminate effect, and 3 for a
    /// figure carrying Fog. The distance is the path search's octile estimate (the longer axis
    /// plus 13/32 of the shorter, 0x006CF558's form), and the pick is strictly nearer, so the
    /// first of two equal entries wins.
    pub(crate) fn masterless_facing_tail(&mut self, index: u16) {
        let Some(me) = self.figure(index) else {
            return;
        };
        // The idle handler skips the tail while a dialog is open on the figure (0x006EEEB0:
        // owner 0 and CUR_ACTIVE_DIALOG clear).
        if me.owner != 0
            || me.master != 0
            || me.has_flag(crate::figure::figure_flags::CUR_ACTIVE_DIALOG)
        {
            return;
        }
        let mine = me.cell;
        // The nearest entry whose aggro word is not 0, no farther than the vision. The engine
        // walks the ten entries in slot order and keeps a strictly nearer one. The radius is
        // computed only when a candidate is actually ranked (an idle turn with an empty hate
        // table skips both spell-table reads and the clock).
        let mut radius: Option<u32> = None;
        let mut best: Option<(u32, u16)> = None;
        for entry in me.hate.iter() {
            if entry.figure == 0 || entry.figure == index || entry.aggro == 0 {
                continue;
            }
            let Some(t) = self.figure(entry.figure) else {
                continue;
            };
            let d = heuristic(mine, t.cell);
            let vis = *radius.get_or_insert_with(|| u32::from(self.facing_vision(index)));
            if d > vis {
                continue;
            }
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, entry.figure));
            }
        }
        let toward = best.and_then(|(_, enemy)| {
            self.figure(enemy)
                .and_then(|t| crate::handlers::direction_toward(mine, t.cell))
        });
        let Some(f) = self.figure_mut(index) else {
            return;
        };
        match best {
            Some(_) => {
                f.job.flags |= job_flags::WAR;
                if let Some(d) = toward {
                    f.direction = d;
                }
            }
            None => f.job.flags &= !job_flags::WAR,
        }
    }

    /// The radius 0x006FE2F4 gives the masterless facing tail: the race's vision at the current
    /// daylight, made full-day by one of the six siege units or an Illuminate effect, and capped at
    /// 3 by Fog. 0 for a race the battle rules do not know (the sight pass reads it the same way).
    fn facing_vision(&self, index: u16) -> u16 {
        let Some(f) = self.figure(index) else {
            return 0;
        };
        let day =
            SIEGE_UNITS.contains(&f.unit_id) || self.has_spell_line(index, SPELL_LINE_ILLUMINATE);
        let light = if day {
            0x100
        } else {
            self.daylight().min(0x100)
        };
        let Some(rules) = self.battle.as_ref() else {
            return 0;
        };
        let vis = u16::from(rules.vis_range(f.race, light));
        if self.has_spell_line(index, SPELL_LINE_FOG) {
            vis.min(FOG_VISION)
        } else {
            vis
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
    use crate::figure::{Cell, Figure, HateEntry};
    use crate::job::{JobId, JobTable};
    use crate::map::MapGrid;
    use crate::savegame;

    const BEAST: u8 = 2;
    const PLAYER: u8 = 1;
    const PLAYER_OWNER: u16 = 1;

    fn jobs() -> JobTable {
        JobTable::from_millis(&[
            (JobId::WARRIOR_NOTHING, 500),
            (JobId::ANIMAL_IDLE, 2000),
            (JobId::CHECK_BATTLE_SLEEP, 500),
        ])
    }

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
        let mut w = World::new(MapGrid::flat(64), jobs());
        w.set_battle_rules(rules());
        w
    }

    fn hate(figure: u16, aggro: u16) -> HateEntry {
        HateEntry {
            figure,
            aggro,
            hate: 100,
        }
    }

    #[test]
    fn a_figure_at_job_108_re_arms_its_wait_from_the_table() {
        let mut w = world();
        w.insert(7, figure(0, BEAST, 20, 20));
        {
            let f = w.figure_mut(7).unwrap();
            f.job.id = JobId::ANIMAL_IDLE;
            f.countdown = 0;
            f.countdown_carry = 99;
            f.anim_length = 0;
            f.anim_carry = 77;
        }
        w.step(&mut crate::world::GridPlanner);
        let f = w.figure(7).unwrap();
        assert_eq!(f.job.id, JobId::ANIMAL_IDLE, "the handler changes no job");
        assert_eq!(f.countdown, 20, "J108 = 2000 ms = 20 ticks");
        assert_eq!(f.anim_length, 20);
        assert_eq!((f.countdown_carry, f.anim_carry), (0, 0));
    }

    #[test]
    fn a_figure_at_job_140_re_arms_its_wait_from_the_table() {
        let mut w = world();
        w.insert(7, figure(0, BEAST, 20, 20));
        {
            let f = w.figure_mut(7).unwrap();
            f.job.id = JobId::CHECK_BATTLE_SLEEP;
            f.countdown = 0;
            f.countdown_carry = 5;
        }
        w.step(&mut crate::world::GridPlanner);
        let f = w.figure(7).unwrap();
        assert_eq!(f.job.id, JobId::CHECK_BATTLE_SLEEP);
        assert_eq!(f.countdown, 5, "J140 = 500 ms = 5 ticks");
        assert_eq!(f.anim_length, 5);
        assert_eq!(f.countdown_carry, 0);
    }

    /// The audit's case: a save holds a figure in job 108 with a 0 countdown. The round trip keeps
    /// the record (the job and its counter are in the engine image), so only the handler can get
    /// the figure moving again - before this rule it stood on 0 for ever.
    #[test]
    fn a_saved_figure_at_job_108_re_arms_after_the_round_trip() {
        let mut a = world();
        a.insert(7, figure(0, BEAST, 20, 20));
        {
            let f = a.figure_mut(7).unwrap();
            f.job.id = JobId::ANIMAL_IDLE;
            f.countdown = 0;
        }
        let carry = savegame::Carry::empty();
        let bytes = savegame::collect_figures(&a, &carry).to_bytes().unwrap();
        let stream = savegame::FigureStream::parse(&bytes).unwrap();
        let mut b = world();
        b.insert(7, figure(0, BEAST, 20, 20));
        let restored = savegame::apply_figures(&mut b, stream).unwrap();
        assert!(restored.figures.contains_key(&7));
        let f = b.figure(7).unwrap();
        assert_eq!(
            f.job.id,
            JobId::ANIMAL_IDLE,
            "the job id came from the save"
        );
        assert_eq!(f.countdown, 0, "a save can hold the counter at 0");
        b.step(&mut crate::world::GridPlanner);
        assert_eq!(b.figure(7).unwrap().countdown, 20);
    }

    #[test]
    fn the_tail_turns_a_masterless_figure_to_its_nearest_hated_enemy() {
        let mut w = world();
        w.insert(4, figure(0, BEAST, 20, 20));
        w.insert(5, figure(PLAYER_OWNER, PLAYER, 26, 22));
        w.insert(6, figure(PLAYER_OWNER, PLAYER, 22, 24));
        {
            let f = w.figure_mut(4).unwrap();
            f.hate[0] = hate(5, 12_000);
            f.hate[1] = hate(6, 12_000);
            f.job.id = JobId::WARRIOR_NOTHING;
            f.countdown = 0;
        }
        w.step(&mut crate::world::GridPlanner);
        let f = w.figure(4).unwrap();
        assert!(f.job.flags & job_flags::WAR != 0, "the tail raises WAR");
        let expected = crate::handlers::direction_toward(Cell::new(20, 20), Cell::new(22, 24));
        assert_eq!(Some(f.direction), expected, "the nearer of 5 and 6");
    }

    #[test]
    fn the_tail_clears_the_war_flag_with_no_enemy_in_sight() {
        let mut w = world();
        w.insert(4, figure(0, BEAST, 20, 20));
        w.insert(5, figure(PLAYER_OWNER, PLAYER, 60, 60)); // out of the 12-cell vision
        {
            let f = w.figure_mut(4).unwrap();
            f.hate[0] = hate(5, 12_000);
            f.job.flags |= job_flags::WAR;
            f.job.id = JobId::WARRIOR_NOTHING;
            f.countdown = 0;
        }
        let before = w.figure(4).unwrap().direction;
        w.step(&mut crate::world::GridPlanner);
        let f = w.figure(4).unwrap();
        assert!(f.job.flags & job_flags::WAR == 0, "no candidate: WAR goes");
        assert_eq!(f.direction, before, "and the facing is left alone");
    }

    #[test]
    fn the_tail_ignores_an_entry_without_aggro_and_a_figures_own_slot() {
        let mut w = world();
        w.insert(4, figure(0, BEAST, 20, 20));
        w.insert(5, figure(PLAYER_OWNER, PLAYER, 21, 20));
        {
            let f = w.figure_mut(4).unwrap();
            f.hate[0] = hate(4, 12_000);
            f.hate[1] = hate(5, 0);
            f.job.id = JobId::WARRIOR_NOTHING;
            f.countdown = 0;
        }
        w.step(&mut crate::world::GridPlanner);
        assert!(w.figure(4).unwrap().job.flags & job_flags::WAR == 0);
    }

    #[test]
    fn an_owned_figure_keeps_its_facing() {
        let mut w = world();
        w.insert(4, figure(PLAYER_OWNER, PLAYER, 20, 20));
        w.insert(5, figure(0, BEAST, 22, 20));
        {
            let f = w.figure_mut(4).unwrap();
            f.hate[0] = hate(5, 12_000);
            f.job.id = JobId::WARRIOR_NOTHING;
            f.countdown = 0;
        }
        let before = w.figure(4).unwrap().direction;
        w.step(&mut crate::world::GridPlanner);
        assert_eq!(w.figure(4).unwrap().direction, before);
        assert!(w.figure(4).unwrap().job.flags & job_flags::WAR == 0);
    }

    /// The radius 0x006FE2F4 works out: the race row at the daylight, full day for one of the six
    /// siege units, full day under Illuminate and 3 under Fog.
    #[test]
    fn the_tail_radius_is_the_race_vision_with_the_two_effect_arms() {
        let mut w = world();
        w.insert(4, figure(0, BEAST, 20, 20));
        w.insert(5, figure(PLAYER_OWNER, PLAYER, 23, 20));
        assert_eq!(w.facing_vision(4), 12, "the beast's race row");
        w.figure_mut(4).unwrap().unit_id = 0x8BC;
        assert_eq!(w.facing_vision(4), 12, "a siege unit sees by full day");
        // Illuminate: the full-day light. Fog: 3 cells at most. Both lines go through
        // `has_spell_line` exactly as the sight pass reads them.
        w.figure_mut(4).unwrap().unit_id = 0;
        w.figure_mut(4).unwrap().hate[0] = hate(5, 12_000);
        w.figure_mut(4).unwrap().job.id = JobId::WARRIOR_NOTHING;
        w.figure_mut(4).unwrap().countdown = 0;
        w.handlers
            .spell_table
            .fixture_slot(4, 1, SPELL_LINE_ILLUMINATE);
        assert_eq!(w.facing_vision(4), 12, "Illuminate is the day row");
        w.handlers.spell_table.fixture_slot(4, 2, SPELL_LINE_FOG);
        assert_eq!(w.facing_vision(4), 3, "Fog caps at 3");
        // Three cells away is inside the Fog radius; the tail still turns.
        w.step(&mut crate::world::GridPlanner);
        assert!(w.figure(4).unwrap().job.flags & job_flags::WAR != 0);
        // Eight cells away is outside it.
        let mut far = world();
        far.insert(4, figure(0, BEAST, 20, 20));
        far.insert(5, figure(PLAYER_OWNER, PLAYER, 28, 20));
        far.figure_mut(4).unwrap().hate[0] = hate(5, 12_000);
        assert_eq!(far.facing_vision(4), 12);
        far.handlers.spell_table.fixture_slot(4, 1, SPELL_LINE_FOG);
        far.figure_mut(4).unwrap().job.id = JobId::WARRIOR_NOTHING;
        far.figure_mut(4).unwrap().countdown = 0;
        far.step(&mut crate::world::GridPlanner);
        assert!(far.figure(4).unwrap().job.flags & job_flags::WAR == 0);
    }
}

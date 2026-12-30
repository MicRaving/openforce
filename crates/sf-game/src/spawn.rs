// SPDX-License-Identifier: GPL-3.0-or-later
//! Creating and removing figures on a script's order (SCRIPT-01, `Spawn` and `Vanish`).
//!
//! Evidence [trace T-001]: a script spawn writes the new figures into the lowest free slots of the
//! figure table (the avatar took slot 167 at tick 2, the first spawn group slots 168..172), flags
//! them SPAWN (`0x40000000`) with NPC id 0, and places a group's units at the group's point and
//! then on its neighbours in a fixed order: the point, +x, +y, -x, -y, then the four diagonals
//! (+x+y, -x+y, -x-y, +x-y). A script vanish marks the figure DEAD and clears its NPC id.
//!
//! The figure is built from the unit table when the world has one (FIG-STAT-T2, `World::units`).
//! What this does not model yet: the spawn effect and the clan-to-owner mapping (every T-001
//! spawn was owner 0).

use std::collections::BTreeSet;

use crate::figure::{figure_flags, Cell, Figure};
use crate::world::World;

/// The figure table has this many slots to search (slot 0 is never used).
pub const FIGURE_SLOTS: u16 = 0x2000;

/// The flag a script spawn sets on the figures it creates.
pub const SPAWN_FLAG: u32 = 0x4000_0000;

/// The engine's `-1` sector argument: accept any non-zero walk sector.
pub const ANY_WALK_SECTOR: u16 = u16::MAX;

/// The unit the follow order's pair test exempts (0x006F9215 tests 0x006799A0 against 0x55D): the
/// cutscene companions of `P101` are this unit, so an order cannot be refused for them.
pub const FOLLOW_EXEMPT_UNIT: u16 = 0x55D;

/// The 0x005BE4D0 test: a used slot whose flag word has neither DEAD nor RESERVED_ONLY.
fn usable(f: &Figure) -> bool {
    !f.is_free() && f.flags & (figure_flags::DEAD | figure_flags::RESERVED_ONLY) == 0
}

/// The offsets a spawn group's units are placed at, in order; past the ninth unit the search
/// continues in square rings (not seen in T-001).
const PLACEMENT: [(i32, i32); 9] = [
    (0, 0),
    (1, 0),
    (0, 1),
    (-1, 0),
    (0, -1),
    (1, 1),
    (-1, 1),
    (-1, -1),
    (1, -1),
];

impl World {
    /// The lowest slot holding a live figure with this NPC id.
    pub fn find_npc(&self, npc_id: u32) -> Option<u16> {
        if npc_id == 0 {
            return None;
        }
        (1..FIGURE_SLOTS).find(|&i| {
            self.figure(i)
                .is_some_and(|f| !f.is_free() && f.npc_id == npc_id)
        })
    }

    /// The lowest slot that holds no figure or an unused one.
    pub fn free_slot(&self) -> Option<u16> {
        (1..FIGURE_SLOTS).find(|&i| self.figure(i).is_none_or(Figure::is_free))
    }

    /// Whether a live figure stands on `cell`.
    fn occupied(&self, cell: Cell) -> bool {
        (1..FIGURE_SLOTS).any(|i| {
            self.figure(i)
                .is_some_and(|f| !f.is_free() && !f.has_flag(figure_flags::DEAD) && f.cell == cell)
        })
    }

    /// The free-standing-place search 0x0074E9A0: the first cell of the engine's spiral table
    /// (0x006C1BA0) in the requested ring range that is mapped, has path bits, carries neither
    /// Figure (0x10) nor Work (0x100), and lies in `sector`. [`ANY_WALK_SECTOR`] accepts every
    /// non-zero sector, as the engine's `-1` argument does. `None` when no cell qualifies.
    pub fn free_standing_place(
        &self,
        centre: Cell,
        first_ring: u16,
        radius: u16,
        sector: u16,
    ) -> Option<Cell> {
        if first_ring > radius {
            return None;
        }
        let table = crate::spells::spiral();
        let ring_end = |ring: u16| {
            4usize
                .saturating_mul(usize::from(ring))
                .saturating_mul(usize::from(ring) + 1)
        };
        // The engine begins at the centre for ring 0, index 1 for ring 1, and at the last
        // entry of the minimum ring for every larger minimum (0x0074E9A0).
        let first = match first_ring {
            0 => 0,
            1 => 1,
            ring => ring_end(ring),
        };
        let last = ring_end(radius).min(table.len() - 1);
        if first > last {
            return None;
        }
        let occupied: BTreeSet<Cell> = self
            .figures()
            .filter(|(_, f)| {
                !f.is_free() && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
            })
            .map(|(_, f)| f.cell)
            .collect();
        let size = i32::from(self.grid.size());
        for &(dx, dy) in table.iter().take(last + 1).skip(first) {
            let (x, y) = (
                i32::from(centre.x) + i32::from(dx),
                i32::from(centre.y) + i32::from(dy),
            );
            if x < 0 || y < 0 || x >= size || y >= size {
                continue;
            }
            let cell = Cell::new(x as u16, y as u16);
            let Some(state) = self.grid.cell(cell) else {
                continue;
            };
            if state.path_bits == 0
                || state.flags & (crate::map::cell_flags::FIGURE | crate::map::cell_flags::WORK)
                    != 0
            {
                continue;
            }
            if sector == ANY_WALK_SECTOR {
                if state.sector == 0 {
                    continue;
                }
            } else if state.sector != sector {
                continue;
            }
            if occupied.contains(&cell) {
                continue;
            }
            return Some(cell);
        }
        None
    }

    /// The `k`-th standing place of a spawn group centred on `centre`: the first cell in the
    /// placement order that is walkable and free, skipping the ones earlier units of the group
    /// took (`taken`).
    pub fn spawn_cell(&self, centre: Cell, taken: &[Cell]) -> Option<Cell> {
        let candidates = PLACEMENT
            .iter()
            .copied()
            .chain((2..=4).flat_map(|ring: i32| {
                (-ring..=ring).flat_map(move |dy| {
                    (-ring..=ring)
                        .filter(move |dx| dx.abs().max(dy.abs()) == ring)
                        .map(move |dx| (dx, dy))
                })
            }));
        for (dx, dy) in candidates {
            let x = i32::from(centre.x) + dx;
            let y = i32::from(centre.y) + dy;
            let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
                continue;
            };
            let cell = Cell::new(x, y);
            let walkable = self.grid.cell(cell).is_some_and(|c| c.path_bits != 0);
            if walkable && !taken.contains(&cell) && !self.occupied(cell) {
                return Some(cell);
            }
        }
        None
    }

    /// Create a figure of `unit_id` at `cell` in the lowest free slot, flagged SPAWN.
    ///
    /// With the world's unit table ([`World::units`]) and a unit it knows, the figure is the one
    /// the engine creates for the unit (FIG-STAT-T2: creature row, worn items, level, weapon
    /// blocks) and stands idle with the battle check armed ([`World::start_idle`]), as a map
    /// placement does ([trace T-001] the patrols of ticks 35..40 and the RtsSpawn groups of
    /// ticks 63..65: every block, the equipment and both weapon blocks equal the engine's record,
    /// job 42 with `0xA0`). Without the table, or for a unit it lacks (unit 0, the avatar), the
    /// figure is bare: cell, unit, owner and the flag.
    pub fn spawn_figure(&mut self, unit_id: u16, cell: Cell, owner: u16) -> Option<u16> {
        let slot = self.free_slot()?;
        let built = self
            .units
            .as_ref()
            .and_then(|units| units.build_figure(unit_id, cell, owner, 0));
        let mut figure = built.unwrap_or_else(|| Figure {
            cell,
            destination: cell,
            unit_id,
            owner,
            ..Figure::default()
        });
        figure.flags |= SPAWN_FLAG;
        self.insert(slot, figure);
        // Every figure that comes into the world stands idle, with or without a unit row ([trace
        // T-001] every placed, spawned and avatar figure's first record is `42, 0xA0`), so its
        // job carries the engine's "no action" word (SAVE-01-T18).
        self.start_idle(slot);
        self.stat_figure_registered(owner);
        Some(slot)
    }

    /// A figure that has just come into the world stands idle, ready for the battle check:
    /// job 42 with `CHECK_BATTLE | RUN` and the idle dwell to wait ([trace T-001] every placed,
    /// spawned and avatar figure's first record is `42, 0xA0`, countdown 4; the countdown at
    /// creation is draft).
    pub fn start_idle(&mut self, slot: u16) {
        let dwell = self.jobs.dwell(crate::job::JobId::WARRIOR_NOTHING);
        if let Some(f) = self.figure_mut(slot) {
            f.job.id = crate::job::JobId::WARRIOR_NOTHING;
            f.job.flags = crate::job::job_flags::CHECK_BATTLE | crate::job::job_flags::RUN_MODE;
            f.job.pathing_mode = 1;
            f.job.walk_to = (f.cell.x, f.cell.y);
            // The engine's job reset writes "no action" (0xFFFF) into the action word of the
            // record's job (0x006C4E70, FIG-JOB-03): a figure that never took an order carries it,
            // and a save's record does too, so a world that left 0 loaded back the engine's word
            // and no longer equalled itself (SAVE-01-T18). A job that names an action keeps it.
            for job in [&mut f.job, &mut f.next_job, &mut f.previous_job] {
                if job.action_type == 0 && job.action_sub == 0 {
                    job.action_type = crate::figure::NO_ACTION;
                }
            }
            f.countdown = dwell;
            f.anim_length = dwell;
        }
    }

    /// `Follow` / `StopFollow` (command 0xFC1 -> 0x006FBBA0 -> 0x006B6D10): the figure's master
    /// becomes `master` and the FOLLOW flag is set; `None` (or the figure itself) clears both.
    /// The idle job then keeps the figure near its master (`World::follow_master`). A follow
    /// order first cancels the activity in force and the queued orders (0x006FBBA0 calls 0x006FA3CE
    /// before 0x006B6D10), so a figure that is hunting an enemy far from its master (job 39)
    /// falls idle and its idle turn walks it back (r70: it kept hunting before).
    ///
    /// A follow order is subject to the engine's validity test 0x006F9215 ([`follow_order_valid`]);
    /// a refused one changes nothing - not the master, not the job. A **stop** is not tested: the
    /// engine's 0x006FBBA0 reads the target only for `on != 0`, so `StopFollow` works on a figure
    /// whose target died. Returns whether the order was taken.
    ///
    /// [`follow_order_valid`]: World::follow_order_valid
    pub fn set_follow(&mut self, index: u16, master: Option<u16>) -> bool {
        // A target of 0 is "no target" in the action's own layout (`Target = 0` in many shipped
        // scripts, GdsActions.lua 100-127); the figure itself is a refused *order*, not a stop
        // (0x006F9215's `argument 1 != argument 2`), so it is left in for the test to refuse.
        let master = master.filter(|&m| m != 0);
        if let Some(m) = master {
            if !self.follow_order_valid(index, m) {
                return false;
            }
        }
        if master.is_some() && self.figure(index).is_some_and(|f| !f.is_free()) {
            // The cancel part of 0x006FBBA0/0x006FA3CE: it empties the base point (SCRIPT-01-B3).
            self.order_stop(index);
        }
        let Some(f) = self.figure_mut(index) else {
            return false;
        };
        match master {
            Some(m) => {
                f.master = m;
                f.flags |= figure_flags::FOLLOW;
            }
            None => {
                f.master = 0;
                f.flags &= !figure_flags::FOLLOW;
            }
        }
        true
    }

    /// The follow order's validity test (0x006F9215, SCRIPT-01-101): may `index` be
    /// ordered to follow `target`? In the body's order:
    ///
    /// 1. neither figure is dead/reserved (0x005BE4D0: slot used, flags 0x0A clear);
    /// 2. a nameless target that is not the avatar is refused when the owner words differ
    ///    (0x006B2A70, 0x00679DA0, 0x00679530);
    /// 3. two figures of **different clans** (player byte `+0x14E`, 0x00678D30) are refused, and
    ///    so is a hostile pair: 0x006FE953 (relation race of the follower against the target > 0)
    ///    and 0x006FEBA4 (that relation == 0, the neutral arm) must both fail for a refusal - a
    ///    friendly pair passes, an enemy pair fails both. Unit 0x55D escapes the pair test (the
    ///    cutscene companions);
    /// 4. a pet/summon (kind 12) may not follow, and neither may a figure itself.
    ///
    /// Our follow validity does not read the recall bit (mask 4 of `+0x131`). Every claimed player
    /// slot has mask 4 set (`0x006A17B0`); the third-person steering clears it while in the close-up
    /// (`0x00A34E50(1)` -> `0x006A09B0` -> message `0xFA7` -> `0x00756DB0`) and sets it again when
    /// steering goes off (`0xFA8` -> `0x00756E80`, CAM-01-17), so the engine refuses an avatar
    /// follow outside the close-up.
    pub fn follow_order_valid(&self, index: u16, target: u16) -> bool {
        let (Some(me), Some(t)) = (self.figure(index), self.figure(target)) else {
            return false;
        };
        if !usable(me) || !usable(t) {
            return false;
        }
        if me.job.task == crate::figure::KIND_PET || index == target {
            return false;
        }
        // 2. The nameless target of another owner.
        if t.npc_id == 0 && t.job.task != crate::figure::KIND_AVATAR && me.owner != t.owner {
            return false;
        }
        // 3. The pair test: a different clan refuses outright; otherwise the two friendly looks
        // must not both fail, and the cutscene-companion unit is exempt.
        let both_owned = me.owner != 0 && t.owner != 0;
        if both_owned && me.owner != t.owner && self.clan_of(me.owner) != self.clan_of(t.owner) {
            return false;
        }
        if self.engine_unit(me.unit_id) == FOLLOW_EXEMPT_UNIT {
            return true;
        }
        let relation = self
            .battle
            .as_ref()
            .map(|rules| rules.relation(self.relation_race_of(me), self.relation_race_of(t)));
        match relation {
            // 0x006FE953: friendly when the relation is positive.
            Some(v) if v > 0 => true,
            // 0x006FEBA4: the neutral arm answers true for a relation of exactly 0.
            Some(0) => true,
            // No battle rules (a fixture without the race matrix): the owner words decide, as
            // `enemies` does.
            None => me.owner == t.owner,
            Some(_) => false,
        }
    }

    /// Forget the figure's fights (0x006FAC2D, 0x006AE7D0): its own hate table is emptied and
    /// its AGGROED flag cleared, and it leaves every other figure's hate table; a figure whose
    /// table held nothing else loses its AGGROED flag too.
    pub fn forget_hate(&mut self, index: u16) {
        for (i, f) in self.figures_mut_indexed() {
            if i == index {
                f.hate = Default::default();
                f.flags &= !figure_flags::AGGROED;
                continue;
            }
            let mut held = false;
            let mut others = false;
            for entry in &mut f.hate {
                if entry.figure == 0 {
                    continue;
                }
                if entry.figure == index {
                    *entry = Default::default();
                    held = true;
                } else {
                    others = true;
                }
            }
            if held && !others {
                f.flags &= !figure_flags::AGGROED;
            }
        }
    }

    /// `SetNoFightFlagTrue/False` (`CGdsFigureSetVIP`, command 0xFF9 -> 0x006FCF14): the figure
    /// forgets its fights and gets or loses the VIP flag (`figure_flags::VIP`), which the sight
    /// pass skips.
    pub fn set_vip(&mut self, index: u16, on: bool) {
        if self.figure(index).is_none_or(Figure::is_free) {
            return;
        }
        self.forget_hate(index);
        if let Some(f) = self.figure_mut(index) {
            if on {
                f.flags |= figure_flags::VIP;
            } else {
                f.flags &= !figure_flags::VIP;
            }
        }
    }

    /// `ChangeRace{Race}` (command 0xFDD -> 0x006FCC35): the race byte changes, the figure
    /// forgets its fights both ways, and it is re-registered in the player's population counts.
    ///
    /// Read (round 26, script26): the command is `0x00726E40(slot)` (remove, with the **old** race
    /// still on the record), `0x006B6DD0(race)` (the record byte at `+0x1A`), `0x00727F20(slot)`
    /// (add, with the **new** race), then the hate clear `0x006AE7D0` + `0x006FAC2D`. The two
    /// registrations are the army/worker count of RTS-01-108: the removal lowers the player's word
    /// for the old race, the add raises the one for the new race, so a soldier of race 1 that
    /// becomes race 6 leaves the light side's army and joins the dark side's - a figure whose new
    /// race is not a player race (0 or above 6) is counted in neither. The hate clear also clears
    /// the figure's AGGROED flag (0x006AE7D0 masks bit 0x4) and empties its ten hate slots; the
    /// registry of every other figure it left is not touched, but a figure that loses its only
    /// entry loses AGGROED (0x006FAC2D).
    ///
    /// Ours: `forget_hate` is exactly that clear; the counts are derived from the live figures
    /// (`World::army_count`/`worker_count`), so the re-registration needs no stored word and the
    /// rule is automatically right. Not modelled: nothing else - the command does no formation or
    /// battle set-up (the older note "the formation and battle set-up it also runs" was wrong).
    pub fn change_race(&mut self, index: u16, race: u8) {
        if self.figure(index).is_none_or(Figure::is_free) {
            return;
        }
        if let Some(f) = self.figure_mut(index) {
            f.race = race;
        }
        self.forget_hate(index);
    }

    /// The script API's faction setter (`CGdFigureToolBox.ChangeFaction`, 0x006F834F): writes the
    /// runtime record byte `+0x1FF` (stride 0x2B3) - the **clan** byte (save `+509`; runtime =
    /// save + 2, as the size word at runtime `+0x205` = save `+515`). The spawn constructor
    /// 0x008D3E00 reads the same byte as the clan a respawn gets, and `GetFaction` 0x0067EB03
    /// returns it. The engine takes the figure out of the spatial grid, writes the byte and puts
    /// it back; this world's queries read the figures themselves, so the write is the whole
    /// change. (r63 wrote the unrelated save byte `+511`; r66 corrected it.)
    pub fn set_faction(&mut self, index: u16, faction: u8) {
        if self.figure(index).is_none_or(Figure::is_free) {
            return;
        }
        if let Some(f) = self.figure_mut(index) {
            f.clan = faction;
        }
    }

    /// `CGdsFigureSetHealth{NpcId, Hp, Mode}` (command 0xFF6 -> 0x006FCE00): mode 0 sets the
    /// current life to `hp` (the used word becomes `max - hp`); any other mode adds `hp` to the
    /// used word (a hit of `hp`). Words wrap at 16 bits as the engine's do.
    pub fn set_life(&mut self, index: u16, hp: u16, mode: u32) {
        let Some(f) = self.figure_mut(index) else {
            return;
        };
        if f.is_free() {
            return;
        }
        let life = &mut f.stats.life;
        life.used = if mode == 0 {
            life.max().wrapping_sub(hp)
        } else {
            life.used.wrapping_add(hp)
        };
    }

    /// A script vanish: the figure is taken out of the world without dying. It is flagged DEAD,
    /// loses its NPC id and goes straight to the release delay (job 105) that frees its slot,
    /// with no death and no corpse ([trace T-001] the 78 `_INIT` vanishes of tick 3: job 105,
    /// countdown 599 on the vanish tick, slot freed 600 ticks later). Nothing of it is drawn.
    pub fn vanish(&mut self, index: u16) {
        let release = match self.jobs.dwell(crate::loot::RELEASE_DELAY) {
            0 => 600,
            d => d,
        };
        if let Some(f) = self.figure_mut(index) {
            f.flags |= figure_flags::DEAD;
            f.npc_id = 0;
            f.job.id = crate::loot::RELEASE_DELAY;
            f.next_job = crate::job::JobRecord::default();
            f.master = 0;
            // The engine's figure pass counts the vanish tick down once more than ours (the
            // command arrives before the pass, the pump runs after it).
            f.countdown = release.saturating_sub(1);
            f.countdown_carry = 0;
            f.anim_length = release;
            f.anim_carry = 0;
        }
    }

    /// Whether the figure is out of the world for good: **vanished**, waiting for its slot to be
    /// freed (job 105 with the DEAD flag and no corpse pose). A script vanish leaves no corpse
    /// ([`World::vanish`]), so such a figure is not drawn. A **rotted or looted corpse** also
    /// enters job 105, but it keeps its rest pose ([`Figure::corpse`]) and is drawn through the
    /// release delay — the owner's round-35 finding: looting must not remove the corpse
    /// (CUTSCENE-01-11's draft for the rotted case, now settled).
    pub fn is_released(figure: &Figure) -> bool {
        figure.has_flag(figure_flags::DEAD)
            && figure.job.id == crate::loot::RELEASE_DELAY
            && figure.corpse.is_none()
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
    use crate::job::JobTable;
    use crate::map::MapGrid;

    fn world() -> World {
        let doc = sf_assets::DesDocument::parse(
            b"[JobData]
{
	J0 = 0
}
",
        )
        .unwrap();
        World::new(MapGrid::flat(32), JobTable::from_des(&doc).unwrap())
    }

    #[test]
    fn a_group_is_placed_on_the_point_then_its_neighbours() {
        let mut w = world();
        let centre = Cell::new(10, 10);
        let mut taken = Vec::new();
        for _ in 0..5 {
            let cell = w.spawn_cell(centre, &taken).unwrap();
            w.spawn_figure(476, cell, 0).unwrap();
            taken.push(cell);
        }
        assert_eq!(
            taken,
            vec![
                Cell::new(10, 10),
                Cell::new(11, 10),
                Cell::new(10, 11),
                Cell::new(9, 10),
                Cell::new(10, 9)
            ]
        );
        assert_eq!(w.find_npc(0), None);
        assert_eq!(w.free_slot(), Some(6));
    }

    #[test]
    fn free_standing_place_uses_the_spiral_sector_and_cell_blockers() {
        let mut w = world();
        let centre = Cell::new(10, 10);
        let sector = w.grid.sector(centre);
        let work = Cell::new(11, 10);
        let state = w.grid.cell(work).unwrap();
        w.grid.set_dynamic(
            work,
            state.flags | crate::map::cell_flags::WORK,
            state.sector,
            state.path_bits,
        );
        w.spawn_figure(476, Cell::new(10, 11), 0).unwrap();
        let other_sector = Cell::new(9, 10);
        let mut state = w.grid.cell(other_sector).copied().unwrap();
        state.sector = sector.wrapping_add(1);
        w.grid
            .set_dynamic(other_sector, state.flags, state.sector, state.path_bits);

        // Ring 1 is +x, +y, -x, -y. Work, the live figure and the foreign sector refuse the
        // first three; the original search takes -y.
        assert_eq!(
            w.free_standing_place(centre, 1, 1, sector),
            Some(Cell::new(10, 9))
        );
        // The engine's -1 sector argument accepts any non-zero sector, so -x qualifies there.
        assert_eq!(
            w.free_standing_place(centre, 1, 1, crate::spawn::ANY_WALK_SECTOR),
            Some(other_sector)
        );

        let last = Cell::new(10, 9);
        let state = w.grid.cell(last).unwrap();
        w.grid.set_dynamic(
            last,
            state.flags | crate::map::cell_flags::FIGURE,
            state.sector,
            state.path_bits,
        );
        assert_eq!(
            w.free_standing_place(centre, 1, 1, sector),
            Some(Cell::new(11, 11))
        );
    }

    #[test]
    fn vanish_kills_and_clears_the_npc_id() {
        let mut w = world();
        let slot = w.spawn_figure(5, Cell::new(3, 3), 0).unwrap();
        w.figure_mut(slot).unwrap().npc_id = 77;
        assert_eq!(w.find_npc(77), Some(slot));
        w.vanish(slot);
        assert_eq!(w.find_npc(77), None);
        assert!(w.figure(slot).unwrap().has_flag(figure_flags::DEAD));
    }

    /// SCRIPT-01-101: the follow order's validity test (0x006F9215) refuses a pair of
    /// different owners without battle rules, a dead follower or target, a pet, and a figure
    /// following itself - and a refused order changes nothing.
    #[test]
    fn a_follow_order_runs_the_engine_validity_test() {
        let mut w = world();
        let mine = w.spawn_figure(476, Cell::new(3, 3), 1).unwrap();
        let same_side = w.spawn_figure(476, Cell::new(5, 3), 1).unwrap();
        let other_side = w.spawn_figure(476, Cell::new(6, 3), 2).unwrap();
        let nameless_of_my_side = w.spawn_figure(476, Cell::new(7, 3), 1).unwrap();

        // The same owner: taken, master and FOLLOW written.
        assert!(w.set_follow(mine, Some(same_side)));
        assert_eq!(w.figure(mine).unwrap().master, same_side);
        assert!(w.figure(mine).unwrap().has_flag(figure_flags::FOLLOW));

        // Another owner's figure: refused and the state it had stays.
        assert!(!w.set_follow(mine, Some(other_side)));
        assert_eq!(w.figure(mine).unwrap().master, same_side);

        // A nameless figure of another owner is refused by the target's own arm.
        assert!(!w.follow_order_valid(mine, other_side));
        assert!(w.follow_order_valid(mine, nameless_of_my_side));

        // Itself: refused (the Lua wrapper asserts it too, but a mod may reach the class).
        assert!(!w.set_follow(mine, Some(mine)));

        // A dead target: refused (0x005BE4D0).
        w.figure_mut(nameless_of_my_side).unwrap().flags |= figure_flags::DEAD;
        assert!(!w.set_follow(mine, Some(nameless_of_my_side)));

        // A pet (kind 12) may not be made a follower (0x006798C0).
        w.figure_mut(mine).unwrap().job.task = crate::figure::KIND_PET;
        assert!(!w.set_follow(mine, Some(same_side)));
        assert_eq!(w.figure(mine).unwrap().master, same_side);
    }

    /// SCRIPT-01-104 (0x006FCC35's body, round 26): `ChangeRace` re-registers the
    /// figure in the population counts - the remove runs with the old race, the add with the new
    /// (RTS-01-108). Ours derives both counts from the live figures, so a soldier that changes from
    /// race 1 to 6 leaves the light side's army and joins the dark side's, and one whose new race is
    /// no player race is counted nowhere.
    #[test]
    fn a_race_change_moves_the_figure_between_the_army_counts() {
        let mut w = world();
        let mut soldier = Figure {
            owner: 1,
            unit_id: 476,
            ..Figure::default()
        };
        soldier.job.task = crate::figure::KIND_UNIT;
        soldier.race = 1;
        let slot = w.free_slot().unwrap();
        w.insert(slot, soldier);
        let (light, dark) = (w.army_count(1, 0), w.army_count(1, 1));
        assert_eq!(
            (light, dark),
            (1, 0),
            "a race-1 soldier is in the light army"
        );
        w.change_race(slot, 6);
        assert_eq!(
            (w.army_count(1, 0), w.army_count(1, 1)),
            (0, 1),
            "after the change it is in the dark army, not the light one"
        );
        // A race that is no player race counts in neither side.
        w.change_race(slot, 152);
        assert_eq!((w.army_count(1, 0), w.army_count(1, 1)), (0, 0));
    }

    /// SCRIPT-01-101: a **stop** is not tested (0x006FBBA0 reads the target only for
    /// `on != 0`), so a follower whose master died still stops.
    #[test]
    fn a_stop_follow_needs_no_live_target() {
        let mut w = world();
        let follower = w.spawn_figure(476, Cell::new(3, 3), 1).unwrap();
        let master = w.spawn_figure(476, Cell::new(5, 3), 1).unwrap();
        assert!(w.set_follow(follower, Some(master)));
        w.figure_mut(master).unwrap().flags |= figure_flags::DEAD;
        assert!(!w.follow_order_valid(follower, master));
        assert!(w.set_follow(follower, None));
        assert_eq!(w.figure(follower).unwrap().master, 0);
        assert!(!w.figure(follower).unwrap().has_flag(figure_flags::FOLLOW));
    }
}

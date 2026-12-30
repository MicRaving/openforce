// SPDX-License-Identifier: GPL-3.0-or-later
//! Buildings under attack: the blows land, the life falls, the building falls (COMBAT-01-14,
//! RTS-01-32).
//!
//! The damage path is the engine's `0x006D6D80` (the deal-damage-onto-building step of the
//! swing): the amount comes off the record's current life (save record `@13 health_current`,
//! the word construction raises), clamped at 0; a building whose life reached 0 falls at once
//! (`CGdBuildingToolBox::CrushBuilding`, 0x006D85E0): its workers are thrown out, the tower's
//! archer is released, an unfinished building refunds 90 % of its unpaid cost, and the record
//! stays for [`TEARDOWN_DELAY`] ticks before the footprint is cleared and the slot freed
//! (0x006DAA30). The record keeps its owner word through that window (the fall never writes it),
//! so the script table and a save's chunk `0x0A` list the ruin until the teardown, as the
//! engine's do (RTS-01-32/-105, SAVE-01-T56).

use std::collections::BTreeMap;

use crate::figure::figure_flags;
use crate::rts::construction::building_flags;
use crate::rts::goods::side_of_race;
use crate::rts::RtsEvent;

/// Ticks between the fall and the teardown (0x006D85E0 -> 0x006C8530 with 0x3C = 60: the sink
/// window of RTS-01-22's destruction rule).
pub const TEARDOWN_DELAY: u64 = 60;

/// How much of the not-yet-paid cost an unfinished building gives back (0x006D85E0: the cost
/// times 0x5A = 90, times the missing work share, floored to a multiple of ten).
pub const REFUND_PERCENT: u32 = 90;

/// What one cost entry of an unfinished building gives back at `progress` percent done
/// (0x006D85E0's cost loop): `cost * 90 / 100 * (100 - progress) / 100`, cut to its low byte
/// (0x006D887F `movzx ecx, al`) and only then floored to a multiple of ten in a byte.
fn refund(cost: u16, progress: u32) -> u32 {
    let share = u32::from(cost) * REFUND_PERCENT / 100 * 100u32.saturating_sub(progress) / 100;
    (share & 0xFF) / 10 * 10
}

/// The falling buildings: when their teardown may run.
pub type Falling = BTreeMap<u16, u64>;

impl crate::world::World {
    /// Apply `amount` of damage to a building (0x006D6D80's application): a building without
    /// life takes nothing; the life word falls, clamped at 0, and a building that reached 0
    /// falls at once.
    pub(crate) fn damage_building(&mut self, building: u16, amount: u16) {
        let Some(rec) = self.rts.records.get_mut(&building) else {
            return;
        };
        if rec.health == 0 {
            return;
        }
        rec.health = rec.health.saturating_sub(amount);
        if rec.health == 0 {
            self.crush_building(building);
        }
    }

    /// The fall (0x006D85E0, `CrushBuilding`): the workers out, the tower archer released, an
    /// unfinished building's cost partly back, and the teardown scheduled. The record keeps its
    /// owner word (the fall never writes it): the script table and a save's `0x0A` list the ruin
    /// until the teardown frees the record (0x006DAA30, RTS-01-105).
    pub(crate) fn crush_building(&mut self, building: u16) {
        let Some((kind, cell)) = self.rts.records.get(&building).map(|r| (r.kind, r.cell)) else {
            return;
        };
        let Some(player) = self.fell_building(building) else {
            return;
        };
        // Its owner's "buildings lost" (0x0074CAB0, in the damage path 0x006D6D80).
        self.stat_building_fell(player);
        self.rts.fallen_count = self.rts.fallen_count.saturating_add(1);
        self.rts.events.push(RtsEvent::Fallen {
            player,
            building,
            kind,
            cell,
        });
    }

    /// The fall itself, without the count of a loss: what an attack's fall (0x006D85E0) and the
    /// fall of a leaving player's base (0x006D8260, CAMPAIGN-01-24) share. Returns the owner,
    /// `None` when there is no such building.
    pub(crate) fn fell_building(&mut self, building: u16) -> Option<u16> {
        let rec = self.rts.records.get(&building)?;
        let (owner, kind, cell, race, complete) =
            (rec.owner, rec.kind, rec.cell, rec.race, rec.is_complete());
        // The fall takes the whole of the remaining life off first (0x006C6240 with the record's
        // current life word): a building ordered down by its owner stands at 0 like a shot one.
        // The refund below reads the progress, not the life.
        if let Some(rec) = self.rts.records.get_mut(&building) {
            rec.health = 0;
        }
        // The fall stops the building's own effect record first: its x-data key 0x16 holds the
        // mindbreaker's standing orb's id, and the fall stops it through 0x007549D0 -> 0x00754210
        // (EFFECT-02-10; RTS-01-116). Ours keys the record by its kind and cell - the narrower
        // stop, not `stop_at_cell`, so a spell's record on the same cell stays.
        let tick = self.tick;
        self.visual_effects
            .stop_kind_at_cell(crate::effects::kind::TOWER_MENTAL_IDLE, cell, tick);
        // The workers: every figure employed here is thrown out (the engine's free-list walk,
        // capped at 199 by its own assert); the tower archer goes the production way.
        let crew: Vec<u16> = self
            .figures()
            .filter(|(_, f)| f.building == building && !f.has_flag(figure_flags::DEAD))
            .map(|(i, _)| i)
            .collect();
        for w in crew {
            // The engine tests the figure's flag 0x20000 alone at the fall (0x006D85E0): the
            // bound unit it created (0x006D9290) never receives job 142 from that flag, and a
            // figure without the flag is only idled. (The shipped bound units also carry job
            // 142; the flag is the rule - RTS-01-116.)
            let tower = self
                .figure(w)
                .is_some_and(|f| f.flags & figure_flags::TOWER != 0);
            self.leave_workplace(w);
            // leave_workplace keeps a plain builder's and the archer's building word (both are
            // outside its civilian rule); the fall clears it for every one of them.
            if let Some(f) = self.figure_mut(w) {
                f.building = 0;
                f.good = 0;
                if tower {
                    f.flags &= !figure_flags::TOWER;
                }
            }
            if tower {
                // The archer goes with its tower: job 105 ReleaseDelay and the death clean-up
                // (0x006D85E0 -> 0x006F0EF0 with 0x69, then 0x006FF4DA), its slot freed when the
                // delay ends. It never stands on the ground and walks off (RTS-01-13).
                self.vanish(w);
            } else {
                self.civilian_idle(w);
            }
        }
        // The carriers on their way to this building as their store are in the same list (the
        // delivery walk attaches them, 0x006D6F00): each goes on to the next store or home, or
        // ends its job (0x006F0EF0 with job 3, no teardown; FIG-JOB-58).
        for w in self.carriers_to(building) {
            self.store_gone(w);
        }
        // An unfinished building gives back 90 % of the unpaid share (0x006D85E0's cost loop,
        // in tens as the engine's own add is).
        if !complete {
            if let Some(def) = self
                .rts
                .catalog
                .as_ref()
                .and_then(|c| c.buildings.get(&kind).cloned())
            {
                // The same percent the record reports (`BuildingRecord::progress`): a record with
                // no work to do (build_max 0, a fault in the engine's divide) refunds nothing.
                let progress = self
                    .rts
                    .records
                    .get(&building)
                    .map(|r| u32::from(r.progress()))
                    .unwrap_or(100);
                let side = side_of_race(race);
                for (good, cost) in &def.cost {
                    let back = refund(*cost, progress);
                    if back > 0 {
                        self.rts.stocks.get_mut(owner).add(side, *good, back);
                    }
                }
            }
        }
        // The record keeps its owner and its table row until the teardown (0x006D85E0 never
        // writes the owner word; 0x006DAA30 frees the record). The WORKING flag goes with the
        // workers that just left.
        if let Some(rec) = self.rts.records.get_mut(&building) {
            rec.flags &= !building_flags::WORKING;
        }
        self.rts
            .falling
            .insert(building, self.tick + TEARDOWN_DELAY);
        // A running upgrade on the fallen building loses its (pending) id (0x006d8260: the
        // fall removes it with 0x006a5080 and clears the countdown).
        if let Some(u) = self.rts.upgrading.remove(&building) {
            if let Some(list) = self.rts.upgrades.get_mut(&owner) {
                list.remove(&u.upgrade);
            }
        }
        Some(owner)
    }

    /// The teardown of a fallen building (0x006DAA30): the footprint is cleared, the path bits
    /// around it are redone, the anchor's building bit goes, the record and the script table's
    /// row go (the index is free for the next building).
    pub(crate) fn building_pass(&mut self) {
        let due: Vec<u16> = self
            .rts
            .falling
            .iter()
            .filter(|(_, at)| **at <= self.tick)
            .map(|(b, _)| *b)
            .collect();
        for building in due {
            self.rts.falling.remove(&building);
            let Some(rec) = self.rts.records.get(&building) else {
                continue;
            };
            let (kind, cell, angle) = (rec.kind, rec.cell, rec.angle);
            let cells: Vec<crate::figure::Cell> = self
                .building_cells(kind, angle)
                .into_iter()
                .filter_map(|(dx, dy, _)| {
                    let x = i32::from(cell.x) + dx;
                    let y = i32::from(cell.y) + dy;
                    Some(crate::figure::Cell::new(
                        u16::try_from(x).ok()?,
                        u16::try_from(y).ok()?,
                    ))
                })
                .collect();
            crate::footprint::remove_building(&mut self.grid, cell, &cells);
            let mut lo = cell;
            let mut hi = cell;
            for c in &cells {
                lo = crate::figure::Cell::new(lo.x.min(c.x), lo.y.min(c.y));
                hi = crate::figure::Cell::new(hi.x.max(c.x), hi.y.max(c.y));
            }
            self.blocking_changed(lo, hi);
            let owner = self.rts.records.get(&building).map_or(0, |r| r.owner);
            self.handlers.script.building_removed(building, owner, kind);
            self.rts.entry_claims.retain(|(b, _, _), _| *b != building);
            self.buildings.remove(building);
            self.rts.records.remove(&building);
        }
    }

    /// The player's destroy-building command (`0xFAD`, handler `0x00756430`, RTS-01-98): the
    /// engine's handler runs the fall (`CrushBuilding`, [`Self::crush_building`]) on the named
    /// building and nothing else - no refund of its own (a finished building gives nothing back;
    /// an unfinished one the fall's 90 % of the unpaid share), the crew out, the 60-tick sink.
    /// The engine's UI offers the button only on the player's own building; the sim handler
    /// does not test the owner, ours does (a peer's stray command must not raze another's
    /// building). `false` when the building is not the player's, is gone or is already falling.
    pub fn destroy_own_building(&mut self, player: u16, building: u16) -> bool {
        let lawful = self.rts.records.get(&building).is_some_and(|r| {
            r.owner == player && r.health > 0 && !self.rts.falling.contains_key(&building)
        });
        if lawful {
            self.crush_building(building);
        }
        lawful
    }

    /// Whether building `building` is a lawful attack target for the figure `figure`: it stands
    /// (health above 0), a **free attack entry** stands in the figure's sector (0x006D9EC0 over
    /// the 7-byte entry vector, RTS-01-123) and the engine's figure-building test 0x006DA2C0
    /// calls it hostile - the players' clan bytes differ, else the figure's relation race
    /// against the building's is negative ([`World::building_sides`]). The r68 own-owner rule
    /// still excludes the figure's own owner's building ([`World::own_building`]); a same-clan
    /// team-mate's building is friendly or hostile by its race. Without battle rules (a headless
    /// fixture) another owner holds it. An entry list the world does not know (a record with no
    /// vector and no footprint table) puts no cap on the building.
    pub fn building_attackable(&self, figure: u16, building: u16) -> bool {
        let Some(me) = self.figure(figure) else {
            return false;
        };
        let Some(record) = self.rts.records.get(&building) else {
            return false;
        };
        if record.health == 0 {
            return false;
        }
        // With the battle rules the engine's figure-building test 0x006DA2C0 decides: the
        // clans differ, or the same clan falls to the race relation; the r68 own-owner rule
        // still keeps the figure's own owner's building no target. Without rules (headless
        // fixtures) the owner word decides, as before.
        let hostile = if self.battle.is_some() {
            self.building_attack_hostile(figure, building)
        } else {
            record.owner != me.owner
        };
        hostile && self.entry_free_for(figure, building)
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
    use crate::figure::Figure;
    use crate::job::{job_flags, JobId, JobTable};
    use crate::map::MapGrid;
    use crate::rts::catalog::{BuildingDef, RtsCatalog};
    use crate::rts::task;

    #[test]
    fn the_refund_is_cut_to_a_byte_before_the_tens() {
        // 0x006D85E0: 100 * 90 / 100 * 100 / 100 = 90; half done 45 -> 40.
        assert_eq!(refund(100, 0), 90);
        assert_eq!(refund(100, 50), 40);
        assert_eq!(refund(100, 100), 0);
        // 300 * 90 / 100 = 270 = 0x10E -> 0x0E = 14 -> 10 (0x006D887F keeps the low byte).
        assert_eq!(refund(300, 0), 10);
    }
    use crate::rts::good;
    use crate::{Cell, World};

    const PLAYER: u16 = 1;

    fn world() -> World {
        let jobs = JobTable::from_millis(&[
            (JobId::WARRIOR_NOTHING, 500),
            (JobId::NOTHING, 500),
            (JobId::GOTO, 790),
            (JobId::WALK_TO_ATTACK_BUILDING, 790),
            (JobId::HIT_TARGET, 1300),
        ]);
        let mut world = World::new(MapGrid::flat(64), jobs);
        let mut catalog = RtsCatalog::default();
        catalog.buildings.insert(
            4,
            BuildingDef {
                id: 4,
                race: 1,
                life: 100,
                cost: vec![(good::WOOD, 40)],
                ..BuildingDef::default()
            },
        );
        world.rts.catalog = Some(std::sync::Arc::new(catalog));
        world
            .rts
            .stocks
            .get_mut(PLAYER)
            .add(side_of_race(1), good::WOOD, 200);
        world
    }

    /// A fighter with a fixed 3-damage weapon: strength 100 at level 1 gives a building blow of
    /// 3 (100 * 10 * 3 / 1000), so the roll needs no randomness.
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

    /// A hut of the catalog (type 4, life 100, cost 40 wood) placed at `cell` for the player.
    fn hut(world: &mut World, cell: Cell) -> u16 {
        world.place_building(PLAYER, 4, cell, 0, &[]).unwrap()
    }

    fn step_until(world: &mut World, ticks: u32, done: impl Fn(&World) -> bool) -> bool {
        let mut planner = crate::world::GridPlanner;
        for _ in 0..ticks {
            if done(world) {
                return true;
            }
            world.step(&mut planner);
        }
        done(world)
    }

    #[test]
    fn a_fallen_hut_counts_in_the_player_statistics() {
        let mut w = world();
        let b = hut(&mut w, Cell::new(30, 30));
        w.player_stats.building_attacker = 2;
        w.damage_building(b, 10);
        w.player_stats.building_attacker = 0;
        let mine = w.player_stats.get(PLAYER).cloned().unwrap_or_default();
        assert_eq!((mine.buildings_produced, mine.buildings_lost), (1, 1));
        let theirs = w.player_stats.get(2).cloned().unwrap_or_default();
        assert_eq!(theirs.buildings_destroyed, 1);
    }

    #[test]
    fn a_blow_takes_the_life_and_a_fallen_hut_is_gone_after_the_sink_window() {
        let mut w = world();
        let b = hut(&mut w, Cell::new(30, 30));
        // A placed building stands with 1 life of its 100 (RTS-01-10); the damage clamps.
        let health = w.rts.records.get(&b).unwrap().health;
        assert_eq!(health, 1);
        w.damage_building(b, 10);
        assert_eq!(w.rts.records.get(&b).unwrap().health, 0);
        // The fall: the record and its table row keep the owner until the teardown (0x006D85E0
        // never writes the owner word, RTS-01-105), the teardown is scheduled, the event is out.
        assert!(w.rts.falling.contains_key(&b));
        assert_eq!(
            w.rts.records.get(&b).unwrap().owner,
            PLAYER,
            "the ruin keeps its owner through the sink window"
        );
        assert!(
            w.buildings.get(b).is_some_and(|b| b.owner == PLAYER),
            "the script table lists the ruin through the sink window"
        );
        assert!(w
            .rts
            .events
            .iter()
            .any(|e| matches!(e, crate::rts::RtsEvent::Fallen { building, .. } if *building == b)));
        // A figure of another owner asks: a fallen hut is no target for it either.
        fighter(&mut w, 30, Cell::new(28, 30), PLAYER + 1);
        assert!(!w.building_attackable(30, b), "a fallen hut takes no blow");
        // More damage does nothing.
        w.damage_building(b, 10);
        assert_eq!(w.rts.records.get(&b).unwrap().health, 0);
        // 60 ticks later the record and the script row are gone and the index is free again.
        assert!(step_until(&mut w, 70, |w| !w.rts.records.contains_key(&b)));
        assert!(!w.rts.falling.contains_key(&b));
        assert_eq!(w.buildings.get(b), None);
        assert_eq!(hut(&mut w, Cell::new(30, 30)), b, "the index is reused");
    }

    #[test]
    fn an_incomplete_hut_gives_back_the_unpaid_share_of_its_cost() {
        let mut w = world();
        let b = hut(&mut w, Cell::new(30, 30));
        // The placement paid 40 wood; the hut is not complete (work 80 left of 80), so the fall
        // gives back 40 * 90/100 = 36, floored to tens: 30.
        let before = w.rts.stocks.get(PLAYER).amount(0, good::WOOD);
        w.damage_building(b, 1);
        assert_eq!(w.rts.stocks.get(PLAYER).amount(0, good::WOOD), before + 30);
    }

    #[test]
    fn an_owner_destroys_a_finished_building_with_no_refund_and_a_stranger_cannot() {
        // RTS-01-98: command 0xFAD runs the fall; a finished building pays nothing back.
        let mut w = world();
        let b = hut(&mut w, Cell::new(30, 30));
        if let Some(rec) = w.rts.records.get_mut(&b) {
            rec.flags |= building_flags::COMPLETE;
            rec.health = 100;
        }
        let before = w.rts.stocks.get(PLAYER).amount(0, good::WOOD);
        fighter(&mut w, 30, Cell::new(26, 30), PLAYER + 1);
        assert!(!w.destroy_own_building(PLAYER + 1, b), "not the caller's");
        assert!(w.building_attackable(30, b), "still standing");
        assert!(w.destroy_own_building(PLAYER, b));
        assert_eq!(w.rts.records.get(&b).unwrap().health, 0);
        assert!(w.rts.falling.contains_key(&b));
        assert_eq!(w.rts.stocks.get(PLAYER).amount(0, good::WOOD), before);
        assert!(!w.destroy_own_building(PLAYER, b), "already falling");
        assert!(step_until(&mut w, 70, |w| !w.rts.records.contains_key(&b)));
    }

    #[test]
    fn destroying_an_unfinished_site_gives_back_the_unpaid_share() {
        let mut w = world();
        let b = hut(&mut w, Cell::new(30, 30));
        let before = w.rts.stocks.get(PLAYER).amount(0, good::WOOD);
        assert!(w.destroy_own_building(PLAYER, b));
        assert_eq!(w.rts.stocks.get(PLAYER).amount(0, good::WOOD), before + 30);
    }

    #[test]
    fn a_record_with_no_work_to_do_refunds_nothing_on_the_fall() {
        // build_max 0 is the engine's divide-by-zero case (0x006D881C): the fall and the record's
        // own progress agree on it (done, so nothing comes back), and no refund is paid.
        let mut w = world();
        let b = hut(&mut w, Cell::new(30, 30));
        if let Some(rec) = w.rts.records.get_mut(&b) {
            rec.build_max = 0;
            rec.build_up = 0;
            rec.flags &= !building_flags::COMPLETE;
        }
        let before = w.rts.stocks.get(PLAYER).amount(0, good::WOOD);
        w.damage_building(b, 1);
        assert_eq!(w.rts.stocks.get(PLAYER).amount(0, good::WOOD), before);
    }

    #[test]
    fn a_fallen_huts_crew_is_thrown_out_and_the_archer_leaves_the_tower() {
        let mut w = world();
        let b = hut(&mut w, Cell::new(30, 30));
        // A builder employed at the site and a tower archer on top.
        let mut worker = Figure {
            owner: PLAYER,
            cell: Cell::new(31, 31),
            ..Figure::default()
        };
        worker.building = b;
        worker.job.id = JobId::NOTHING;
        w.insert(20, worker);
        let mut archer = Figure {
            owner: PLAYER,
            cell: Cell::new(30, 30),
            ..Figure::default()
        };
        archer.building = b;
        archer.job.task = task::WAR_TOWER;
        archer.flags |= figure_flags::TOWER;
        w.insert(21, archer);
        w.damage_building(b, 1);
        let crew_out = |w: &crate::World, index: u16| {
            w.figure(index).is_some_and(|f| {
                f.building == 0 && f.flags & figure_flags::TOWER == 0 && f.job.id == JobId::NOTHING
            })
        };
        assert!(crew_out(&w, 20), "the builder is a plain idle figure");
        // r68: the archer is not turned into a free idle figure (the earlier expectation, which
        // left a shooter walking about where its tower had stood): 0x006D85E0 gives it job 105
        // ReleaseDelay and the death clean-up, so it leaves the world with its tower.
        let archer = w.figure(21).unwrap();
        assert_eq!(archer.building, 0);
        assert_eq!(archer.flags & figure_flags::TOWER, 0, "off the tower");
        assert_eq!(archer.job.id, crate::loot::RELEASE_DELAY);
        assert!(
            crate::World::is_released(archer),
            "out of the world, its slot freed after the delay"
        );
    }

    #[test]
    fn the_fall_releases_a_bound_unit_by_its_tower_flag_alone() {
        // RTS-01-116: 0x006D85E0 tests the figure's flag 0x20000 alone. A bound unit with another
        // job is released with the building, and a figure carrying the war tower's job without
        // the flag is only idled (the flag is the rule; job 142 is what the shipped bound units
        // also carry, not the test).
        let mut w = world();
        let b = hut(&mut w, Cell::new(30, 30));
        let mut bound = Figure {
            owner: PLAYER,
            cell: Cell::new(31, 31),
            ..Figure::default()
        };
        bound.building = b;
        bound.job.task = task::WORKER;
        bound.flags |= figure_flags::TOWER;
        w.insert(22, bound);
        let mut wrongly_jobbed = Figure {
            owner: PLAYER,
            cell: Cell::new(30, 31),
            ..Figure::default()
        };
        wrongly_jobbed.building = b;
        wrongly_jobbed.job.task = task::WAR_TOWER;
        w.insert(23, wrongly_jobbed);
        w.damage_building(b, 1);
        let released = w.figure(22).unwrap();
        assert_eq!(released.building, 0);
        assert_eq!(released.flags & figure_flags::TOWER, 0, "off the tower");
        assert_eq!(released.job.id, crate::loot::RELEASE_DELAY);
        assert!(crate::World::is_released(released), "out of the world");
        let idled = w.figure(23).unwrap();
        assert_eq!(idled.building, 0);
        assert_eq!(idled.job.id, JobId::NOTHING, "no flag, no release");
        assert!(!crate::World::is_released(idled), "still in the world");
    }

    #[test]
    fn an_attack_order_walks_to_the_hut_and_strikes_it_down() {
        let mut w = world();
        let b = hut(&mut w, Cell::new(34, 30));
        // Another clan's fighter takes the player's hut down.
        fighter(&mut w, 9, Cell::new(30, 30), 2);
        assert!(w.building_attackable(9, b));
        assert_eq!(w.building_at(Cell::new(34, 30)), Some(b));
        assert!(w.order_attack_building(9, b));
        let next = w.figure(9).unwrap().next_job;
        assert_eq!(next.id, JobId::WALK_TO_ATTACK_BUILDING);
        assert_eq!(next.target.kind, 2);
        assert_eq!(next.target.index, b);
        // The access cell is a free neighbour of the hut's footprint nearest the fighter; the
        // tie goes to the lower cell.
        let at = Cell::new(next.walk_to.0, next.walk_to.1);
        assert_eq!(at, Cell::new(33, 29));
        // The walk (job 141) stops within the blow's reach of the access cell (the approach's
        // goal set, PATH-01-T4) and the blows begin (job 40 with the building target): 1 life
        // is gone with the first blow of 3, and the fall ends the fight.
        assert!(step_until(&mut w, 240, |w| w.figure(9).is_some_and(|f| f
            .job
            .id
            == JobId::HIT_TARGET
            && f.job.target.kind == 2)));
        let fell = step_until(&mut w, 240, |w| w.rts.records.get(&b).unwrap().health == 0);
        assert!(fell, "the hut fell under the blows");
        assert!(
            step_until(&mut w, 240, |w| w
                .figure(9)
                .is_some_and(|f| matches!(f.job.id, JobId::WARRIOR_NOTHING))),
            "the attacker idles at the cycle end"
        );
    }

    #[test]
    fn an_archer_does_not_start_the_building_blow_from_its_shot_range() {
        // The owner's finding (WP-r62): the avatar attacked a building in close combat from
        // ~10 m - some buildings have a far too large hit radius. The walk of a building order
        // filled the archer's shot band into the figure's range fields, and the 141 pre-check
        // took that band for the blow. The engine walks to the claimed entry cell and blows
        // from there (0x006E4240, COMBAT-01-14) - "the blow, even for a figure with a bow".
        let mut w = world();
        let b = hut(&mut w, Cell::new(34, 30));
        // Another clan's fighter: a player's own figure never attacks its own hut (r68,
        // `World::own_building`).
        fighter(&mut w, 9, Cell::new(26, 30), 2);
        // A bow: shot band 2..10, so the walk would read a reach of 10.
        if let Some(f) = w.figure_mut(9) {
            f.shoots = true;
            f.ranged = crate::figure::Weapon {
                min_damage: 2,
                max_damage: 4,
                min_range: 2,
                max_range: 10,
                speed: 100,
                kind: 16,
                material: 0,
            };
        }
        assert!(w.order_attack_building(9, b));
        assert!(step_until(&mut w, 40, |w| w
            .figure(9)
            .is_some_and(|f| f.job.id == JobId::WALK_TO_ATTACK_BUILDING)));
        // The blows (job 40 at the building) start only beside the access cell: the fighter
        // never swings from more than its blow band (1) away from it.
        let at = {
            let f = w.figure(9).unwrap();
            Cell::new(f.job.walk_to.0, f.job.walk_to.1)
        };
        assert!(step_until(&mut w, 400, |w| w.figure(9).is_some_and(|f| {
            f.job.id == JobId::HIT_TARGET && f.job.target.kind == 2
        })));
        let f = w.figure(9).unwrap();
        let d = f.cell.x.abs_diff(at.x).max(f.cell.y.abs_diff(at.y));
        assert!(
            u32::from(d) <= 1,
            "the blow starts at the access cell, not from {d} cells off ({at:?})"
        );
        assert!(
            step_until(&mut w, 240, |w| w.rts.records.get(&b).unwrap().health == 0),
            "the hut fell under the blows"
        );
    }

    #[test]
    fn an_order_at_a_standing_hut_of_ones_own_is_refused_by_nothing_but_the_sim_leaves_the_choice_to_the_click(
    ) {
        // The click-side rule (looting::classify) asks building_attackable; the order itself is
        // owner-agnostic, as the engine's command is (a script may order any attack).
        let mut w = world();
        let b = hut(&mut w, Cell::new(30, 30));
        fighter(&mut w, 9, Cell::new(26, 30), 2);
        fighter(&mut w, 10, Cell::new(34, 30), PLAYER);
        assert!(
            w.building_attackable(9, b),
            "another player's hut is a target"
        );
        assert!(!w.building_attackable(10, b), "one's own hut is not");
    }

    /// RTS-01-123: a building's attack slots are its entry cells (0x006D9EC0). A hut whose every
    /// entry another figure has claimed refuses the order; an entry outside the attacker's sector
    /// does not count. (Entries the world does not know - no vector, no footprint table - put no
    /// cap on the attack, which is why the other fixtures here still order their huts.)
    #[test]
    fn a_hut_with_every_entry_claimed_refuses_a_third_attacker() {
        let mut w = world();
        let b = hut(&mut w, Cell::new(30, 30));
        // The record's own 7-byte entry vector: a 4-byte head, `u16` count, `{x, y, side, 0, 0}`.
        let mut carried = vec![0u8; 4];
        carried.extend_from_slice(&2u16.to_le_bytes());
        for (x, y) in [(28u16, 30u16), (32, 30)] {
            carried.extend_from_slice(&x.to_le_bytes());
            carried.extend_from_slice(&y.to_le_bytes());
            carried.extend_from_slice(&[4, 0, 0]);
        }
        if let Some(rec) = w.rts.records.get_mut(&b) {
            rec.carried = carried;
        }
        // Two figures of the hut's owner claim both entries (0x006C84C0 writes the word); a claim
        // is live while its figure's job still names the building (0x006DA9C0's clearing).
        fighter(&mut w, 1, Cell::new(28, 28), PLAYER);
        fighter(&mut w, 2, Cell::new(32, 28), PLAYER);
        for slot in [1u16, 2] {
            if let Some(f) = w.figure_mut(slot) {
                f.job.target = crate::job::JobTarget {
                    kind: 2,
                    index: b,
                    x: 0,
                    y: 0,
                };
            }
        }
        assert_eq!(w.claim_entry(b, 1), Some(Cell::new(28, 30)));
        assert_eq!(w.claim_entry(b, 2), Some(Cell::new(32, 30)));
        // The third attacker of the other side is refused by the click test and the order.
        fighter(&mut w, 9, Cell::new(30, 26), 2);
        assert!(!w.building_attackable(9, b), "both entries are claimed");
        assert!(
            !w.order_attack_building(9, b),
            "the kind-2 arm's free-entry test refuses the order"
        );
        // One claimant leaves (0x006DA9C0 clears the word): the entry is free again.
        w.figure_mut(1).unwrap().job.target = crate::job::JobTarget::default();
        assert!(w.building_attackable(9, b));
        assert!(w.order_attack_building(9, b));
        // Entries in another sector than the attacker's do not count: an entry whose cell is in
        // sector 2 is no entry for a figure standing in sector 1.
        for c in [Cell::new(28, 30), Cell::new(32, 30)] {
            let (flags, path_bits) = w
                .grid
                .cell(c)
                .map_or((0, 0), |state| (state.flags, state.path_bits));
            w.grid.set_dynamic(c, flags, 2, path_bits);
        }
        assert!(
            !w.building_attackable(9, b),
            "no entry in the attacker's sector: 0x006D9EC0 finds none"
        );
    }
}

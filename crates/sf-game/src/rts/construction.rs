// SPDX-License-Identifier: GPL-3.0-or-later
//! Placing and constructing buildings (RTS-01-10..-13).
//!
//! The build command `0xFB3` (0x006FBE11) checks the site (0x006F9512: the required building
//! 0x006D8010, the footprint 0x006D7D30, the cost 0x006D7F60, a selected worker in the site's
//! sector), adds the building (0x006D6A80: cost paid, work = twice the cost, life 1, flags 2)
//! and sends the selected workers to build it (job 17). Each builder's stroke (job 18,
//! 0x006E4020) removes one unit of work and adds `life / work` to the life; at zero work the
//! building is complete (flag bit 0).

use crate::buildings::{Building, NO_OWNER};
use crate::direction::Direction;
use crate::effects::{kind as effect_kind, EffectAt};
use crate::figure::Cell;
use crate::footprint::mask_bits;
use crate::job::job_flags;
use crate::map::{cell_flags as cf, MapGrid};
use crate::rts::goods::side_of_race;
use crate::rts::objects::Resource;
use crate::rts::workers::{building_target, jobs};
use crate::rts::{task, RtsCatalog, RtsEvent};
use crate::world::World;

/// Building flag bits (record `@8`): 1 complete, 2 standing [T-001 saves: 3 complete, 2 under
/// construction].
/// Moved to `sf-view` (verbatim) and re-exported here.
pub use sf_view::building_flags;

/// The highest building index (0x006D6A80 searches 1..999).
pub const MAX_BUILDINGS: u16 = 999;

/// The norcaine mindbreaker's building kind (0x006D8DE0's case `0x67`): the tower that starts
/// `TowerMentalIdle` when it is done (EFFECT-02-10).
pub const MENTAL_TOWER: u8 = 0x67;

/// The work of a building in fast-build mode (0x006D6A80: one unit, times 2).
pub const FAST_BUILD_WORK: u16 = 2;

/// The builders a site can still take, given its crew `max_workers` (0: no cap known).
///
/// **The original's builder count is the building's entry cells (O5-21, rtsfix13-final).** The
/// builder's walk (job 17, `0x006E4240`) asks `0x006D9EC0` for the nearest entry cell of the
/// site's 7-byte entry vector (record `+0x1D`, RACE-01-10) that is in the figure's sector and
/// free of other figures, claims it (`0x006C84C0`) and walks there; with no such cell the figure
/// takes the completion exit (`0x006F0580`) and gives up. So an unfinished site holds as many
/// builders as it has free entry cells - a per-footprint number (`World::site_crew`: a crossbow
/// tower 6). The `+0x31`/`+0x32` counter (`MaxWorkers`, `0x006C6A80`) and the go-to-work
/// validator's capacity test (`0x006F9CB3`, behind the complete flag) bind a *finished* building's
/// workers only; the r66 and rtsfix12 readings that capped a site by `MaxWorkers`/`WorkerPlaces`
/// (a tower 1) were wrong, the owner counts 4 to 6 builders at a tower of the original.
pub fn site_room(builders: usize, max_workers: u8) -> usize {
    if max_workers == 0 {
        usize::MAX
    } else {
        usize::from(max_workers).saturating_sub(builders)
    }
}

/// The crew of a kind from its two 2029 columns - the fallback when no footprint is loaded
/// (headless fixtures): `MaxWorkers`, else `WorkerPlaces`. A finished building's worker count.
pub fn crew_of(max_workers: u8, worker_places: u8) -> u8 {
    if max_workers > 0 {
        max_workers
    } else {
        worker_places
    }
}

/// A building's full record (SAVE-01-13: the 52-byte record of chunk `0x0A`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildingRecord {
    pub cell: Cell,
    pub owner: u16,
    pub kind: u8,
    pub race: u8,
    pub flags: u8,
    /// Work left (`@9`).
    pub build_up: u16,
    /// The work it needs (`@11`).
    pub build_max: u16,
    /// Life (`@13`; complete: `life_max + 1`).
    pub health: u16,
    /// `@15`, raised with the life during construction.
    pub life_current_max: u16,
    /// The type's life (`@17`).
    pub life_max: u16,
    pub angle: u16,
    pub workers: u8,
    pub max_workers: u8,
    pub level: u8,
    /// The construction's carried life fraction (building x-data `0x0B`, 16.16).
    pub life_carry: u16,
    /// Record bytes the world does not model, kept for the save (`@19`, `@21`, the work-place
    /// list, `@37..@44`, `@48`, `@50`).
    pub carried: Vec<u8>,
}

impl BuildingRecord {
    pub fn is_complete(&self) -> bool {
        self.flags & building_flags::COMPLETE != 0
    }

    /// Construction progress in percent (0..=100).
    pub fn progress(&self) -> u8 {
        if self.is_complete() || self.build_max == 0 {
            return 100;
        }
        let done = u32::from(self.build_max.saturating_sub(self.build_up));
        (done * 100 / u32::from(self.build_max)) as u8
    }
}

/// Why a building cannot go there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceError {
    UnknownBuilding,
    MissingBuilding,
    Blocked,
    CannotAfford,
    NoBuilder,
    TableFull,
}

/// What a building's workers do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    /// A gathering chain from the building.
    Gather(Resource),
    /// Production for the army's goods, in a category of [`crate::rts::monument::producer_category`].
    Produce(u8),
    /// The hunters' chain (RTS-01-19).
    Hunt,
    /// The farmers' fields (RTS-01-23).
    Farm,
    /// The fishers' chain (RTS-01-24).
    Fish,
    /// The work inside a food store, a sawmill, a stonemason's hut or a smelter: one delivered
    /// load at a time (RTS-01-25, RTS-01-26).
    Refine,
    /// The cattle breeder's feeding (RTS-01-27).
    Breed,
    /// The elves' gatherer on the berry bushes (RTS-01-28).
    Berries,
    /// The shrine worker on the Aria and Lenya deposits (RTS-01-28).
    Shrine,
    /// The elves' forester: young trees on the farmable cells around the hut (RTS-01-29).
    Plant,
    /// The trolls' corpse collector: dead figures to food (RTS-01-30).
    Corpses,
    /// A workplace whose chain is not modelled: its workers idle as civilians. No building type
    /// in [`workplace`]'s table maps here today; the variant is the fallback the worker and
    /// placement code match on.
    Other,
}

/// A building type's work place: the figure kind its workers take, their first job and the
/// work (0x006EDA00, JobStartWorkAtBuilding, by building type).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Workplace {
    pub kind: u8,
    pub first_job: crate::job::JobId,
    pub work: Work,
}

/// The figure kinds of the production workers (0x006EDA00: 6, 22, 30).
pub const PRODUCER_KINDS: [u8; 3] = [6, 22, 30];

/// The work place of a building type (0x006EDA00) [trace T-001: woodcutter's hut 4 -> kind 3,
/// quarry 7 -> 4, mine 14 -> 5; hunting lodge 9 -> 14]. The economy rows (RTS-01-23..-30):
/// sawmills 5, 0x37 and the stonemasons 0x2E, 0x5A -> kind 7, job 44; cattle 6, 0x30, 0x42, 0x5D
/// -> 15, 134; food stores 8, 0x1A, 0x2F, 0x3F, 0x4F, 0x5B -> 24, 56; fishers 10, 0x41 -> 16, 95
/// (32 at 11); farms 12, 0x5C -> 26, 82; smelters 0xF, 0x34, 0x3E, 0x5E -> 23, 47; shrines 0x10,
/// 0x1B, 0x45, 99 -> 21, 52; the elves' gatherer 0x21 -> 25, 51; the forester 0x17 -> 27, 76; the
/// corpse collector 0x52 -> 29, 19.
pub fn workplace(building: u8) -> Option<Workplace> {
    use crate::job::JobId;
    let at = |kind: u8, job: u16, work: Work| {
        Some(Workplace {
            kind,
            first_job: JobId(job),
            work,
        })
    };
    match building {
        // Woodcutters (the elf master woodcutter is kind 18).
        0x18 => at(18, 23, Work::Gather(Resource::Tree)),
        4 | 0x1C | 0x3D | 0x4D => at(task::WOODCUTTER, 23, Work::Gather(Resource::Tree)),
        7 | 0x2C | 0x4E | 0x58 => at(task::STONECUTTER, 32, Work::Gather(Resource::Stone)),
        0x0E | 0x31 | 0x33 | 0x43 | 0x59 | 0x5F => {
            at(task::MINER, 112, Work::Gather(Resource::Iron))
        }
        0x1F => at(13, 126, Work::Hunt),
        9 | 0x1D | 0x40 | 0x50 => at(task::HUNTER, 126, Work::Hunt),
        0x22 | 0x35 | 0x44 | 0x4B | 0x53 | 0x60 => at(6, 119, Work::Produce(0)),
        0x11 | 0x24 | 0x46 | 100 => at(22, 62, Work::Produce(1)),
        0x89 => at(30, 28, Work::Produce(2)),
        5 | 0x37 | 0x5A | 0x2E => at(7, 44, Work::Refine),
        6 | 0x30 | 0x42 | 0x5D => at(15, 134, Work::Breed),
        8 | 0x1A | 0x2F | 0x3F | 0x4F | 0x5B => at(24, 56, Work::Refine),
        0x0B => at(32, 95, Work::Fish),
        0x0A | 0x41 => at(16, 95, Work::Fish),
        0x0C | 0x5C => at(26, 82, Work::Farm),
        0x0F | 0x34 | 0x3E | 0x5E => at(23, 47, Work::Refine),
        0x10 | 0x1B | 0x45 | 99 => at(21, 52, Work::Shrine),
        0x21 => at(25, 51, Work::Berries),
        0x17 => at(task::FORESTER, 76, Work::Plant),
        0x52 => at(task::CORPSE_COLLECTOR, 19, Work::Corpses),
        _ => None,
    }
}

/// The goods a building's gatherers bring in.
pub fn employer_resource(kind: u8) -> Option<Resource> {
    match workplace(kind)?.work {
        Work::Gather(r) => Some(r),
        _ => None,
    }
}

/// The unit a completed tower puts on its top (0x006D8DE0, by building type) [trace T-001:
/// crossbow tower 13 -> unit 833, kind 28, job 142]. The mindbreaker (103) also starts its
/// standing orb ([`World::complete_building`], EFFECT-02-10).
pub fn tower_unit(kind: u8) -> Option<u16> {
    Some(match kind {
        0x0D => 833,
        0x20 => 826,
        0x26 => 834,
        0x27 => 825,
        0x47 => 1167,
        0x54 => 1360,
        0x66 => 1358,
        0x67 => 1320,
        0x78 => 1666,
        0x7B => 985,
        0x7C => 1072,
        0x92 => 1163,
        0x93 => 1168,
        0x95 => 601,
        0x97 => 1309,
        0xA0 => 1361,
        0xA1 => 1362,
        0xA3 => 1370,
        0xA4 => 1394,
        0xA5 => 1409,
        0xA6 => 1410,
        0xA7 => 1511,
        0xA8 => 1582,
        0xA9 => 1647,
        0xAA => 1648,
        0xAC => 1853,
        0xB2 => 1927,
        0xD1..=0xD5 => 2486 + u16::from(kind - 0xD1),
        _ => return None,
    })
}

/// The headquarters level of a building type: 1 small, 2 medium, 3 large (0x006C73E0,
/// 0x006C7350, 0x006C72C0; the ids are [`crate::rts::monument::HEADQUARTERS`]), with the race
/// it belongs to. With the tables the factions' headquarters answer (FACTION-01: the shipped
/// trios plus each race-table row), so a faction's own headquarters stand in for each other.
fn headquarters_level(kind: u16, catalog: Option<&RtsCatalog>) -> Option<(u8, u8)> {
    let level_in = |race: u8, (s, m, l): (u8, u8, u8)| {
        [s, m, l]
            .iter()
            .position(|&h| u16::from(h) == kind)
            .map(|level| (race, level as u8 + 1))
    };
    match catalog {
        Some(c) => c
            .race_defs
            .values()
            .find_map(|d| level_in(d.race, d.headquarters)),
        None => crate::rts::monument::HEADQUARTERS
            .iter()
            .zip(1u8..)
            .find_map(|(&hq, race)| level_in(race, hq)),
    }
}

/// Whether a complete building of type `have` meets a requirement for type `need` (0x006D8010):
/// the same type, or a headquarters of the same race of at least the needed level.
fn same_requirement(have: u8, need: u16, catalog: Option<&RtsCatalog>) -> bool {
    if u16::from(have) == need {
        return true;
    }
    match (
        headquarters_level(need, catalog),
        headquarters_level(u16::from(have), catalog),
    ) {
        (Some((race, needed)), Some((own, level))) => race == own && level >= needed,
        _ => false,
    }
}

/// Recompute the path bits of the cells in a box (and its rim) after cells were blocked or
/// freed (MAP-01-08 on the changed part). Sectors are not relabelled (draft).
pub fn refresh_path_bits(grid: &mut MapGrid, lo: Cell, hi: Cell) {
    let x0 = lo.x.saturating_sub(1);
    let y0 = lo.y.saturating_sub(1);
    let x1 = hi.x.saturating_add(1).min(grid.size().saturating_sub(1));
    let y1 = hi.y.saturating_add(1).min(grid.size().saturating_sub(1));
    for y in y0..=y1 {
        for x in x0..=x1 {
            let here = Cell::new(x, y);
            let mut bits = 0u8;
            if grid.passable(here) {
                for d in 0..8 {
                    if here
                        .step(Direction::new(d))
                        .is_some_and(|n| grid.passable(n))
                    {
                        bits |= 1 << d;
                    }
                }
            }
            if let Some(c) = grid.cell(here).copied() {
                grid.set_dynamic(here, c.flags, c.sector, bits);
            }
        }
    }
}

impl World {
    /// The cells a building of `kind` at `angle` covers (solid and field), relative to the anchor.
    pub fn building_cells(&self, kind: u8, angle: u16) -> Vec<(i32, i32, u8)> {
        let Some(shape) = self
            .rts
            .footprints
            .as_ref()
            .and_then(|c| c.buildings.get(&kind))
            .filter(|s| s.valid)
        else {
            return vec![(0, 0, mask_bits::SOLID)];
        };
        shape
            .mask(angle)
            .cells()
            .filter(|(_, _, b)| *b & (mask_bits::SOLID | mask_bits::FIELD) != 0)
            .collect()
    }

    /// Whether the footprint fits (0x006D7D30): every cell inside the map's rim, not blocked,
    /// not part of a building, without an object, water, a shore or a work mark, in a sector,
    /// with all eight neighbours open (the path bits, RTS-01-129); and no gatherable
    /// object next to the anchor.
    pub fn site_free(&self, kind: u8, cell: Cell, angle: u16) -> bool {
        self.site_blocker(kind, cell, angle).is_none()
    }

    /// What keeps a building of `kind` from standing at `cell`, or `None` when the site is free
    /// (the test of [`World::site_free`], with the reason). A figure on the footprint is no
    /// reason: the engine's test never looks for one (RTS-01-91).
    pub fn site_blocker(&self, kind: u8, cell: Cell, angle: u16) -> Option<&'static str> {
        self.site_terrain_blocker(kind, cell, angle)
    }

    /// The first figure (slot) standing on the footprint of a building of `kind` at `cell`.
    pub fn site_figure_on(&self, kind: u8, cell: Cell, angle: u16) -> Option<u16> {
        let cells: Vec<Cell> = self
            .building_cells(kind, angle)
            .into_iter()
            .filter_map(|(dx, dy, _)| {
                Some(Cell::new(
                    u16::try_from(i32::from(cell.x) + dx).ok()?,
                    u16::try_from(i32::from(cell.y) + dy).ok()?,
                ))
            })
            .collect();
        self.figures()
            .find(|(_, f)| {
                !f.is_free()
                    && !f.has_flag(crate::figure::figure_flags::DEAD)
                    && cells.contains(&f.cell)
            })
            .map(|(slot, _)| slot)
    }

    /// [`World::site_blocker`] without the figures: what the ground, the objects and the
    /// neighbouring resources forbid.
    pub fn site_terrain_blocker(&self, kind: u8, cell: Cell, angle: u16) -> Option<&'static str> {
        let size = i32::from(self.grid.size());
        for (dx, dy, _) in self.building_cells(kind, angle) {
            let (x, y) = (i32::from(cell.x) + dx, i32::from(cell.y) + dy);
            if x <= 0 || y <= 0 || x >= size - 1 || y >= size - 1 {
                return Some("outside the map");
            }
            let c = Cell::new(x as u16, y as u16);
            let Some(state) = self.grid.cell(c) else {
                return Some("no such cell");
            };
            if state.flags & (cf::BUILDING_FIELD | cf::BLOCKED) != 0 {
                return Some("a building field or a blocked cell");
            }
            if state.flags & cf::OBJECT != 0 {
                return Some("an object");
            }
            if state.flags & (cf::WATER | cf::WORK | cf::SHORE) != 0 {
                return Some("water, shore or a work mark");
            }
            if state.sector == 0 {
                return Some("no sector");
            }
            if !state.open_all_round() {
                return Some("blocked ground next to it");
            }
        }
        let near_resource = (0..8).any(|d| {
            cell.step(Direction::new(d))
                .is_some_and(|n| self.rts.objects.resources.values().any(|o| o.cell == n))
        });
        near_resource.then_some("a resource next to the anchor")
    }

    /// Whether the player may build `kind` now (requirement and cost), regardless of the site.
    pub fn can_afford_building(&self, player: u16, kind: u8) -> Result<(), PlaceError> {
        let def = self
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.buildings.get(&kind))
            .ok_or(PlaceError::UnknownBuilding)?;
        if def.requires != 0 && !self.rts.dev_ignore_requirements.contains(&player) {
            let have = self.rts.records.values().any(|r| {
                r.owner == player
                    && r.is_complete()
                    && same_requirement(r.kind, def.requires, self.rts.catalog.as_deref())
            });
            if !have {
                return Err(PlaceError::MissingBuilding);
            }
        }
        let side = side_of_race(def.race);
        if !self.rts.stocks.get(player).affords(side, &def.cost) {
            return Err(PlaceError::CannotAfford);
        }
        Ok(())
    }

    /// `0xFB3`: place a building for `player` and send `builders` to build it. At least one
    /// builder must stand in the site's sector (none: [`PlaceError::NoBuilder`]; an empty list
    /// skips the test, for scripts and tools). Returns the building's index.
    ///
    /// `builders` is the command's list: the player's **selection in its own order** followed by
    /// the workers the menu adds (`0x006FBE11` hands the same list that `0x006A29E0` returns to
    /// both the add and the go-to-work of every entry). Its first figure gives the site its level,
    /// the hero included if the hero is selected first, while only its workers become the crew.
    pub fn place_building(
        &mut self,
        player: u16,
        kind: u8,
        cell: Cell,
        angle: u16,
        builders: &[u16],
    ) -> Result<u16, PlaceError> {
        self.can_afford_building(player, kind)?;
        if !self.site_free(kind, cell, angle) {
            return Err(PlaceError::Blocked);
        }
        let sector = self.grid.sector(cell);
        let crew: Vec<u16> = builders
            .iter()
            .copied()
            .filter(|&b| self.is_worker(b))
            .collect();
        if !crew.is_empty()
            && !crew.iter().any(|&b| {
                self.figure(b)
                    .is_some_and(|f| self.grid.sector(f.cell) == sector)
            })
        {
            return Err(PlaceError::NoBuilder);
        }
        let def = self
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.buildings.get(&kind).cloned())
            .ok_or(PlaceError::UnknownBuilding)?;
        // The add takes the level of the **first figure of the player's selection list**
        // (0x006FBE11: 0x006A29E0's list, `(*list)[0]`, its level byte through 0x006792B0).
        // The list is the command's own (`builders`, in selection order); a script, a tool or a
        // fixture that names no figure places level 1. A non-worker at the head counts: the hero
        // is selected like any figure, and its level scales the site's life.
        let level = builders
            .first()
            .and_then(|&b| self.figure(b))
            .map_or(1, |f| f.level);
        let life_max = self
            .rts
            .catalog
            .as_ref()
            .map_or(def.life, |c| c.building_life(def.life, level));
        let index = (1..=MAX_BUILDINGS)
            .find(|i| self.buildings.get(*i).is_none_or(|b| b.owner == NO_OWNER))
            .ok_or(PlaceError::TableFull)?;
        self.rts
            .stocks
            .get_mut(player)
            .spend(side_of_race(def.race), &def.cost);
        // Fast-build mode sets the work to one unit, doubled like the cost sum (0x006D6A80).
        let work = if self.rts.fast_build || self.rts.dev_fast_build.contains(&player) {
            FAST_BUILD_WORK
        } else {
            def.build_work().max(1)
        };
        self.stamp_building(kind, cell, angle);
        // A reused index starts as nobody's selection site.
        self.rts.selection_sites.remove(&index);
        self.buildings.insert(
            index,
            Building {
                cell,
                owner: player,
                kind,
            },
        );
        self.rts.records.insert(
            index,
            BuildingRecord {
                cell,
                owner: player,
                kind,
                race: def.race,
                flags: building_flags::STANDING,
                build_up: work,
                build_max: work,
                health: 1,
                life_current_max: 1,
                life_max,
                angle,
                max_workers: def.max_workers,
                level,
                ..BuildingRecord::default()
            },
        );
        self.rts.events.push(RtsEvent::Placed {
            player,
            building: index,
        });
        self.stat_building_produced(player);
        self.order_build(&crew, index);
        Ok(index)
    }

    /// Mark the footprint on the grid and open the path bits around it again. A figure standing
    /// on the new footprint (RTS-01-91: the site test never looks for figures) is put on the
    /// nearest free cell of the same walk sector: the stamp blocks its cell and clears that
    /// cell's sector (0x006D6FB0 -> 0x0074D480 -> 0x0074E250), and a figure with no sector can
    /// neither be employed nor walk (RTS-01-92). The engine's own way out was not read; ours
    /// makes room at the moment of the add, before any job is given.
    fn stamp_building(&mut self, kind: u8, cell: Cell, angle: u16) {
        let Some(catalog) = self.rts.footprints.clone() else {
            return;
        };
        let cells = self.building_cells(kind, angle);
        let (mut lo, mut hi) = (cell, cell);
        let mut covered = std::collections::BTreeSet::new();
        for (dx, dy, _) in &cells {
            let x = (i32::from(cell.x) + *dx).max(0) as u16;
            let y = (i32::from(cell.y) + *dy).max(0) as u16;
            let at = Cell::new(x, y);
            covered.insert(at);
            lo = Cell::new(lo.x.min(x), lo.y.min(y));
            hi = Cell::new(hi.x.max(x), hi.y.max(y));
        }
        // The figures the footprint covers, with the walk sector each stands in now (the stamp
        // clears it): in ascending slot order. A corpse needs no sector and a tower's shooter
        // never changes its cell (RTS-01-13), so neither is moved.
        let trapped: Vec<(u16, u16)> = self
            .figures()
            .filter(|(_, f)| {
                !f.is_free()
                    && !f.has_flag(crate::figure::figure_flags::DEAD)
                    && !f.is_immobile()
                    && covered.contains(&f.cell)
            })
            .map(|(i, f)| (i, self.grid.sector(f.cell)))
            .collect();
        crate::footprint::add_building(&mut self.grid, &catalog, cell, kind, angle);
        self.blocking_changed(lo, hi);
        for (index, sector) in trapped {
            let Some(place) = self.room_outside(index, &covered, sector) else {
                continue;
            };
            self.clear_route(index);
            if let Some(f) = self.figure_mut(index) {
                f.cell = place;
                f.destination = place;
                f.job.walk_to = (place.x, place.y);
            }
        }
    }

    /// The nearest standable cell outside a new footprint for a figure it covered. The search
    /// uses the engine's offset spiral (0x006C1BA0) from the figure's own cell, bounded by
    /// `SPREAD_LIMIT`; the walk sector the figure stood in (`sector`, read before the stamp
    /// cleared it) binds, as it does for a workplace's standing place (0x0074EAE0).
    fn room_outside(
        &self,
        index: u16,
        covered: &std::collections::BTreeSet<Cell>,
        sector: u16,
    ) -> Option<Cell> {
        let from = self.figure(index)?.cell;
        let held = self.occupants(index);
        let size = i32::from(self.grid.size());
        for &(dx, dy) in crate::spells::spiral()
            .iter()
            .take(crate::formation::SPREAD_LIMIT + 1)
        {
            let (x, y) = (
                i32::from(from.x) + i32::from(dx),
                i32::from(from.y) + i32::from(dy),
            );
            if x < 0 || y < 0 || x >= size || y >= size {
                continue;
            }
            let at = Cell::new(x as u16, y as u16);
            let Some(c) = self.grid.cell(at) else {
                continue;
            };
            if covered.contains(&at)
                || c.path_bits == 0
                || c.flags & crate::map::cell_flags::BLOCKED != 0
                || c.sector != sector
                || held.get(&at) == Some(&crate::path::Occupant::Stationary)
            {
                continue;
            }
            return Some(at);
        }
        None
    }

    /// Send workers to build (or finish) a building: job 17 to a cell beside it, one each
    /// [trace T-001: tick 9595, walk_to spread around the site, flags `0x420`].
    ///
    /// On a finished building the same order is a repair ([`World::order_repair`]).
    pub fn order_build(&mut self, workers: &[u16], building: u16) {
        if self
            .rts
            .records
            .get(&building)
            .is_some_and(|r| r.is_complete())
        {
            self.order_repair(workers, building);
        } else {
            self.send_builders(workers, building);
        }
    }

    /// Whether a finished building has lost life and can be repaired (0x006C7500).
    pub fn needs_repair(&self, building: u16) -> bool {
        self.rts
            .records
            .get(&building)
            .is_some_and(|r| r.is_complete() && r.health > 0 && r.health < r.life_current_max)
    }

    /// Send workers to repair a damaged building: the same walk and strokes as a build order
    /// (0x006F9CB3's validator takes a damaged own building without a free work place, and
    /// 0x006E4020 repairs with job 18; the manual's "Repair Buildings").
    pub fn order_repair(&mut self, workers: &[u16], building: u16) {
        if !self.needs_repair(building) {
            return;
        }
        // The validator (0x006F9CB3, RTS-01-35): the worker's own race and player.
        let Some((owner, race)) = self.rts.records.get(&building).map(|r| (r.owner, r.race)) else {
            return;
        };
        let crew: Vec<u16> = workers
            .iter()
            .copied()
            .filter(|&w| {
                self.figure(w)
                    .is_some_and(|f| f.owner == owner && (race == 0 || f.race == race))
            })
            .collect();
        self.send_builders(&crew, building);
    }

    /// The builders of a site now: the figures attached to it that walk to build or build
    /// (jobs 17/18) - the crew the record's worker count (`+0x31`, 0x006C69E0) holds.
    pub fn site_builders(&self, building: u16) -> usize {
        self.figures()
            .filter(|(_, f)| {
                f.building == building
                    && (f.job.id == jobs::BUILDER_WALK || f.job.id == jobs::BUILDER_BUILD)
            })
            .count()
    }

    /// The 2029 `MaxWorkers` of a building kind - the type record's `+0x13` the engine reads at
    /// `0x006684E0`; 0 without a catalog row (the site then has no worker places).
    pub fn kind_max_workers(&self, kind: u8) -> u8 {
        self.rts
            .catalog
            .as_ref()
            .and_then(|c| c.buildings.get(&kind))
            .map_or(0, |d| d.max_workers)
    }

    /// The crew a site of `kind` takes: the footprint's entry cells (the engine's builder places,
    /// see [`site_room`]); without a footprint catalogue the 2029 `MaxWorkers`, else
    /// `WorkerPlaces`; 0 for a kind with nothing (no cap). Feed it to [`site_room`].
    pub fn kind_crew(&self, kind: u8) -> u8 {
        // The original's number: the footprint's entry cells (see `site_room`).
        let entries = self
            .rts
            .footprints
            .as_deref()
            .and_then(|c| c.buildings.get(&kind))
            .filter(|s| s.valid)
            .map_or(0, |s| s.mask(0).building_entries().len());
        if entries > 0 {
            return u8::try_from(entries).unwrap_or(u8::MAX);
        }
        self.rts
            .catalog
            .as_ref()
            .and_then(|c| c.buildings.get(&kind))
            .map_or(0, |d| {
                crate::rts::construction::crew_of(d.max_workers, d.worker_places)
            })
    }

    /// The crew of the placed site `id` of `kind`: its own entry cells at its own angle (a loaded
    /// save's list, else the footprint's), the kind's crew when they are unknown.
    pub fn site_crew(&self, id: u16, kind: u8) -> u8 {
        match self.building_entry_cells(id) {
            Some(e) if !e.is_empty() => u8::try_from(e.len()).unwrap_or(u8::MAX),
            _ => self.kind_crew(kind),
        }
    }

    /// The builders' walk of a build or repair order: job 17 to a cell beside the building,
    /// one each. A builder that is inside a building first walks out of it (job 69, RACE-01-38):
    /// its build walk waits in the pending record and starts in the turn that finds job 69's
    /// countdown below 2 (`may_switch`), so the way out is seen.
    pub(crate) fn send_builders(&mut self, workers: &[u16], building: u16) {
        let mut taken: Vec<Cell> = Vec::new();
        for &w in workers {
            if !self.is_worker(w) {
                continue;
            }
            // A site with no free entry in the worker's sector takes no more builders
            // (0x006E4240 gives up): the worker keeps what it does.
            if self.has_entries(building)
                && self.nearest_entry_cell(building, w, false) == Some(None)
            {
                continue;
            }
            let dwell = self.leave_through_door(w);
            let Some(spot) = self.builder_place(w, building, &taken) else {
                continue;
            };
            taken.push(spot);
            // A worker sent to work leaves its formation: the go-to-work command each builder
            // gets (0x006FD4C7) cancels its activity (0x006FA3CE) once its validator accepted.
            self.leave_formation(w);
            // A builder drops the load it carried (the owner's rule, O5-24).
            self.drop_carried_good(w);
            if let Some(f) = self.figure_mut(w) {
                f.building = building;
            }
            if let Some(d) = self.rts.workers.get(&w).copied() {
                self.rts.reserved.remove(&d.target);
            }
            if dwell {
                self.pend_job(
                    w,
                    jobs::BUILDER_WALK,
                    job_flags::RUN_MODE,
                    building_target(building),
                    spot,
                );
            } else {
                self.enter(
                    w,
                    jobs::BUILDER_WALK,
                    job_flags::RUN_MODE,
                    building_target(building),
                    spot,
                    0,
                    0,
                );
            }
        }
    }

    /// The pending record for a job the leave's way out holds back (its job 69 runs first): the
    /// next job's id, flags, target and walk cell, switched to by `step_figure` once the gate
    /// (`may_switch`) opens. Same fields `enter` writes for the immediate case.
    fn pend_job(
        &mut self,
        index: u16,
        id: crate::job::JobId,
        flags: u16,
        target: crate::job::JobTarget,
        to: Cell,
    ) {
        let Some(f) = self.figure_mut(index) else {
            return;
        };
        f.next_job = crate::job::JobRecord {
            id,
            task: f.job.task,
            flags: flags | job_flags::MANUAL_JOB_CHANGE,
            pathing_mode: 1,
            target,
            action_type: 0,
            action_sub: 0,
            walking_mode: 1,
            walk_to: (to.x, to.y),
        };
        f.route = None;
        f.path_code = crate::direction::PathCode::default();
    }

    /// Whether the building has a known, non-empty list of entry cells.
    fn has_entries(&self, building: u16) -> bool {
        self.building_entry_cells(building)
            .is_some_and(|e| !e.is_empty())
    }

    /// The place a builder walks to (0x006E4240): the nearest free entry cell of the building,
    /// claimed for it, so a crew spreads around the footprint and each one stands against it. An
    /// entry the worker held there before is given back first. Without entry cells (a fixture
    /// with no footprints, a mod's kind with no outline; `site_crew` falls back alike) any free cell
    /// beside the anchor serves.
    fn builder_place(&mut self, worker: u16, building: u16, taken: &[Cell]) -> Option<Cell> {
        let held: Vec<(u16, u16, u16)> = self
            .rts
            .entry_claims
            .iter()
            .filter(|((b, _, _), f)| *b == building && **f == worker)
            .map(|(k, _)| *k)
            .collect();
        for (b, x, y) in held {
            self.rts.clear_entry_claim(b, x, y);
        }
        if self.has_entries(building) {
            self.claim_entry(building, worker)
        } else {
            self.free_spot_near(worker, building, taken)
        }
    }

    /// A free walkable cell by a building for one worker, skipping the ones others took.
    fn free_spot_near(&self, worker: u16, building: u16, taken: &[Cell]) -> Option<Cell> {
        let anchor = self.buildings.get(building)?.cell;
        let own = self.figure(worker)?.cell;
        let sector = self.grid.sector(own);
        for ring in 1..=14i32 {
            for dy in -ring..=ring {
                for dx in -ring..=ring {
                    if dx.abs().max(dy.abs()) != ring {
                        continue;
                    }
                    let (x, y) = (i32::from(anchor.x) + dx, i32::from(anchor.y) + dy);
                    if x < 0 || y < 0 {
                        continue;
                    }
                    let c = Cell::new(x as u16, y as u16);
                    let ok = self.grid.cell(c).is_some_and(|s| {
                        s.path_bits != 0 && s.sector == sector && s.flags & cf::BLOCKED == 0
                    });
                    if ok && !taken.contains(&c) {
                        return Some(c);
                    }
                }
            }
        }
        None
    }

    /// A builder reaches the site (17 -> 18).
    pub(crate) fn start_building(&mut self, index: u16) {
        let building = self.figure(index).map_or(0, |f| f.building);
        let complete = self
            .rts
            .records
            .get(&building)
            .is_none_or(|r| r.is_complete());
        let damaged = self
            .rts
            .records
            .get(&building)
            .is_some_and(|r| r.is_complete() && r.health < r.life_current_max);
        if complete && !damaged {
            self.finish_builder(index);
            return;
        }
        let at = self.figure(index).map_or(Cell::default(), |f| f.cell);
        self.enter(
            index,
            jobs::BUILDER_BUILD,
            job_flags::RUN_MODE,
            building_target(building),
            at,
            0,
            1,
        );
        // The arrival turns the builder to the building's cell (0x007693A0, job 17's arm).
        if let Some(anchor) = self.buildings.get(building).map(|b| b.cell) {
            if let Some(f) = self.figure_mut(index).filter(|_| anchor != at) {
                crate::handlers::face(f, anchor);
            }
        }
        self.next_stroke(index);
    }

    /// The builder's next stroke in the job's time with its carried fraction (J18 = 760 ms:
    /// 7.6 ticks) [trace T-001: countdown 7, carry 5970 on entry].
    fn next_stroke(&mut self, index: u16) {
        let row = self.jobs.row(jobs::BUILDER_BUILD);
        if let Some(f) = self.figure_mut(index) {
            // The fraction is the figure's countdown remainder (record +10), saved with it.
            let total = row.wrapping_add(u32::from(f.countdown_carry));
            let ticks = ((total >> 16) as u16).max(1);
            f.countdown = ticks;
            f.anim_length = ticks;
            f.countdown_carry = (total & 0xFFFF) as u16;
        }
    }

    /// One construction stroke (0x006E4020).
    pub(crate) fn build_stroke(&mut self, index: u16) {
        let building = self.figure(index).map_or(0, |f| f.building);
        let fast_all = self.rts.fast_build;
        let dev_fast = self.rts.dev_fast_build.clone();
        let Some(rec) = self.rts.records.get_mut(&building) else {
            self.civilian_idle(index);
            return;
        };
        let fast = fast_all || dev_fast.contains(&rec.owner);
        if !rec.is_complete() && rec.build_up > 0 {
            rec.build_up = if fast { 0 } else { rec.build_up - 1 };
            let step = (u32::from(rec.life_max) << 16) / u32::from(rec.build_max.max(1));
            let total = u32::from(rec.life_carry) + step;
            let whole = (total >> 16) as u16;
            rec.life_carry = (total & 0xFFFF) as u16;
            rec.health = rec.health.saturating_add(whole);
            rec.life_current_max = rec.life_current_max.saturating_add(whole);
            if fast {
                rec.health = rec.life_max.saturating_add(1);
                rec.life_current_max = rec.health;
            }
            if rec.build_up == 0 {
                self.complete_building(building);
            }
        } else if rec.is_complete() && rec.health < rec.life_current_max {
            // Repair (0x006E4020's damaged branch): every fourth stroke raises the life by the
            // worker's level row's HealthFactor amount (RTS-01-36).
            let strokes = {
                let w = self.rts.workers.entry(index).or_default();
                w.repair_strokes = w.repair_strokes.saturating_add(1);
                w.repair_strokes
            };
            if strokes > 3 {
                let level = self.figure(index).map_or(1, |f| f.level);
                let factor = self
                    .rts
                    .catalog
                    .as_ref()
                    .and_then(|c| c.health_factor.get(&level).copied())
                    .unwrap_or(100);
                let amount = crate::rts::upgrades::repair_amount(factor);
                if let Some(rec) = self.rts.records.get_mut(&building) {
                    rec.health = rec.life_current_max.min(rec.health.saturating_add(amount));
                }
            }
        }
        let rec = self.rts.records.get(&building);
        let damaged = rec.is_some_and(|r| r.is_complete() && r.health < r.life_current_max);
        let done = rec.is_none_or(|r| r.is_complete()) && !damaged;
        if done {
            self.finish_builder(index);
            return;
        }
        if damaged {
            // Every fourth stroke checks and pays the race's repair cost; without the goods
            // the builder stops (0x006E4020: 0x006def20's check, then the spend).
            let strokes = self.rts.workers.get(&index).map_or(0, |w| w.repair_strokes);
            if strokes > 3 {
                if let Some(w) = self.rts.workers.get_mut(&index) {
                    w.repair_strokes = 0;
                }
                let (owner, race) = self
                    .rts
                    .records
                    .get(&building)
                    .map_or((0, 0), |r| (r.owner, r.race));
                let cost = crate::rts::upgrades::repair_cost(self.engine_race(race));
                let side = crate::rts::goods::side_of_race(race);
                let afford = self
                    .rts
                    .stocks
                    .players
                    .get(&owner)
                    .is_some_and(|s| s.affords(side, cost));
                if !afford {
                    self.civilian_idle(index);
                    return;
                }
                if let Some(s) = self.rts.stocks.players.get_mut(&owner) {
                    s.spend(side, cost);
                }
            }
        }
        self.next_stroke(index);
    }

    /// The building is complete: flag bit 0, life at its completion value, a tower gets its
    /// archer. The construction strokes raise the life to `life_max + 1` as they go (RTS-01-11);
    /// the direct completion (a fixture, a script) sets it here.
    pub fn complete_building(&mut self, building: u16) {
        let Some(rec) = self.rts.records.get_mut(&building) else {
            return;
        };
        rec.flags |= building_flags::COMPLETE;
        rec.build_up = 0;
        rec.health = rec.life_max.saturating_add(1);
        rec.life_current_max = rec.health;
        let owner = rec.owner;
        let (kind, cell) = (rec.kind, rec.cell);
        self.rts.events.push(RtsEvent::Completed {
            player: owner,
            building,
        });
        // A tower gets its shooter (RTS-01-13, rts/tower.rs).
        let _ = self.crew_tower(building);
        self.start_standing_effect(kind, cell);
    }

    /// The effect a finished building of `kind` plays while it stands. The mindbreaker (0x67)
    /// starts its standing orb: 0x006D8DE0's case 0x67 fires `kGdEffectMentalTowerIdle` (0x20)
    /// from the building to itself with **no length**, and keeps the record's id in the
    /// building's x-data key 0x16 (0x006DACA0), so it plays while the tower stands
    /// (EFFECT-02-10). Ours stops it in the teardown pass by its cell. A building that already
    /// holds its running record gets no second one.
    fn start_standing_effect(&mut self, kind: u8, cell: Cell) {
        let here = EffectAt::Cell(cell);
        if kind != MENTAL_TOWER
            || self.visual_effects.iter().any(|(_, r)| {
                r.kind == effect_kind::TOWER_MENTAL_IDLE && r.target == here && r.stopped.is_none()
            })
        {
            return;
        }
        self.add_visual_effect(effect_kind::TOWER_MENTAL_IDLE, 0, here, here, 0);
    }

    /// Give every finished building that stands its standing effect (EFFECT-02-10). The engine
    /// runs the completion pass for a building added complete too (0x006D6A80 -> 0x006D8DE0, the
    /// map loader 0x006DA6E0), so a map's own mindbreakers have their eyes from the start. A load
    /// calls it as well: a save of ours may hold a finished tower without the record (ours).
    pub fn start_standing_effects(&mut self) {
        let standing: Vec<(u8, Cell)> = self
            .rts
            .records
            .iter()
            .filter(|(i, r)| {
                r.flags & building_flags::COMPLETE != 0
                    && r.health > 0
                    && !self.rts.falling.contains_key(i)
            })
            .map(|(_, r)| (r.kind, r.cell))
            .collect();
        for (kind, cell) in standing {
            self.start_standing_effect(kind, cell);
        }
    }

    /// A builder whose building is done: it stays to work there when the building takes
    /// workers and has room [trace T-001: 18 -> 13 -> the building's chain], else idles (18 -> 1).
    fn finish_builder(&mut self, index: u16) {
        // The owner's rule (RTS-01-37): a builder with a site waiting walks on to it.
        if self.next_backlog_site(index) {
            return;
        }
        let building = self.figure(index).map_or(0, |f| f.building);
        let room = self.rts.records.get(&building).is_some_and(|r| {
            r.is_complete()
                && r.workers < r.max_workers
                && workplace(self.engine_building(r.kind)).is_some_and(|w| w.work != Work::Other)
        });
        if room {
            self.employ(index, building);
        } else {
            let body = self.figure(index).and_then(|f| self.worker_body(f.race));
            if let Some(f) = self.figure_mut(index) {
                f.building = 0;
                crate::rts::workers::dress_worker(f, body, false);
            }
            // The builder's work is over: the plain worker keeps its hand tool (0x006FD767).
            self.hold_tools(index, crate::rts::workers::HAND_TOOL, 0);
            self.civilian_idle(index);
        }
    }

    /// Send a worker to work for a building (job 13, the command behind 0x006FD4C7): it takes the
    /// building's worker kind and, on arrival, the building's chain.
    ///
    /// The engine's check (0x006F9CB3, RTS-01-35) first compares the worker's race with the
    /// building's and its owner with the worker's player; a worker never works at another
    /// race's building (F3).
    pub fn employ(&mut self, index: u16, building: u16) -> bool {
        let Some(rec) = self.rts.records.get(&building) else {
            return false;
        };
        let foreign = self
            .figure(index)
            .is_some_and(|f| f.owner != rec.owner || (rec.race != 0 && f.race != rec.race));
        if foreign {
            return false;
        }
        // The validator answers before the command touches the worker (0x006FD4C7 calls
        // 0x006F9CB3 first and cancels the worker's activity only on a yes, RTS-01-68): a
        // refused order - a full crew included - leaves the worker where it is.
        if !rec.is_complete() || rec.workers >= rec.max_workers || !self.is_worker(index) {
            return false;
        }
        let Some(kind) = workplace(self.engine_building(rec.kind)).map(|w| w.kind) else {
            return false;
        };
        let Some(door) = self.door_of(index, building) else {
            return false;
        };
        let player = self.rts.records.get(&building).map_or(0, |r| r.owner);
        if self.handlers.script.worker_enter(building, index, player) {
            return false;
        }
        // A worker employed elsewhere walks out of its own building first (job 69, RACE-01-38);
        // its walk to the new door waits in the pending record until the way out ends. The door is
        // read again after the leave: the free place it put the worker on may have another sector.
        // The command cancels the worker's activity (0x006FA3CE): it leaves its formation
        // (FORMATION-01-03).
        self.leave_formation(index);
        let dwell = self.figure(index).is_some_and(|f| f.building != building)
            && self.leave_through_door(index);
        let door = if dwell {
            self.door_of(index, building).unwrap_or(door)
        } else {
            door
        };
        if let Some(r) = self.rts.records.get_mut(&building) {
            r.workers += 1;
        }
        // A worker sent to work somewhere drops its load (the owner's rule, O5-24).
        self.drop_carried_good(index);
        if let Some(f) = self.figure_mut(index) {
            f.building = building;
            f.job.task = kind;
        }
        if dwell {
            self.pend_job(
                index,
                jobs::GOTO_WORK,
                job_flags::RUN_MODE,
                building_target(building),
                door,
            );
        } else {
            self.enter(
                index,
                jobs::GOTO_WORK,
                job_flags::RUN_MODE,
                building_target(building),
                door,
                0,
                0,
            );
        }
        true
    }

    /// The buildings of a player in index order with their records.
    pub fn player_buildings(&self, player: u16) -> Vec<(u16, &BuildingRecord)> {
        self.rts
            .records
            .iter()
            .filter(|(_, r)| r.owner == player)
            .map(|(i, r)| (*i, r))
            .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn progress_counts_the_work_done() {
        let r = BuildingRecord {
            build_up: 72,
            build_max: 200,
            flags: building_flags::STANDING,
            ..BuildingRecord::default()
        };
        assert_eq!(r.progress(), 64);
    }

    #[test]
    fn a_headquarters_meets_its_level_and_below() {
        // Human small 2, medium 1, large 3; dwarf small 41.
        assert!(same_requirement(1, 2, None));
        assert!(same_requirement(3, 1, None));
        assert!(!same_requirement(2, 1, None));
        assert!(!same_requirement(42, 2, None));
        assert!(same_requirement(4, 4, None));
        assert!(!same_requirement(4, 2, None));
    }

    #[test]
    fn work_places_follow_the_building_type() {
        assert_eq!(workplace(4).map(|w| w.kind), Some(task::WOODCUTTER));
        assert_eq!(workplace(0x18).map(|w| w.kind), Some(18));
        assert_eq!(employer_resource(49), Some(Resource::Iron));
        assert_eq!(workplace(75).map(|w| w.work), Some(Work::Produce(0)));
        assert_eq!(tower_unit(13), Some(833));
        assert_eq!(tower_unit(0xD3), Some(2488));
    }

    /// EFFECT-02-10: the mindbreaker (kind 0x67) starts its standing `TowerMentalIdle` record when
    /// it is done (0x006D8DE0's case 0x67: kind 32, length 0, from the building to itself); no
    /// other building starts one, and the **fall** stops it (0x006D85E0 -> 0x007549D0 ->
    /// 0x00754210 key 0x16, RTS-01-116: the engine keeps the record's id in the building's x-data
    /// key 0x16 and stops it at the fall, not at the teardown).
    #[test]
    fn a_finished_mindbreaker_starts_its_standing_orb() {
        let mut w = World::new(
            crate::map::MapGrid::flat(32),
            crate::job::JobTable::from_millis(&[]),
        );
        let cell = Cell::new(12, 12);
        // The crossbow tower (0x0D) is a tower too, but starts no orb.
        w.rts.records.insert(
            1,
            BuildingRecord {
                owner: 1,
                kind: 0x0D,
                cell,
                ..BuildingRecord::default()
            },
        );
        w.complete_building(1);
        assert_eq!(w.visual_effects.len(), 0, "a crossbow tower has no orb");
        w.rts.records.insert(
            2,
            BuildingRecord {
                owner: 1,
                kind: MENTAL_TOWER,
                cell,
                ..BuildingRecord::default()
            },
        );
        w.complete_building(2);
        let (_, fx) = w
            .visual_effects
            .iter()
            .find(|(_, r)| r.kind == effect_kind::TOWER_MENTAL_IDLE)
            .expect("the mindbreaker's orb record");
        assert_eq!(fx.source, EffectAt::Cell(cell));
        assert_eq!(fx.target, EffectAt::Cell(cell));
        assert_eq!(fx.length, 0, "open-ended: it plays while the tower stands");
        // The fall stops it at once; the teardown 60 ticks later keeps it stopped.
        w.tick += 1;
        let fallen_at = w.tick;
        w.crush_building(2);
        let stopped = w
            .visual_effects
            .iter()
            .find(|(_, r)| r.kind == effect_kind::TOWER_MENTAL_IDLE)
            .and_then(|(_, r)| r.stopped);
        assert_eq!(
            stopped,
            Some(fallen_at),
            "the orb stops at the fall tick, not at the teardown"
        );
        let mut planner = crate::world::GridPlanner;
        w.step(&mut planner);
        assert!(
            w.rts.records.contains_key(&2),
            "the ruin waits for its teardown window"
        );
        for _ in 0..crate::rts::assault::TEARDOWN_DELAY {
            w.step(&mut planner);
        }
        assert!(!w.rts.records.contains_key(&2), "the fallen tower is gone");
        assert!(
            !w.visual_effects
                .iter()
                .any(|(_, r)| r.kind == effect_kind::TOWER_MENTAL_IDLE && r.stopped.is_none()),
            "and its orb stays stopped from the fall (the record fades out with the ruin)"
        );
    }

    /// EFFECT-02-10: a mindbreaker that stands complete without having been built in play (a
    /// map's own, or one of a save written before) gets its orb record, once.
    #[test]
    fn a_standing_mindbreaker_gets_its_orb_once() {
        let mut w = World::new(
            crate::map::MapGrid::flat(32),
            crate::job::JobTable::from_millis(&[]),
        );
        let cell = Cell::new(12, 12);
        let record = |kind, cell, flags| BuildingRecord {
            owner: 1,
            kind,
            cell,
            flags,
            health: 10,
            ..BuildingRecord::default()
        };
        w.rts
            .records
            .insert(1, record(MENTAL_TOWER, cell, building_flags::COMPLETE));
        // A site and another tower have none.
        w.rts
            .records
            .insert(2, record(MENTAL_TOWER, Cell::new(20, 20), 0));
        w.rts
            .records
            .insert(3, record(0x0D, Cell::new(24, 24), building_flags::COMPLETE));
        w.start_standing_effects();
        w.start_standing_effects();
        let orbs: Vec<_> = w
            .visual_effects
            .iter()
            .filter(|(_, r)| r.kind == effect_kind::TOWER_MENTAL_IDLE)
            .map(|(_, r)| r.target)
            .collect();
        assert_eq!(orbs, [EffectAt::Cell(cell)]);
    }

    /// RTS-01-129: the footprint test reads each cell's path bits (0x006D7D30, byte
    /// `+0x1118E`), so one blocked cell beside the footprint - a diagonal one too - refuses the
    /// site, and a cell two away does not.
    #[test]
    fn a_site_needs_its_eight_neighbours_open() {
        use crate::map::cell_flags as cf;
        for (dx, dy, free) in [
            (1i32, 0i32, false),
            (-1, -1, false),
            (0, 1, false),
            (2, 0, true),
        ] {
            let mut w = World::new(
                crate::map::MapGrid::flat(32),
                crate::job::JobTable::from_millis(&[]),
            );
            let site = Cell::new(12, 12);
            assert!(w.site_free(2, site, 0), "open ground");
            let beside = Cell::new((12 + dx) as u16, (12 + dy) as u16);
            let state = *w.grid.cell(beside).expect("a cell");
            w.grid.set_dynamic(
                beside,
                state.flags | cf::BLOCKED,
                state.sector,
                state.path_bits,
            );
            w.grid.refresh_region(beside, beside);
            assert_eq!(w.site_free(2, site, 0), free, "blocked at {dx}, {dy}");
        }
    }
}

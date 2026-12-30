// SPDX-License-Identifier: GPL-3.0-or-later
//! The RTS part (RTS-01): monuments and bindstones, worker production, gathering into the
//! player's goods, building placement and construction, and army production at the monument.
//!
//! Everything here is a world system: the monument pass runs in the object tool box's stage of
//! the tick (CORE-01-06 stage 8, 0x006BEC60), the workers' jobs run in the figure pass through
//! [`World::rts_job`], and the commands ([`World::claim_monument`], [`World::queue_production`],
//! [`World::order_gather`], [`World::place_building`], [`World::order_build`]) are what the
//! original's client commands `0xFC9`, `0xFBE`, `0xFA2..0xFA4` and `0xFB3` do.

pub mod assault;
pub mod build_backlog;
pub mod catalog;
pub mod construction;
pub mod corpse;
pub mod economy;
pub mod faction;
pub mod farming;
pub mod fishing;
pub mod forester;
pub mod gathering;
pub mod goods;
pub mod hints;
pub mod hunters;
pub mod job_end;
pub mod monument;
pub mod objects;
pub mod plans;
pub mod regrowth;
pub mod substitute;
pub mod tower;
pub mod upgrades;
pub mod workers;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::figure::Cell;
use crate::footprint::FootprintCatalog;
use crate::map::cell_flags as cf;

pub use catalog::{BuildingDef, RtsCatalog};
pub use construction::{BuildingRecord, PlaceError};
pub use economy::BuildingData;
pub use faction::Faction;
pub use goods::{good, Stock, Stocks};
pub use monument::{ClaimError, Monument, Production, ProductionItem, QueueError, RallyError};
pub use objects::{Deposit, MapObjects, Resource, ResourceObject, SpecialObject, TreeRegrowth};
pub use plans::{LearnPlan, PlanKit, PlanTable, PlanTarget};
pub use workers::WorkerData;

/// Figure kinds (job record `+2`) of the RTS civilians [trace T-001: 2 worker, 3 woodcutter,
/// 4 stonecutter, 5 miner, 14 hunter] and the war tower (28).
pub mod task {
    pub const WORKER: u8 = 2;
    pub const WOODCUTTER: u8 = 3;
    pub const STONECUTTER: u8 = 4;
    pub const MINER: u8 = 5;
    pub const HUNTER: u8 = 14;
    /// The worker of a sawmill or a stonemason's hut (0x006EDA00: 7).
    pub const CARPENTER: u8 = 7;
    pub const CATTLE_BREEDER: u8 = 15;
    pub const FISHER: u8 = 16;
    /// The master woodcutter of the elves' advanced hut (0x18).
    pub const MASTER_WOODCUTTER: u8 = 18;
    pub const SHRINE_WORKER: u8 = 21;
    pub const SMELTER: u8 = 23;
    pub const FOOD_WORKER: u8 = 24;
    pub const GATHERER: u8 = 25;
    pub const FARMER: u8 = 26;
    pub const FORESTER: u8 = 27;
    pub const WAR_TOWER: u8 = 28;
    pub const CORPSE_COLLECTOR: u8 = 29;
    /// The fisher of the advanced fisher's hut (building 11), whose stroke counts 4 (0x006E9D70).
    pub const MASTER_FISHER: u8 = 32;
}

/// Whether a figure kind is a civilian, whose idle job is 1 (Nothing) and not 42: the plain
/// worker and the kinds a work place gives (0x006EDA00) but the production workers (6, 22, 30)
/// and the tower archer (28). Kind 12 is a pet, not a worker (0x006DF980: 12 idles in job 106).
/// Ours: the worker-kind set the RTS part's own work searches and
/// the idle arrival read; the engine's `IsCivilian` is narrower ([`engine_is_civilian`]).
pub fn is_civilian(kind: u8) -> bool {
    matches!(kind, 2..=8 | 13..=16 | 18 | 21 | 23..=27 | 29 | 32)
}

/// The engine's civilian test (`IsCivilian`, 0x00679CC0): true exactly when the figure kind
/// (0x006C4DD0, the job record's task byte) is 2, the plain worker. The battle check's gates
/// ask it (the enemy-building pick and the monument pick in 0x0075C5C1), so a gathering
/// worker of kind 3..=8 passes those gates as the engine's does.
pub fn engine_is_civilian(kind: u8) -> bool {
    kind == task::WORKER
}

/// Something the RTS part did, for the UI and the tools.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RtsEvent {
    Claimed {
        player: u16,
        object: u16,
    },
    /// The bind restore pass `0x006BAFB0` (command 0xFF0 with flag 0 from 0x00627BF0, the bind
    /// button): the slot was re-owned/held by the player and plays the 20-tick figure-to-stone
    /// `kGdEffectPlayerBind` burst. The silent arrival hand-over (flag 1) raises no burst.
    BindstoneBound {
        player: u16,
        object: u16,
    },
    /// A monument or bindstone slot was reset (0x006BB6E0 broadcasts event 0x26 with the owner
    /// word read before it is cleared): the holder's release, a blow that emptied the slot, or
    /// the player's removal. `player` is the former holder.
    SlotReset {
        player: u16,
        object: u16,
    },
    /// A rune-board place was unbound from the player's last special that held it (0x006BBA20
    /// broadcasts event 0x11 with the player and the place; the reset posts it for each place
    /// 0x006BDE30 counts once).
    PlaceUnbound {
        player: u16,
        place: u8,
    },
    Produced {
        player: u16,
        figure: u16,
    },
    /// Goods credited by a worker (event 0x16, 0x006C3880): `figure` is the worker, and the
    /// picture lets the amount rise over it (UI-01-360).
    Delivered {
        figure: u16,
        player: u16,
        good: u8,
        amount: u32,
    },
    Placed {
        player: u16,
        building: u16,
    },
    Completed {
        player: u16,
        building: u16,
    },
    /// A building fell under attack (RTS-01-32): its life reached 0. The teardown follows
    /// [`rts::assault::TEARDOWN_DELAY`] ticks later; the mesh goes then (ours).
    Fallen {
        player: u16,
        building: u16,
        kind: u8,
        cell: crate::figure::Cell,
    },
    /// A monument or bindstone of `player` was emptied by blows and reset (RTS-01-48: the owner
    /// cleared). A release by its holder does not raise it.
    MonumentLost {
        player: u16,
        object: u16,
        kind: u16,
    },
    /// A building's upgrade countdown ran out and the upgrade is learned (RTS-01-37; the engine
    /// posts event 0x2F for every entry the building tool box 0x006DAEF0 completes, RTS-01-71).
    UpgradeDone {
        player: u16,
        building: u16,
        upgrade: u16,
    },
    /// A blow landed on a held monument or bindstone (the engine broadcasts event 0x31 for every
    /// blow, 0x006B7D70 -> 0x006C3C20; RTS-01-66): what the view draws its hit and burning
    /// effect from. `power` is what the slot has left, `max` its maximum.
    MonumentHit {
        player: u16,
        object: u16,
        kind: u16,
        power: u16,
        max: u16,
    },
}

/// The RTS state of the world.
#[derive(Clone, Debug, Default)]
pub struct RtsState {
    pub catalog: Option<Arc<RtsCatalog>>,
    /// The footprints new buildings are stamped with.
    pub footprints: Option<Arc<FootprintCatalog>>,
    pub stocks: Stocks,
    pub objects: MapObjects,
    /// The monument and bindstone slots by object id (SAVE-01 chunk `0x33`).
    pub monuments: BTreeMap<u16, Monument>,
    /// The rune-board places each special holds (the slot's byte list `+0x18`, at most the
    /// slot's capacity byte; RTS-01-44): monument object -> places in binding order. A claim of a
    /// race monument binds the race's place, a summoning the hero's place
    /// ([`crate::world::World::bind_monument_place`]). Saved in the slot chunk `0x33` (`sf-gamesave` rtssave).
    pub bound_places: BTreeMap<u16, Vec<u8>>,
    /// The rally flags set on a figure (ours, the RallyFollow idea, RTS-01-45): monument object
    /// -> the figure whose cell the monument's exit cell follows. Saved in the OpenForce chunk
    /// `0xF044` (`sf-gamesave` rallysave).
    pub rally_follow: BTreeMap<u16, u16>,
    /// The window's waiting shift-queued plan wants the next idle worker (ours, O5-20/orders12):
    /// while set, the construction top-up leaves idle workers alone, so a queued plan starts
    /// with the worker who just came free instead of that worker joining a site's crew first.
    /// Set by the window each tick; not saved and not hashed (it only decides which of two
    /// ours-only assignments gets the worker first).
    pub top_up_hold: bool,
    /// The full building records beside the script table (`World::buildings`), by index.
    pub records: BTreeMap<u16, BuildingRecord>,
    /// The entry-cell claims of the buildings (the occupant word of the 7-byte entry vector,
    /// RACE-01-10): `(building, entry x, entry y)` -> the claiming figure. A claim lives only
    /// while that figure is alive and still targets the building (`World::claim_is_live`); a
    /// loaded save's own words ride in `BuildingRecord::carried` and are read the same way.
    /// `World::set_entry_claim` writes the word into that vector, so a save's chunk `0x0A`
    /// carries it for the original (SAVE-01-T56).
    pub entry_claims: BTreeMap<(u16, u16, u16), u16>,
    /// The workers' extra data (the engine keeps it as figure x-data).
    pub workers: BTreeMap<u16, WorkerData>,
    /// Objects a gatherer has chosen (the engine marks their cell with `0x100`).
    pub reserved: BTreeSet<u16>,
    /// The sites a busy builder walks to next (ours, RTS-01-37): worker -> buildings in order.
    pub build_backlog: BTreeMap<u16, std::collections::VecDeque<u16>>,
    /// The sites placed from a worker's own plan row (RTS-01-103): their crew is the selection the
    /// build command sent (0x006FBE11), so our construction top-up and hand-over leave them alone.
    /// Hashed only while non-empty; saved in the extras image (version 20).
    pub selection_sites: BTreeSet<u16>,
    pub events: Vec<RtsEvent>,
    /// Each player's rune power `(current, max)` (player slot `+0x177`/`+0x17B`, 10000 at the
    /// start, SAVE-01-T3), which makes production slower as it falls (RTS-01-05).
    pub power: BTreeMap<u16, (u32, u32)>,
    /// Production workers by `(player, race, category)` (player slot `+0x139 + race * 3 + k`,
    /// 0x006A2B80 / 0x006A1D00): the workers at the buildings that make the army's goods
    /// (RTS-01-05). Not carried in saves yet.
    pub production_workers: BTreeMap<(u16, u8, u8), u8>,
    /// Each player's army level by goods side (player byte `+0x14F + side`, 0 in a new game;
    /// raised with food at 0x007276D0, not modelled).
    pub army_level: BTreeMap<(u16, u8), u8>,
    /// The building fast-build mode (`SetBuildingFastBuildMode`, 0x006D6A80 `+0x4C`): every
    /// building needs one stroke.
    pub fast_build: bool,
    /// Developer tool (ours, `docs/DEVMENU.md`): the players whose buildings and unit production
    /// finish at once. Empty by default; saved in the world extras image (version 5).
    pub dev_fast_build: BTreeSet<u16>,
    /// Developer tool (ours): the players who may place buildings and produce units whose
    /// requirements are not met. Empty by default; saved with the extras image.
    pub dev_ignore_requirements: BTreeSet<u16>,
    /// Each hunter's prey (the figure jobs' hunter map, `+0x2B4`: set by the search 0x006EBB70,
    /// read by the hit 0x006EB970 and the cut 0x006EB800, cleared when the corpse is used up).
    pub hunts: BTreeMap<u16, u16>,
    /// The meat a corpse still holds (its x-data key `0x32`, RTS-01-19).
    pub meat: BTreeMap<u16, u16>,
    /// Each corpse collector's corpse (the figure manager's map `+700`: 0x006DF5C0 sets it,
    /// 0x006DF620 forgets it, 0x006DF530 finds the collector that chose a corpse; RTS-01-30).
    pub corpses: BTreeMap<u16, u16>,
    /// The buildings' x-data the economy keeps (RTS-01-25..-27): the loads delivered and not
    /// worked yet (`0x28`), the production flag (`0x0E`), the cattle breeder's feeds (5).
    pub building_data: BTreeMap<u16, BuildingData>,
    /// Each player's resource-bank flags (player byte `+0x131`): bit 0 the light races' bank,
    /// bit 1 the dark races' bank. Producing a worker of a side sets its bit (0x006BA2A0); the
    /// HUD shows that side's goods (or both), not the hero's race's bank.
    pub banks: BTreeMap<u16, u8>,
    /// Cells a farmer walks to sow (the cell's work mark `0x100`, set by 0x006E9070 and cleared
    /// by the sowing 0x006E8ED0); objects chosen are in [`RtsState::reserved`].
    pub marked: BTreeSet<Cell>,
    /// Buildings that fell under attack, with the tick their teardown may run (RTS-01-32: the
    /// 60-tick sink window between the fall 0x006D85E0 and the teardown 0x006DAA30).
    pub falling: crate::rts::assault::Falling,
    /// How many buildings have fallen under attack since the world began (RTS-01-32): a
    /// scenario's stable sign of the fall, alive past the teardown.
    pub fallen_count: u32,
    /// Each player's upgrade list (RTS-01-37, the engine's `+0x165` `{u16 id, u8 flag}`):
    /// pending (0) while the building's countdown runs, learned (1) after.
    pub upgrades: BTreeMap<u16, BTreeMap<u16, u8>>,
    /// Each player's midnight list (the engine's player-record vector `+0x171`, 8-byte entries;
    /// WORLD-01-5): the upgraded necromancers (unit 0x50F) that died and come back once a day at
    /// the midnight gate, consumed entry by entry. Saved in the player record of chunk `0x15`
    /// (sf-gamesave rtssave). Hashed only while a player holds an entry.
    pub midnight: BTreeMap<u16, Vec<crate::midnight::MidnightRecord>>,
    /// Each building's running upgrade with its ticks left and its stored summon count
    /// (the building tool box's map `+0xcb2e`, 0x006d6f50 / 0x006daef0).
    pub upgrading: BTreeMap<u16, crate::rts::upgrades::BuildingUpgrade>,
    /// What the map load wants the player told about the map's own data (ours): the notes of the
    /// one chunk-`0x0B` reader `0x006DA6E0` - a version the engine never opens, a trailing
    /// partial record it never reads. Not saved and not hashed: it describes the map file, not
    /// the world.
    pub map_notes: Vec<String>,
    /// The map's monuments re-kinded to the seats' chosen races (FACTION-02-4, ours): every copy
    /// of the map document the game reads again (the renderer's, a save's) takes the same
    /// re-kinds ([`substitute::apply`]). Not hashed: the objects and slots carry the kinds.
    pub rekinds: Vec<substitute::Rekind>,
}

impl crate::sync::SyncHash for RtsState {
    fn sync_hash(&self, h: &mut crate::sync::SyncHasher) {
        let RtsState {
            // The catalogues of the install.
            catalog: _catalog,
            footprints: _footprints,
            stocks,
            objects,
            monuments,
            bound_places,
            rally_follow,
            top_up_hold,
            records,
            entry_claims,
            workers,
            reserved,
            build_backlog,
            selection_sites,
            // Output buffer (Subsystem::Outputs).
            events: _events,
            power,
            production_workers,
            army_level,
            fast_build,
            dev_fast_build,
            dev_ignore_requirements,
            hunts,
            meat,
            corpses,
            building_data,
            banks,
            marked,
            falling,
            fallen_count,
            upgrades,
            upgrading,
            midnight,
            // A note about the map file, not world state.
            map_notes: _map_notes,
            // The map document's patch; the objects and slots above carry its kinds.
            rekinds: _rekinds,
        } = self;
        h.debug(stocks);
        h.debug(objects);
        h.debug(monuments);
        h.debug(bound_places);
        h.debug(rally_follow);
        // Hashed only while set (a queued plan waits): with no queue the hash is what it was.
        if *top_up_hold {
            h.debug(&"top_up_hold");
        }
        h.debug(records);
        h.debug(entry_claims);
        h.debug(workers);
        h.debug(reserved);
        h.debug(build_backlog);
        // Hashed only while a worker-row site stands unfinished: without one the hash is what it was.
        if !selection_sites.is_empty() {
            h.debug(selection_sites);
        }
        // The default (full) power pair is the same as no entry (the fallback of
        // `power_of`); hash the map without those so a world that holds the full pair and one
        // that leaves the entry out agree (SAVE-01-T16, CAMPAIGN-01-24).
        if power.is_empty() {
            h.debug(power);
        } else {
            let full = (monument::POWER_MAX, monument::POWER_MAX);
            let canonical: std::collections::BTreeMap<u16, (u32, u32)> = power
                .iter()
                .filter(|(_, pair)| **pair != full)
                .map(|(player, pair)| (*player, *pair))
                .collect();
            h.debug(&canonical);
        }
        h.debug(production_workers);
        h.debug(army_level);
        h.bool(*fast_build);
        h.debug(dev_fast_build);
        h.debug(dev_ignore_requirements);
        h.debug(hunts);
        h.debug(meat);
        h.debug(corpses);
        h.debug(building_data);
        h.debug(banks);
        h.debug(marked);
        h.debug(falling);
        h.u32(*fallen_count);
        h.debug(upgrades);
        h.debug(upgrading);
        // Hashed only while a player holds a midnight entry (WORLD-01-5): without one the hash
        // is what it was.
        if !midnight.is_empty() {
            h.debug(midnight);
        }
    }

    fn sync_outputs(&self, h: &mut crate::sync::SyncHasher) {
        h.debug(&self.events);
    }
}

impl RtsState {
    /// Set up from a map: its gatherable objects and its specials (empty slots).
    pub fn from_map(
        doc: &sf_map::MapDocument,
        catalog: Option<Arc<RtsCatalog>>,
        footprints: Option<Arc<FootprintCatalog>>,
        slot_timer: u16,
    ) -> RtsState {
        let empty = BTreeMap::new();
        let amounts = catalog.as_ref().map_or(&empty, |c| &c.object_amount);
        let objects = MapObjects::from_map(doc, amounts);
        let monuments = objects
            .specials
            .iter()
            .map(|s| (s.id, Monument::placed_with(s, slot_timer)))
            .collect();
        RtsState {
            catalog,
            footprints,
            objects,
            monuments,
            ..RtsState::default()
        }
    }

    /// A player's rune power `(current, max)`.
    pub fn power_of(&self, player: u16) -> (u32, u32) {
        self.power
            .get(&player)
            .copied()
            .unwrap_or((monument::POWER_MAX, monument::POWER_MAX))
    }

    /// Add `amount` raw points to a player's current rune power, capped at its maximum, and
    /// answer the new current value. A mod's `AddRunePower` writes the player record's field
    /// (SFSF's `runepower_current += n`); the engine's own adder 0x006A2AD0 takes units and
    /// caps the same way.
    pub fn add_rune_power(&mut self, player: u16, amount: u32) -> u32 {
        let e = self
            .power
            .entry(player)
            .or_insert((monument::POWER_MAX, monument::POWER_MAX));
        e.0 = e.0.saturating_add(amount).min(e.1);
        e.0
    }

    /// Take `amount` raw points off a player's current rune power (0x006A1C60), down to 0.
    pub fn spend_power(&mut self, player: u16, amount: u32) {
        let e = self
            .power
            .entry(player)
            .or_insert((monument::POWER_MAX, monument::POWER_MAX));
        e.0 = e.0.saturating_sub(amount);
    }

    pub fn take_events(&mut self) -> Vec<RtsEvent> {
        std::mem::take(&mut self.events)
    }

    /// Clear the entry claim on `cell` of `building` and its record's occupant word (0x006DA9C0:
    /// the figure leaves the entry). A record without the vector, or with another cell, is left
    /// as it is (SAVE-01-T56).
    pub fn clear_entry_claim(&mut self, building: u16, x: u16, y: u16) {
        self.entry_claims.remove(&(building, x, y));
        let Some(record) = self.records.get_mut(&building) else {
            return;
        };
        let c = &mut record.carried;
        let n = c
            .get(4..6)
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map_or(0, |b| usize::from(u16::from_le_bytes(b)));
        for k in 0..n {
            let at = 6 + k * 7;
            let Some(entry) = c.get_mut(at..at + 7) else {
                break;
            };
            let ex = entry
                .get(0..2)
                .and_then(|b| <[u8; 2]>::try_from(b).ok())
                .map(u16::from_le_bytes);
            let ey = entry
                .get(2..4)
                .and_then(|b| <[u8; 2]>::try_from(b).ok())
                .map(u16::from_le_bytes);
            if (ex, ey) == (Some(x), Some(y)) {
                if let Some(word) = entry.get_mut(5..7) {
                    word.copy_from_slice(&0u16.to_le_bytes());
                }
            }
        }
    }

    /// The monument slot standing on (or nearest within 6 of) `cell`.
    pub fn monument_at(&self, cell: Cell) -> Option<u16> {
        self.monuments
            .values()
            .map(|m| (crate::buildings::engine_distance(m.cell, cell), m.object))
            .filter(|(d, _)| *d <= 6)
            .min()
            .map(|(_, id)| id)
    }
}

impl crate::world::World {
    /// Give the world its RTS state for `doc`: the map's objects and slots, and a complete,
    /// unowned record for every building the map places (what a new game's building table holds,
    /// SAVE-01-T3).
    pub fn init_rts(
        &mut self,
        doc: &sf_map::MapDocument,
        catalog: Option<Arc<RtsCatalog>>,
        footprints: Option<Arc<FootprintCatalog>>,
    ) {
        self.rts = RtsState::from_map(doc, catalog, footprints, self.rules.slot_timer);
        // The terrain rows rewrite the tile table's walk costs at load (0x0074F780 runs in the
        // engine's load order before anything is placed; WORLD-01-02).
        if let Some(terrain) = self.rts.catalog.as_deref().map(|c| &c.terrain) {
            self.grid.apply_terrain_costs(terrain);
        }
        let placed: Vec<(u16, crate::buildings::Building)> =
            self.buildings.iter().map(|(i, b)| (i, *b)).collect();
        // The map's buildings (chunk `0x0B`) with their angle and level, from the one reader the
        // world's table also uses (0x006DA6E0): version 3, else 2, else 1, whole records only,
        // the level byte at `+9` (1 on a version-1 record). A building of the table that the map
        // does not place - a save's own record for a site the player raised - takes no map row
        // here: its record comes from the save's building chunk (`rtssave::apply`), which carries
        // its own level and angle. Before, such a building was silently given level 1 and angle 0.
        let map = crate::buildings::map_buildings(doc);
        self.rts.map_notes = map.warning().into_iter().collect();
        let mut placements: BTreeMap<u16, (u16, u8)> = BTreeMap::new();
        for (i, b) in map.buildings.iter().enumerate() {
            if let Ok(index) = u16::try_from(i + 1) {
                placements.insert(index, (b.angle, b.level));
            }
        }
        for (index, b) in placed {
            let Some(&(angle, level)) = placements.get(&index) else {
                continue;
            };
            let def = self
                .rts
                .catalog
                .as_ref()
                .and_then(|c| c.buildings.get(&b.kind).cloned())
                .unwrap_or_default();
            let life_max = self
                .rts
                .catalog
                .as_ref()
                .map_or(def.life, |c| c.building_life(def.life, level));
            self.rts.records.insert(
                index,
                BuildingRecord {
                    cell: b.cell,
                    owner: b.owner,
                    kind: b.kind,
                    race: def.race,
                    flags: construction::building_flags::COMPLETE
                        | construction::building_flags::STANDING,
                    build_max: def.build_work(),
                    // Complete and unpaid (0x006D6A80's `argument 6 = 1` branch): the add sets the
                    // life and its current maximum to the level-scaled `life_max` - not
                    // `life_max + 1`, which is a site's completion (0x006E4020, RTS-01-11).
                    health: life_max,
                    life_current_max: life_max,
                    life_max,
                    max_workers: def.max_workers,
                    level,
                    angle,
                    ..BuildingRecord::default()
                },
            );
        }
        // The map's tower crews (RTS-01-40) are made by `World::populate_from_map`, after the map's
        // figures: made here they would take the first free slots and shift every map figure's id.
    }

    /// Set a cell's **work mark**: the engine's cell flag `0x100`. The sow search (`0x006E9070`),
    /// a gatherer's chosen object and a forester's plant cell all mark theirs; the sow
    /// (`0x006E8ED0`), the harvest and the take's end clear it. The flag is part of the cell array
    /// (`0x1A/s0`), so a save carries the mark, and [`World::adopt_loaded_marks`] rebuilds the
    /// world's set from it after a load (RTS-01-23's "a load starts from a clean mark set" is the
    /// old behaviour this replaces).
    pub fn mark_work(&mut self, cell: Cell) {
        self.rts.marked.insert(cell);
        self.grid.or_flags(cell, cf::WORK);
    }

    /// Clear a cell's work mark (the same flag the engine clears with the marked cell).
    pub fn unmark_work(&mut self, cell: Cell) {
        self.rts.marked.remove(&cell);
        self.grid.clear_flags(cell, cf::WORK);
    }

    /// The cells whose work mark stands now, in cell order.
    pub fn work_marks(&self) -> impl Iterator<Item = Cell> + '_ {
        self.rts.marked.iter().copied()
    }

    /// After a load: rebuild the world's work-mark set from the cells chunk's `0x100` flags, so a
    /// farmer walking to its sow cell, a chosen tree or a fish keeps its mark across a save (the
    /// engine's marks are in the cell array; `0x0074DD60` tests them there).
    pub fn adopt_loaded_marks(&mut self) {
        let size = self.grid.size();
        let mut marked = BTreeSet::new();
        for y in 0..size {
            for x in 0..size {
                let cell = Cell::new(x, y);
                if self.grid.flags(cell) & cf::WORK != 0 {
                    marked.insert(cell);
                }
            }
        }
        self.rts.marked = marked;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::job::JobTable;
    use crate::map::MapGrid;

    fn a_world() -> crate::World {
        crate::World::new(MapGrid::flat(16), JobTable::from_millis(&[]))
    }

    /// The mark is the cell array's `0x100` flag, not only a set in the world (RTS-01-23): it
    /// rides in chunk `0x1A/s0` and a load rebuilds the set from the flags.
    #[test]
    fn a_work_mark_is_a_cell_flag_and_comes_back_with_the_cells() {
        let cell = Cell::new(4, 5);
        let mut world = a_world();
        world.mark_work(cell);
        assert!(world.work_marks().eq([cell]));
        assert_ne!(world.grid.flags(cell) & cf::WORK, 0);

        let bytes = crate::savegame::write_cells(&world.grid);
        let mut loaded = a_world();
        crate::savegame::read_cells(&mut loaded.grid, &bytes).unwrap();
        assert!(
            loaded.rts.marked.is_empty(),
            "the set is not saved, it is rebuilt from the flags"
        );
        loaded.adopt_loaded_marks();
        assert!(loaded.work_marks().eq([cell]));

        world.unmark_work(cell);
        assert!(world.work_marks().next().is_none());
        assert_eq!(world.grid.flags(cell) & cf::WORK, 0);
    }
}

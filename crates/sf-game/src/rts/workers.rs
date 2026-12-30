// SPDX-License-Identifier: GPL-3.0-or-later
//! The workers' jobs (RTS-01-06..-09): gathering, carrying home and delivering, building, and
//! working for a building.
//!
//! The chains are the ones T-001 shows (FIG-JOB-13); the handler rules are read from the
//! woodcutter's handlers (search 0x006EF320, cut 0x006EF1B0, walk home 0x006F1EF0, drop
//! 0x006EF7D0) and are the same for the stone and ore chains (0x006EE5F0, 0x006EE4B0,
//! 0x006EEAD0, 0x006EC2A0, 0x006EC4C0, 0x006EBFD0).

use crate::buildings::engine_distance;
use crate::figure::{figure_flags, Cell};
use crate::job::{job_flags, JobId, JobRecord, JobTarget};
use crate::map::cell_flags as cf;
use crate::rts::gathering;
use crate::rts::goods::{good, side_of_race};
use crate::rts::objects::Resource;
use crate::rts::{is_civilian, task, RtsEvent};
use crate::world::{Planner, World};

/// The building types the engine's door test accepts (0x006C7530, 29 types): only these send an
/// arriving worker into job 68. The data also gives type 18 a `SpecialWalkJobDuration`, which the
/// engine never reads (RACE-01-37).
pub const DOOR_TYPES: [u8; 29] = [
    0x05, 0x06, 0x08, 0x0f, 0x11, 0x1a, 0x22, 0x24, 0x2e, 0x2f, 0x30, 0x34, 0x35, 0x37, 0x3e, 0x3f,
    0x42, 0x44, 0x46, 0x4b, 0x4f, 0x53, 0x5a, 0x5b, 0x5d, 0x5e, 0x60, 100, 0x89,
];

/// The jobs a worker does inside its building: the engine's drawing puts a figure in one of them
/// on the building's last work bone (0x007DCFB0's first list, cases sent to 0x007DCC30). A worker
/// in one of them at a door building comes out through the door when it is ordered away (job 69,
/// RACE-01-38); one walking outside (a carrier on its way to a store) does not.
pub const INSIDE_JOBS: [u16; 14] = [5, 28, 37, 44, 47, 48, 56, 57, 62, 63, 119, 120, 134, 135];

/// What a gatherer finds within this distance of its work area (0x006EF320: 30).
pub const SEARCH_RADIUS: u16 = 30;
/// One delivery adds this much of the good (0x006EF7D0 and the other drop handlers: 10).
pub const DELIVERY: u32 = 10;
/// One take from an object (0x006EF1B0: 10 of the object's amount).
pub const TAKE: u16 = 10;
/// The work a gather needs before the take (0x006EF1B0: 1000).
pub const WORK_NEEDED: u16 = 1000;

/// Job ids of the RTS chains (FIG-JOB-03).
pub mod jobs {
    use crate::job::JobId;
    pub const NOTHING: JobId = JobId(1);
    pub const STEP_ASIDE: JobId = JobId(2);
    pub const WOOD_DROP: JobId = JobId(10);
    pub const GOTO_WORK: JobId = JobId(13);
    /// Going in at a building's door (kGdJobEnterBuilding, 0x006E25A0; RACE-01-37).
    pub const ENTER_BUILDING: JobId = JobId(68);
    /// Coming out of a building's door (kGdJobLeaveBuilding, setup 0x006E2640, handler
    /// 0x006E8AE0; RACE-01-38).
    pub const EXIT_BUILDING: JobId = JobId(69);
    pub const BUILDER_WALK: JobId = JobId(17);
    pub const BUILDER_BUILD: JobId = JobId(18);
    pub const WOOD_SEARCH: JobId = JobId(23);
    pub const WOOD_WALK: JobId = JobId(24);
    pub const WOOD_CUT: JobId = JobId(26);
    pub const WOOD_HOME: JobId = JobId(27);
    pub const MINER_WALK: JobId = JobId(29);
    pub const STONE_DROP: JobId = JobId(30);
    pub const STONE_SEARCH: JobId = JobId(32);
    pub const STONE_WALK: JobId = JobId(33);
    /// StoneMinerCheckStone (0x006EE340): the check between the walk and the crush, FIG-JOB-03.
    pub const STONE_CHECK: JobId = JobId(34);
    pub const STONE_CRUSH: JobId = JobId(35);
    pub const STONE_HOME: JobId = JobId(36);
    pub const MINER_HOME: JobId = JobId(45);
    pub const MINER_SEARCH: JobId = JobId(112);
    pub const MINER_WORK: JobId = JobId(113);
    pub const WAR_TOWER_IDLE: JobId = JobId(142);
    /// The first jobs of the production workers (0x006EDA00): 119 at the forges and armouries,
    /// 62 at the shrines and temples, 28 at building 137: they wait for work (the search jobs
    /// 0x006ED7E0, 0x006ECBC0, 0x006E7CD0).
    pub const PRODUCTION: [JobId; 3] = [JobId(119), JobId(62), JobId(28)];
    /// Their work jobs, in the same order (120 SmithWork 0x006ED900, 63 PriestWork 0x006ECCA0,
    /// 37 ClubMakerWork 0x006E7DD0).
    pub const PRODUCTION_WORK: [JobId; 3] = [JobId(120), JobId(63), JobId(37)];
    /// The elves' forester (building 0x17, RTS-01-29; FIG-JOB-03): search 76 (0x006EA3F0),
    /// walk 77, check 75 (0x006EA150), plant 78 (0x006EA220), walk home 79.
    pub const FORESTER_SEARCH: JobId = JobId(76);
    pub const FORESTER_WALK: JobId = JobId(77);
    pub const FORESTER_CHECK: JobId = JobId(75);
    pub const FORESTER_PLANT: JobId = JobId(78);
    pub const FORESTER_WALK_HOME: JobId = JobId(79);
    /// The trolls' corpse collector (building 0x52, RTS-01-30): search 19 (0x006E8290), walk
    /// 16, check 31 (0x006E7EC0), cut 87 (0x006E8140), walk to the store 88, walk home 80, drop
    /// 92 (0x006E7FB0).
    pub const CORPSE_SEARCH: JobId = JobId(19);
    pub const CORPSE_WALK: JobId = JobId(16);
    pub const CORPSE_CHECK: JobId = JobId(31);
    pub const CORPSE_CUT: JobId = JobId(87);
    pub const CORPSE_WALK_TO_STORE: JobId = JobId(88);
    pub const CORPSE_WALK_HOME: JobId = JobId(80);
    pub const CORPSE_DROP: JobId = JobId(92);
}

/// The jobs of one gathering chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chain {
    pub resource: Resource,
    pub search: JobId,
    pub walk: JobId,
    /// The check job between the walk and the work, where the chain has one (the stone
    /// chain's 34, 0x006EE340); the walk's arrival enters it instead of the work.
    pub check_job: Option<JobId>,
    pub work: JobId,
    pub home: JobId,
    /// The stoop-and-drop job at home; `None` delivers on arrival (the miner: 45 -> 112).
    pub drop: Option<JobId>,
    /// The walk to a refinery instead of home (93, 72, 49: 0x006F1EF0, 0x006F0C40,
    /// 0x006EFE10), which ends as the walk home does (RTS-01-26).
    pub deliver: JobId,
    /// Job flags of the walk to the object [trace T-001: 24 `0x20`, 33 `0x420`, 29 `0x20`].
    pub walk_flags: u16,
}

pub const WOOD: Chain = Chain {
    resource: Resource::Tree,
    search: jobs::WOOD_SEARCH,
    walk: jobs::WOOD_WALK,
    check_job: None,
    work: jobs::WOOD_CUT,
    home: jobs::WOOD_HOME,
    drop: Some(jobs::WOOD_DROP),
    deliver: crate::rts::economy::jobs::WOOD_WALK_TO_STORE,
    walk_flags: job_flags::RUN_MODE,
};

pub const STONE: Chain = Chain {
    resource: Resource::Stone,
    search: jobs::STONE_SEARCH,
    walk: jobs::STONE_WALK,
    check_job: Some(jobs::STONE_CHECK),
    work: jobs::STONE_CRUSH,
    home: jobs::STONE_HOME,
    drop: Some(jobs::STONE_DROP),
    deliver: crate::rts::economy::jobs::STONE_WALK_TO_STORE,
    walk_flags: job_flags::RUN_MODE,
};

pub const IRON: Chain = Chain {
    resource: Resource::Iron,
    search: jobs::MINER_SEARCH,
    walk: jobs::MINER_WALK,
    check_job: None,
    work: jobs::MINER_WORK,
    home: jobs::MINER_HOME,
    drop: None,
    deliver: crate::rts::economy::jobs::MINER_WALK_TO_STORE,
    walk_flags: job_flags::RUN_MODE,
};

impl Chain {
    pub fn of(resource: Resource) -> Chain {
        match resource {
            Resource::Tree => WOOD,
            Resource::Stone => STONE,
            Resource::Iron => IRON,
        }
    }

    /// The chain a job id belongs to.
    pub fn of_job(id: JobId) -> Option<Chain> {
        [WOOD, STONE, IRON].into_iter().find(|c| {
            [c.search, c.walk, c.work, c.home, c.deliver].contains(&id)
                || c.drop == Some(id)
                || c.check_job == Some(id)
        })
    }
}

/// A gatherer that found nothing waits where it stands while it is nearer than this to its
/// building (0x006EF320, 0x006EE5F0, 0x006EC2A0: `< 9`).
const WAIT_BY_HOME: u16 = 9;

/// Whether a gatherer waits out its search's time with nothing to gather. A search just entered
/// has one tick ([`World::enter_search`]) and is no wait.
fn waits_for_work(f: &crate::figure::Figure) -> bool {
    f.anim_length > 1 && [WOOD, STONE, IRON].iter().any(|c| c.search == f.job.id)
}

/// Where a gatherer's walk home ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Home {
    /// The worker's own building or a refinery near it.
    Building { job: JobId, to: u16, door: Cell },
    /// The nearest monument its player holds.
    Monument { id: u16, spot: Cell },
}

/// What the engine keeps as a worker's x-data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkerData {
    /// The cell the search looks around (x-data 3/4: the clicked object, the home).
    pub area: Cell,
    /// The object being worked (x-data `0x1A`).
    pub target: u16,
    /// Work done on the object (x-data `0x0E`).
    pub work: u16,
    /// 0 working, 1 ready to take (x-data 5); the strokes counted by the economy's work jobs.
    pub phase: u8,
    /// The building the carried good goes to (x-data `0x10`, the drop's `0x1A`): the worker's
    /// own, a refinery or a food store (RTS-01-25).
    pub deliver_to: u16,
    /// The farmer's next place in the offset table to try sowing (x-data `0x0F`, RTS-01-23).
    pub ring: u16,
    /// The forester's plant runs on the current cell (x-data `0x0B`, RTS-01-29); the job's group
    /// starts it at 0 for every new cell, and the fifth run plants.
    pub plants: u8,
    /// The builder's strokes on a damaged building since the last payment (x-data 5 of the
    /// builder, 0x006E4020's count; RTS-01-36). Construction strokes do not touch it.
    pub repair_strokes: u8,
}

/// The work one stroke adds (0x006E00B0): 25 for a plain worker, 200 for the master kinds 13,
/// 18, 19, else 65. [trace T-001: a worker cuts 400 ticks, a woodcutter 160]
pub fn stroke_work(kind: u8) -> u16 {
    match kind {
        task::WORKER => 25,
        13 | 18 | 19 => 200,
        _ => 65,
    }
}

/// The equipment slot a worker's body sits in (the chest slot).
pub const BODY_SLOT: usize = 2;

/// The body item of a worker of an engine race (1 human, 2 dwarf, 3 elf, 4 troll, 5 orc,
/// 6 dark elf): `(plain, employed)`. A plain worker wears the first (0x006F83D0: 81, 463, 87,
/// 1358, 472, 476), one that starts work at a building the second (0x006F84C1: 82, 464, 88,
/// 1359, 486, 477); `sql_item.lua` gives them the `figure_<race>_worker` and
/// `figure_<race>_worker_advanced` meshes.
/// The worker body items the engine hard-codes (plain, employed); `None` for a race it has no
/// row for. Mod races may override the pair in chunk 2038 (`RtsCatalog::worker_body`).
pub fn worker_body(race: u8) -> Option<(u16, u16)> {
    match race {
        1 => Some((81, 82)),
        2 => Some((463, 464)),
        3 => Some((87, 88)),
        4 => Some((1358, 1359)),
        5 => Some((472, 486)),
        6 => Some((476, 477)),
        _ => None,
    }
}

/// Put the race's worker body on a figure: `body` is the plain/employed pair the world resolved
/// for the figure's race (chunk 2038, else the engine race's hard-coded pair).
pub fn dress_worker(f: &mut crate::figure::Figure, body: Option<(u16, u16)>, employed: bool) {
    if let Some((plain, advanced)) = body {
        if let Some(slot) = f.equipment.get_mut(BODY_SLOT) {
            *slot = if employed { advanced } else { plain };
        }
    }
}

/// The trade a worker takes up at its building's work place (RTS-01-07, -11: the figure kind
/// the workplace table gives). The names are the player-facing labels of those kinds; the
/// engine does not keep them in the item/unit text tables, so the wording is ours except where
/// the game's own text names the trade (18 "Master Woodcutter", 4 "Stonecutter", 6 "Blacksmith").
/// A plain worker (kind 2) has no trade.
pub fn role_name(kind: u8) -> Option<&'static str> {
    Some(match kind {
        task::WORKER => return None,
        3 => "Woodcutter",
        18 => "Master Woodcutter",
        4 => "Stonecutter",
        5 => "Miner",
        6 => "Blacksmith",
        22 => "Priest",
        30 => "Club Maker",
        7 => "Sawyer",
        15 => "Breeder",
        24 => "Storekeeper",
        16 | 32 => "Fisher",
        26 => "Farmer",
        23 => "Smelter",
        21 => "Shrine Worker",
        25 => "Gatherer",
        27 => "Forester",
        29 => "Corpse Collector",
        13 => "Master Hunter",
        14 => "Hunter",
        _ => return None,
    })
}

/// The tool items of the workers by engine race (row) and tool index (column): the engine's
/// table at 0x00BCA098 (7 rows of 22 words), read by the equip helper 0x006FD783, which puts
/// column `a` in the melee slot (1) and column `b` in the ranged slot (3). Human: 2682 the
/// woodcutter's axe (5), 2681 the pick (6), 1402 the hunter's bow (8) [trace T-001: the human
/// hunters carry 1402 in slot 3, ranged 5..10 at range 2..10], 3301 / 3302 the smith's tools.
pub const TOOLS: [[u16; 22]; 7] = [
    [0; 22],
    [
        0, 1401, 2680, 2332, 2333, 2682, 2681, 2683, 1402, 3301, 3302, 0, 2987, 3297, 3299, 3482,
        0, 0, 0, 0, 3478, 0,
    ],
    [
        0, 2684, 0, 0, 0, 0, 2685, 0, 0, 3036, 3037, 0, 0, 3039, 3040, 0, 0, 3035, 3038, 0, 3039, 0,
    ],
    [
        0, 1401, 2680, 0, 0, 1400, 0, 0, 2144, 0, 0, 2986, 2987, 0, 0, 0, 2144, 0, 0, 0, 0, 3479,
    ],
    [
        0, 2689, 2747, 0, 0, 2747, 2690, 0, 2985, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3295, 3296, 0, 0,
    ],
    [
        0, 1399, 1405, 2687, 2688, 1405, 2690, 0, 2977, 3288, 3293, 0, 0, 0, 3291, 0, 0, 0, 3294,
        3292, 3290, 3480,
    ],
    [
        0, 1403, 2686, 0, 0, 0, 58, 0, 0, 3281, 3289, 0, 0, 3284, 3286, 3481, 0, 0, 0, 0, 3478, 0,
    ],
];

/// The tool index a plain worker (kind 2) holds in its hand: the engine puts it on a worker
/// when the figure is made (0x006F6082 and 0x0070002E, kind 2) and again each time a trade's
/// end or a cancelled build turns the worker back into a plain one (0x006FD767 = tool 1 in the
/// hand, none ranged, then the plain body 0x006F83D0; the cancel 0x006E43A0, the finished
/// trades 0x006E46C0 and its kin). A worker that builds is such a worker: it holds the tool
/// while it works the site. Human 1401, dwarf 2684, elf 1401, troll 2689, orc 1399, dark elf
/// 1403 in [`TOOLS`].
pub const HAND_TOOL: usize = 1;

/// Put the race's tools `hand` (melee slot) and `ranged` (ranged slot) on a worker's figure
/// (0x006FD783: tool table 0x00BCA098; index 0 empties the slot) and set its weapon blocks.
/// `engine_race` is the row of the tool table the figure's race reads (FACTION-01).
pub(crate) fn give_tools(
    units: Option<&crate::units::UnitCatalog>,
    f: &mut crate::figure::Figure,
    engine_race: u8,
    hand: usize,
    ranged: usize,
) {
    let race = engine_race;
    for (slot, column) in [
        (crate::units::MELEE_SLOT, hand),
        (crate::units::RANGED_SLOT, ranged),
    ] {
        let item = tool(race, column);
        match units {
            Some(u) => {
                let at = u8::try_from(slot).unwrap_or(0);
                u.unwear(f, at);
                if item != 0 {
                    u.wear(f, at, item);
                }
            }
            None => {
                if let Some(s) = f.equipment.get_mut(slot) {
                    *s = item;
                }
            }
        }
    }
    if let Some(u) = units {
        u.arm(f, true);
    }
}

/// The tool item of a race at a tool index (0 = none).
pub fn tool(race: u8, index: usize) -> u16 {
    TOOLS
        .get(usize::from(race))
        .and_then(|row| row.get(index))
        .copied()
        .unwrap_or(0)
}

/// The tool indices a worker takes up when it starts work at a building type (0x006EDA00:
/// woodcutters 5, quarries and mines 6 in the hand, hunters 8 (the bow) in the ranged slot, the
/// forges 9 (0x12 at a **troll** building: the record's race byte, 0x006C6820, is 4 = troll in the
/// engine's numbering) and building 0x22 0x10 in the ranged slot; the
/// economy (RTS-01-23..-28): fishers 3 (the net), smelters 0xE, the dwarves' stonemason 9 and
/// 0x11, a food store 0x12 when it is a dwarf's or troll's, a shrine worker of the humans or dark
/// elves 0xF, the gatherer 0xB, the orcs' club maker (building 0x89) 0x12 in the ranged slot; the
/// others none). `None` where the body makes no tool call, so the worker keeps what it holds (its
/// [`HAND_TOOL`]): the trolls' corpse collector (building 0x52) and a shrine worker of the dwarves
/// or trolls.
pub fn work_tools(building: u8, race: u8, building_race: u8) -> Option<(usize, usize)> {
    Some(match building {
        4 | 0x18 | 0x1C | 0x3D | 0x4D => (5, 0),
        7 | 0x2C | 0x4E | 0x58 | 0x0E | 0x31 | 0x33 | 0x43 | 0x59 | 0x5F => (6, 0),
        9 | 0x1D | 0x1F | 0x40 | 0x50 => (0, 8),
        // A troll forge (race byte 4; 1 human, 2 dwarf, 3 elf, 4 troll, 5 orc, 6 dark elf).
        0x35 | 0x44 | 0x4B | 0x53 | 0x60 if building_race == 4 => (0x12, 0),
        0x35 | 0x44 | 0x4B | 0x53 | 0x60 => (0, 9),
        0x22 => (0, 0x10),
        0x0A | 0x0B | 0x41 => (3, 0),
        0x0F | 0x34 | 0x3E | 0x5E => (0x0E, 0),
        0x2E => (9, 0x11),
        8 | 0x1A | 0x2F | 0x3F | 0x4F | 0x5B if matches!(building_race, 2 | 4) => (0x12, 0),
        0x10 | 0x1B | 0x45 | 99 if matches!(race, 1 | 6) => (0x0F, 0),
        0x10 | 0x1B | 0x45 | 99 if !matches!(race, 3 | 5) => return None,
        0x21 => (0x0B, 0),
        0x52 => return None,
        0x89 => (0, 0x12),
        _ => (0, 0),
    })
}

/// The good a carried good is delivered as.
pub fn delivered(carried: u8) -> u8 {
    match carried {
        good::LOG => good::WOOD,
        good::MEAT | good::FISH | good::GRAIN | good::MUSHROOM => good::FOOD,
        other => other,
    }
}

/// How a walk step went.
pub(crate) enum Walked {
    Stepped,
    Arrived,
    NoWay,
}

impl World {
    /// Order a worker to gather from an object (an order on a tree, a stone or ore): the walk to
    /// it starts the chain [INPUT-01-07, trace T-001: job 24 / 33 with target `{3, object}`].
    ///
    /// An order of its own takes a figure out of its formation (0x006FBC91 calls the cancel
    /// 0x006FA3CE, FORMATION-01-03).
    pub fn order_gather(&mut self, index: u16, object: u16) -> bool {
        let Some(obj) = self.rts.objects.resources.get(&object).copied() else {
            return false;
        };
        let Some(resource) = Resource::of_type(obj.kind) else {
            return false;
        };
        // The order's own test (0x006F8AFF, the cursor's too): a tree with at least one take left
        // and of cutting size.
        if resource == Resource::Tree && !obj.takes_gather_order() {
            return false;
        }
        if !self.is_worker(index) {
            return false;
        }
        self.leave_formation(index);
        let chain = Chain::of(resource);
        self.leave_unless_gathering(index, resource);
        self.release_reservation(index);
        // An immediate gather command supersedes any pending record (the activity cancel of
        // the gather orders); entering the walk itself leaves the record alone.
        if let Some(f) = self.figure_mut(index) {
            f.next_job = JobRecord::default();
        }
        let data = self.rts.workers.entry(index).or_default();
        data.area = obj.cell;
        data.work = 0;
        data.phase = 0;
        data.target = object;
        self.rts.reserved.insert(object);
        let Some(spot) = self.stand_by(index, obj.cell) else {
            self.rts.reserved.remove(&object);
            return false;
        };
        self.drop_carried_good(index);
        self.enter(
            index,
            chain.walk,
            chain.walk_flags,
            object_target(object),
            spot,
            0,
            0,
        );
        true
    }

    /// A worker taken to a different work job loses the good it carries (O5-24, RTS-01-20).
    ///
    /// **Engine:** only the three area gather orders write the carried-good byte (`+421`, writer
    /// 0x006B6AA0) at the order (0x006FB12A / 0x006FB1CC / 0x006FB26E); the go-to-work, build,
    /// repair and object-gather orders, the walks and the stop have no such write, and a job start
    /// does not clear it (the job handlers write it only inside their own chain). **Owner's rule
    /// (2026-11-22, ours):** every order or automatic assignment that starts another work job -
    /// the object gather, go-to-work, a build or repair walk, the top-up's pick of an idle worker
    /// - drops the good too; a plain walk or stop keeps it.
    pub(crate) fn drop_carried_good(&mut self, index: u16) {
        if let Some(f) = self.figure_mut(index) {
            f.good = 0;
        }
    }

    /// `0xFA2..0xFA4`: gather the nearest `resource` around `cell` (the chain's search step).
    ///
    /// The three area orders (0x006FB12A/-B1CC/-B26E) cancel the figure's activity first
    /// (0x006FA3CE), so a member leaves its formation (FORMATION-01-03).
    pub fn order_gather_area(&mut self, index: u16, cell: Cell, resource: Resource) -> bool {
        if !self.is_worker(index) {
            return false;
        }
        self.leave_formation(index);
        self.leave_unless_gathering(index, resource);
        self.release_reservation(index);
        if let Some(f) = self.figure_mut(index) {
            f.next_job = JobRecord::default();
        }
        // The three area orders (collect iron / stone / wood, 0x006FB12A, 0x006FB1CC,
        // 0x006FB26E) write the carried-good byte to 0 after the cancel: the engine's own drop.
        self.drop_carried_good(index);
        let data = self.rts.workers.entry(index).or_default();
        data.area = cell;
        data.work = 0;
        data.phase = 0;
        let chain = Chain::of(resource);
        self.enter(index, chain.search, 0, JobTarget::default(), cell, 0, 1);
        true
    }

    /// After a load: the workers' extra data from their job records (the object a gatherer
    /// works or walks to is its job target; the save's x-data is not read, draft).
    pub fn adopt_loaded_workers(&mut self) {
        self.adopt_loaded_hunters();
        self.adopt_loaded_collectors();
        self.adopt_loaded_economy();
        let found: Vec<(u16, u16, Cell, bool)> = self
            .figures()
            .filter(|(_, f)| !f.is_free() && is_civilian(f.job.task))
            .map(|(i, f)| (i, f.job.target, f.cell, gathering(f.job.id)))
            .filter(|(_, t, _, _)| t.kind == 3)
            .map(|(i, t, at, busy)| {
                let cell = self
                    .rts
                    .objects
                    .resources
                    .get(&t.index)
                    .map_or(at, |o| o.cell);
                (i, t.index, cell, busy)
            })
            .collect();
        for (i, object, cell, busy) in found {
            let d = self.rts.workers.entry(i).or_default();
            d.target = object;
            d.area = cell;
            if busy && self.rts.objects.resources.contains_key(&object) {
                self.rts.reserved.insert(object);
            }
        }
    }

    /// A worker employed elsewhere than at a gatherer's building of `resource` leaves its
    /// workplace before it gathers.
    fn leave_unless_gathering(&mut self, index: u16, resource: Resource) {
        let building = self.figure(index).map_or(0, |f| f.building);
        let same = self.rts.records.get(&building).is_some_and(|r| {
            crate::rts::construction::workplace(self.engine_building(r.kind)).map(|w| w.work)
                == Some(crate::rts::construction::Work::Gather(resource))
        });
        if !same {
            self.leave_workplace(index);
        }
    }

    /// A civilian the player owns that is out in the world.
    pub fn is_worker(&self, index: u16) -> bool {
        self.figure(index).is_some_and(|f| {
            !f.is_free()
                && is_civilian(f.job.task)
                && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
        })
    }

    /// The trade an employed worker took up at its building's work place (RTS-01-07): the
    /// work-place kind as a player-facing name, else `None` for a plain or unassigned worker.
    pub fn worker_role(&self, index: u16) -> Option<&'static str> {
        let f = self.figure(index)?;
        if f.is_free()
            || f.building == 0
            || f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
        {
            return None;
        }
        role_name(f.job.task)
    }

    /// The **idle** workers of `player`, nearest `cell` first (RTS-01-10). The global build
    /// menu's crew pool and the construction top-up both use it.
    ///
    /// A worker is idle when its job is 1 Nothing or 2 StepAside, or when it stands by its
    /// building with nothing to gather: that one waits in its search job (0x006E3940 counts 23,
    /// 32 and 112 as idle jobs), its time set to the search's dwell, where a search just entered
    /// runs on the next tick. A worker that walks, gathers, hunts or builds is not idle.
    /// Workers in the site's sector come first, then the nearest, then the lowest slot: the order
    /// is total, and the sector test the site needs is not left to luck.
    pub fn nearest_idle_workers(&self, player: u16, cell: Cell, count: usize) -> Vec<u16> {
        let sector = self.grid.sector(cell);
        let mut found: Vec<(u8, u32, u16)> = self
            .figures()
            .filter(|(i, f)| {
                f.owner == player
                    && (f.job.id.0 <= jobs::STEP_ASIDE.0 || waits_for_work(f))
                    && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                    && self.is_worker(*i)
            })
            .map(|(i, f)| {
                (
                    u8::from(self.grid.sector(f.cell) != sector),
                    crate::buildings::engine_distance(cell, f.cell) as u32,
                    i,
                )
            })
            .collect();
        found.sort_unstable();
        found.truncate(count);
        found.into_iter().map(|(_, _, i)| i).collect()
    }

    /// A player order replaces a wood, stone or ore gatherer's job (the pending record becomes
    /// the job): the deposit it chose becomes choosable again and the worker forgets it.
    /// Ours (draft): the engine's mark `0x100` has no per-order release, but the path search's
    /// scratch clear (0x00751280, map-wide) wipes it as a side effect; see RTS-01-06.
    pub(crate) fn release_on_reorder(&mut self, index: u16, old: JobId, new: JobId) {
        let chain_job = |id: JobId| {
            [WOOD, STONE, IRON]
                .iter()
                .any(|c| c.walk == id || c.work == id)
        };
        if !chain_job(old) || chain_job(new) {
            return;
        }
        self.release_reservation(index);
        if let Some(d) = self.rts.workers.get_mut(&index) {
            d.target = 0;
            d.work = 0;
            d.phase = 0;
        }
    }

    fn release_reservation(&mut self, index: u16) {
        if let Some(d) = self.rts.workers.get(&index) {
            let t = d.target;
            self.rts.reserved.remove(&t);
        }
    }

    /// Enter an RTS job. `approach` > 0 walks up to `range` cells of `to` (pathing mode 2)
    /// instead of onto it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn enter(
        &mut self,
        index: u16,
        id: JobId,
        flags: u16,
        target: JobTarget,
        to: Cell,
        approach: u8,
        countdown: u16,
    ) {
        self.clear_route(index);
        if let Some(f) = self.figure_mut(index) {
            f.job.id = id;
            f.job.flags = flags;
            f.job.target = target;
            f.job.walk_to = (to.x, to.y);
            f.job.walking_mode = 1;
            f.job.pathing_mode = if approach > 0 { 2 } else { 1 };
            if approach > 0 {
                f.range_min = 1;
                f.range_max = approach;
            }
            // The pending record is not touched here: entering a job (SetMode 0x006E2180)
            // leaves it, and the switch that applies it clears it (FIG-JOB-04/-05). It stood
            // cleared here while the old switch gate applied every pending order at countdown
            // < 2 anyway; with the engine's gate a refused job's handler ends into the next
            // job (69 -> idle) and the waiting order must still be there to apply.
            f.path_code = crate::direction::PathCode::default();
            f.flags &= !figure_flags::NO_WAY_TO_TARGET;
            f.countdown = countdown;
            f.anim_length = countdown;
            if countdown == 0 {
                f.flags |= figure_flags::REDO;
            }
        }
    }

    /// Idle a civilian: job 1 Nothing with its dwell (`0xA0`) [trace T-001].
    pub(crate) fn civilian_idle(&mut self, index: u16) {
        let dwell = self.jobs.dwell(jobs::NOTHING).max(1);
        if let Some(f) = self.figure(index) {
            let at = f.cell;
            self.enter(
                index,
                jobs::NOTHING,
                job_flags::CHECK_BATTLE | job_flags::RUN_MODE,
                JobTarget::default(),
                at,
                0,
                dwell,
            );
        }
    }

    pub(crate) fn rts_walk(&mut self, index: u16, planner: &mut dyn Planner) -> Walked {
        // Steps, waits and swaps are the walk-step handler's (crate::collision).
        match self.walk_step(index, planner) {
            crate::collision::Walked::Moving => Walked::Stepped,
            crate::collision::Walked::Arrived => Walked::Arrived,
            crate::collision::Walked::NoWay => Walked::NoWay,
        }
    }

    /// Run the handler of an RTS job; `false` when the job is not one of them.
    pub(crate) fn rts_job(&mut self, index: u16, planner: &mut dyn Planner) -> bool {
        let Some(f) = self.figure(index) else {
            return false;
        };
        let id = f.job.id;
        if id == jobs::NOTHING {
            // Job 1's handler (0x006EC620) opens with the same master check the warrior idle
            // 0x006EEEB0 does: a figure that has a master walks after it instead of idling. Ours
            // only re-armed, so a follower that ended a fight in job 1 stood still for good
            // (F7/F10, SCRIPT-01-B2).
            if self.figure(index).is_some_and(|f| f.master != 0 && !f.hold) {
                self.follow_master(index);
                return true;
            }
            // The previous job 38 in walking mode 2 is restored at once (0x006EC620's
            // 0x006ECD60 helper, reading the +625 record — engine offset 0x273 over the
            // +2 record base): the record is copied back in, the countdown zeroed and the
            // redo flag set, instead of the idle re-arm below. The switch fills the record
            // (FIG-JOB-04).
            if self.resume_previous_goto(index) {
                return true;
            }
            // The re-arm adds the sim draw's low bit to the dwell (0x006EC620:
            // `dwell + (0x006AD200(0xFFFF) & 1)`), as the warrior idle does (world.rs `idle`).
            let dwell = self.jobs.dwell(jobs::NOTHING).max(1);
            let extra = self.rng.draw(u16::MAX) & 1;
            if let Some(f) = self.figure_mut(index) {
                f.countdown = dwell + extra;
                f.anim_length = f.countdown;
            }
            return true;
        }
        let producer =
            f.building != 0 && crate::rts::construction::PRODUCER_KINDS.contains(&f.job.task);
        if producer && (jobs::PRODUCTION.contains(&id) || jobs::PRODUCTION_WORK.contains(&id)) {
            self.production_job(index, id);
            return true;
        }
        if self.hunter_job(index, id, planner) {
            return true;
        }
        if self.forester_job(index, id, planner) {
            return true;
        }
        if self.corpse_job(index, id, planner) {
            return true;
        }
        if self.economy_job(index, id, planner) {
            return true;
        }
        if id == jobs::WAR_TOWER_IDLE {
            let dwell = self.jobs.dwell(id).max(1);
            if let Some(f) = self.figure_mut(index) {
                f.countdown = dwell;
                f.anim_length = dwell;
            }
            return true;
        }
        if id == jobs::BUILDER_WALK || id == jobs::GOTO_WORK {
            match self.rts_walk(index, planner) {
                Walked::Stepped => {}
                Walked::Arrived => {
                    if id == jobs::BUILDER_WALK {
                        self.start_building(index);
                    } else if !self.enter_door(index) {
                        self.start_work(index);
                    }
                }
                Walked::NoWay => self.walk_failed(index),
            }
            return true;
        }
        // The dwell at the door is over: the work starts (job 68 ends in job 14, 0x006E8A50).
        if id == jobs::ENTER_BUILDING {
            self.start_work(index);
            return true;
        }
        // Out of the door: a plain worker standing idle (job 69 ends in job 1, 0x006E8AE0). An
        // order given meanwhile has already replaced the job at its last tick (`may_switch`).
        if id == jobs::EXIT_BUILDING {
            self.civilian_idle(index);
            return true;
        }
        if id == jobs::BUILDER_BUILD {
            self.build_stroke(index);
            return true;
        }
        let Some(chain) = Chain::of_job(id) else {
            return false;
        };
        if id == chain.search {
            self.search(index, chain);
        } else if id == chain.walk {
            match self.rts_walk(index, planner) {
                Walked::Stepped => {}
                Walked::Arrived => {
                    if let Some(check) = chain.check_job {
                        // The walk-step table (0x007693A0) enters the chain's check job here
                        // (33 -> 34 for stone); its handler decides work or re-search.
                        self.enter(
                            index,
                            check,
                            0,
                            self.job_target(index),
                            self.cell_of(index),
                            0,
                            1,
                        );
                    } else {
                        // The check job has no dwell: the first stroke falls on the arrival tick.
                        self.enter(
                            index,
                            chain.work,
                            0,
                            self.job_target(index),
                            self.cell_of(index),
                            0,
                            1,
                        );
                        self.work_stroke(index, chain);
                    }
                }
                Walked::NoWay => self.walk_failed(index),
            }
        } else if Some(id) == chain.check_job {
            self.stone_check(index, chain);
        } else if id == chain.work {
            self.work_stroke(index, chain);
        } else if id == chain.home || id == chain.deliver {
            match self.rts_walk(index, planner) {
                Walked::Stepped => {}
                Walked::Arrived => match chain.drop {
                    Some(drop) => {
                        let dwell = self.jobs.dwell(drop).max(1);
                        self.enter(
                            index,
                            drop,
                            0,
                            self.job_target(index),
                            self.cell_of(index),
                            0,
                            dwell,
                        );
                    }
                    None => {
                        self.refinery_load(index, chain.resource);
                        self.deliver(index);
                        self.enter(
                            index,
                            chain.search,
                            0,
                            JobTarget::default(),
                            self.cell_of(index),
                            0,
                            1,
                        );
                    }
                },
                Walked::NoWay => self.walk_failed(index),
            }
        } else if Some(id) == chain.drop {
            self.refinery_load(index, chain.resource);
            self.deliver(index);
            self.enter(
                index,
                chain.search,
                0,
                JobTarget::default(),
                self.cell_of(index),
                0,
                1,
            );
        }
        true
    }

    fn cell_of(&self, index: u16) -> Cell {
        self.figure(index).map_or(Cell::default(), |f| f.cell)
    }

    fn job_target(&self, index: u16) -> JobTarget {
        self.figure(index)
            .map_or(JobTarget::default(), |f| f.job.target)
    }

    /// The search step (0x006EF320): the nearest object of the chain's kind within
    /// [`SEARCH_RADIUS`] of the work area that holds at least one take, is no sapling
    /// ([`ResourceObject::big_enough`](super::objects::ResourceObject::big_enough)), is not chosen by another
    /// gatherer and has a free cell beside it in the gatherer's sector. Found: it is chosen and
    /// the walk starts in the same tick. None: a plain worker idles; a building's worker waits by
    /// its building or walks home to it (`World::search_found_nothing`).
    fn search(&mut self, index: u16, chain: Chain) {
        let Some(f) = self.figure(index) else { return };
        let (from, sector) = (f.cell, self.grid.sector(f.cell));
        let area = self.rts.workers.get(&index).map_or(from, |d| d.area);
        // A blocked work-area cell (a clicked tree, a building) moves the search's centre to a
        // standing place beside it, rings 1..=15 (0x006EF320, 0x006EE5F0, 0x006F0120: 0x0074EAE0
        // with 0xF0001). With none ours keeps the cell, and no route starts there.
        let centre = if self.grid.flags(area) & cf::BLOCKED != 0 {
            self.standing_place_from(index, area, 1, 15, false)
                .unwrap_or(area)
        } else {
            area
        };
        let mut best: Option<(u16, u16)> = None;
        for (&id, o) in &self.rts.objects.resources {
            if Resource::of_type(o.kind) != Some(chain.resource)
                || o.amount < TAKE
                || !o.big_enough()
                || self.rts.reserved.contains(&id)
            {
                continue;
            }
            let d = engine_distance(o.cell, centre);
            if d > SEARCH_RADIUS || best.is_some_and(|(bd, _)| bd <= d) {
                continue;
            }
            if !self.has_free_side(o.cell, sector) {
                continue;
            }
            best = Some((d, id));
        }
        // Only the chosen one is tested for a route from the centre (RTS-01-130); a
        // failure is the same as finding nothing. The route ends where ours walks to.
        let chosen = best.and_then(|(_, id)| {
            let cell = self.rts.objects.resources.get(&id)?.cell;
            let spot = self.stand_by(index, cell)?;
            self.deposit_route(centre, spot).then_some((id, spot))
        });
        match chosen {
            Some((id, spot)) => {
                self.rts.reserved.insert(id);
                let d = self.rts.workers.entry(index).or_default();
                d.target = id;
                d.work = 0;
                d.phase = 0;
                self.enter(
                    index,
                    chain.walk,
                    chain.walk_flags,
                    object_target(id),
                    spot,
                    0,
                    0,
                );
            }
            None => self.search_found_nothing(index, chain),
        }
    }

    /// The tail of a search that found nothing (0x006EF320, 0x006EE5F0, 0x006EC2A0): a plain
    /// worker idles. A building's worker less than [`WAIT_BY_HOME`] from its **building's** cell
    /// makes that cell its work area and waits the search's time again; farther off it walks to a
    /// place no figure holds in the rings 1..=[`HOME_RINGS`](gathering::HOME_RINGS) around the
    /// building (the chain's home job). With no such place it waits as well.
    fn search_found_nothing(&mut self, index: u16, chain: Chain) {
        let Some(f) = self.figure(index) else { return };
        let (me, building, plain) = (f.cell, f.building, f.job.task == task::WORKER);
        let home = self.rts.records.get(&building).map(|r| r.cell);
        let Some(home) = home.filter(|_| !plain) else {
            self.civilian_idle(index);
            return;
        };
        if engine_distance(me, home) < WAIT_BY_HOME {
            self.rts.workers.entry(index).or_default().area = home;
        } else if let Some(to) =
            self.standing_place_from(index, home, 1, gathering::HOME_RINGS, true)
        {
            self.enter(index, chain.home, 0, JobTarget::default(), to, 0, 0);
            return;
        }
        self.rearm(index);
    }

    /// The resource a gatherer building of `kind` placed at `cell` finds none of in reach
    /// (0x006EF320's 30 cells, at least one take left), or `None` when its workers have work.
    /// This is the hint a placement needs: the engine's placement never looks for a deposit
    /// (0x006F9512: requirement, footprint, cost, the selected units' faction) and the miners of
    /// a mine placed on grass simply idle, which two playtests read as a broken mine (pt-free4
    /// F4-10, pt-ood3 D2).
    pub fn gather_reach_missing(&self, kind: u8, cell: Cell) -> Option<Resource> {
        let resource = crate::rts::construction::employer_resource(self.engine_building(kind))?;
        let found = self.rts.objects.resources.values().any(|o| {
            Resource::of_type(o.kind) == Some(resource)
                && o.amount >= TAKE
                && o.big_enough()
                && engine_distance(o.cell, cell) <= SEARCH_RADIUS
        });
        (!found).then_some(resource)
    }

    /// The cell beside `cell` a worker walks to: the walkable neighbour in its sector nearest
    /// to it [trace T-001: the gatherers stop next to the tree or stone, the carriers next to
    /// the monument's centre]. Draft: the engine approaches the object (pathing mode 2).
    ///
    /// A neighbour another figure stands on is the last choice: a walk to it ends short of the
    /// goal (the goal cell is held), and the job falls idle - the avatar beside a corpse stopped
    /// the corpse collector (scenfix-b). The free neighbours come first; only when every side is
    /// held does the nearest held one stay the goal (the walk then waits or gives way as any
    /// walk to a held cell does).
    pub(crate) fn stand_by(&self, index: u16, cell: Cell) -> Option<Cell> {
        let me = self.figure(index)?.cell;
        let sector = self.grid.sector(me);
        let held = self.occupants(index);
        (0..8)
            .filter_map(|d| cell.step(crate::direction::Direction::new(d)))
            .filter(|n| self.grid.passable(*n) && self.grid.sector(*n) == sector)
            .min_by_key(|n| {
                (
                    held.contains_key(n),
                    crate::path::heuristic(me, *n),
                    n.y,
                    n.x,
                )
            })
    }

    fn has_free_side(&self, cell: Cell, sector: u16) -> bool {
        (0..8).any(|d| {
            cell.step(crate::direction::Direction::new(d))
                .is_some_and(|n| self.grid.passable(n) && self.grid.sector(n) == sector)
        })
    }

    /// The stone check (job 34, 0x006EE340, FIG-JOB-03): the chosen object's kind row decides.
    /// Outside `0x100..0x1FF` the target is no stone — the miner releases it and re-arms the
    /// search (job 0x20 = 32); inside, the work fields (x-data 5 and 0xE) are cleared, the
    /// miner faces the stone (the command `0x0069DF20`) and the crush (35) starts, its first
    /// stroke on this tick (the handler's redo flag). Both arms first end a spell of line
    /// 0x56 or 0x5D on the figure, as every check handler of the dispatch does; a worker
    /// figure carries none in practice, but the call is the engine's.
    fn stone_check(&mut self, index: u16, chain: Chain) {
        for line in [0x56u16, 0x5Du16] {
            let slot = self.spell_slot_of_line(index, line, 0);
            if slot != 0 {
                self.end_spell(slot);
            }
        }
        let object = self.rts.workers.get(&index).map_or(0, |d| d.target);
        let kind = self
            .rts
            .objects
            .resources
            .get(&object)
            .map_or(0, |o| o.kind);
        if !(0x100..=0x1FF).contains(&kind) {
            self.release_reservation(index);
            self.enter_search(index, chain.search);
            return;
        }
        if let Some(d) = self.rts.workers.get_mut(&index) {
            d.phase = 0;
            d.work = 0;
        }
        if let Some(at) = self.rts.objects.resources.get(&object).map(|o| o.cell) {
            if let Some(f) = self.figure_mut(index) {
                crate::handlers::face(f, at);
            }
        }
        self.enter(
            index,
            chain.work,
            0,
            self.job_target(index),
            self.cell_of(index),
            0,
            1,
        );
        self.work_stroke(index, chain);
    }

    /// One stroke of the work job (0x006EF1B0). At the top of every stroke, before the work
    /// phase is read: the object worked (x-data `0x1A`, [`WorkerData::target`]) that is a
    /// **growing tree** (its row's flag bit 0 set) leaves the tree list by its id
    /// (0x0071D9C0 -> [`MapObjects::unlist_tree`]) and the bit is cleared, so the tree stops
    /// growing at the size it has and only the takes lower its amount (RTS-01-16); only the
    /// first stroke finds the bit. Then: add the kind's work; once it reaches
    /// `rts.work_needed` the next stroke takes [`TAKE`] from the object (a tree left with less
    /// than one take is used up and goes), the worker carries the good and walks home.
    pub(crate) fn work_stroke(&mut self, index: u16, chain: Chain) {
        let Some(f) = self.figure(index) else { return };
        let kind = f.job.task;
        let data = self.rts.workers.get(&index).copied().unwrap_or_default();
        let object = data.target;
        if self
            .rts
            .objects
            .resources
            .get(&object)
            .is_some_and(|o| o.flags & 1 != 0)
        {
            if let Some(o) = self.rts.objects.resources.get_mut(&object) {
                o.flags &= !1;
            }
            self.rts.objects.unlist_tree(object);
        }
        if data.phase == 0 {
            let work = data.work.saturating_add(stroke_work(kind));
            let d = self.rts.workers.entry(index).or_default();
            d.work = work;
            if work >= self.rules.work_needed {
                d.phase = 1;
            }
            let dwell = self.jobs.dwell(chain.work).max(1);
            if let Some(f) = self.figure_mut(index) {
                f.countdown = dwell;
                f.anim_length = dwell;
            }
            return;
        }
        self.rts.reserved.remove(&object);
        let took = match self.rts.objects.resources.get_mut(&object) {
            Some(o) if o.amount >= TAKE => {
                o.amount -= TAKE;
                Some((o.amount, o.kind))
            }
            _ => None,
        };
        if let Some(d) = self.rts.workers.get_mut(&index) {
            d.work = 0;
            d.phase = 0;
        }
        let Some((left, kind)) = took else {
            self.search(index, chain);
            return;
        };
        // Only a cut tree goes when used up (0x006EF1B0 calls 0x006BFFB0); a stone or a vein
        // left with less than one take stays, and the search skips it.
        if left < TAKE && chain.resource == Resource::Tree {
            self.remove_object(object);
        }
        if let Some(f) = self.figure_mut(index) {
            f.good = Resource::carried_from(kind).unwrap_or(chain.resource.carried());
        }
        if !self.walk_home(index, chain) {
            self.civilian_idle(index);
        }
    }

    /// A tree used up (0x006BFFB0): listed for regrowth, then out of the table with its anchor
    /// free ([`World::cut_down`], RTS-01-16).
    fn remove_object(&mut self, object: u16) {
        self.cut_down(object);
    }

    /// The walk home with the good (0x006F1EF0): a building's worker goes to its building, a
    /// worker to the nearest monument of its own race its player holds (target `{3, monument}`) [trace T-001:
    /// 27 with target `{3, 1718}`, walk to the monument cell]. `false` when there is nowhere to
    /// go; the caller then ends the job.
    pub(crate) fn walk_home(&mut self, index: u16, chain: Chain) -> bool {
        if self.figure(index).is_none() {
            return false;
        }
        self.rts.workers.entry(index).or_default().deliver_to = 0;
        match self.home_of(index, chain) {
            Some(Home::Building { job, to, door }) => {
                self.rts.workers.entry(index).or_default().deliver_to = to;
                self.enter(index, job, 0, building_target(to), door, 0, 1);
                true
            }
            Some(Home::Monument { id, spot }) => {
                self.enter(index, chain.home, 0, object_target(id), spot, 0, 1);
                true
            }
            None => false,
        }
    }

    /// Where [`World::walk_home`] takes the worker (read only; the hints read it too).
    pub(crate) fn home_of(&self, index: u16, chain: Chain) -> Option<Home> {
        let f = self.figure(index)?;
        let (owner, at, building, race, kind) = (f.owner, f.cell, f.building, f.race, f.job.task);
        let place = f.board_place;
        if building != 0 && kind != task::WORKER {
            // A refinery of the race within 25 of the worker's own building takes the good
            // instead (0x006F1EF0, 0x006F0C40, 0x006EFE10 -> 0x006D97D0; RTS-01-26).
            let home = self.rts.records.get(&building).map(|r| (r.cell, r.kind));
            let refinery = home.and_then(|(cell, home_kind)| {
                crate::rts::economy::refinery_for(
                    chain.resource,
                    self.engine_race(race),
                    self.engine_building(home_kind),
                )
                .and_then(|k| self.store_near(cell, self.faction_building(race, k), owner))
            });
            let (job, to) = match refinery {
                Some(r) => (chain.deliver, r),
                None => (chain.home, building),
            };
            if let Some(door) = self.door_of(index, to) {
                return Some(Home::Building { job, to, door });
            }
        }
        // The nearest **by the way there** (0x006BB380 -> 0x006CF558, figures ignored); a stone
        // without a way is none.
        let (_, id, cell) = self
            .rts
            .monuments
            .values()
            .filter(|m| m.owner == owner && self.takes_worker_of(m, place))
            .filter_map(|m| {
                let steps = crate::path::Search::new(&self.grid, |_| None).steps(at, m.cell)?;
                (steps < 0xFFFF).then_some((steps, m.object, m.cell))
            })
            .min()?;
        let spot = self.stand_by(index, cell)?;
        Some(Home::Monument { id, spot })
    }

    /// Whether the monument `m` takes the load of a plain worker made for the rune-board place
    /// `place`: its place list holds it (0x006BB380 -> 0x00755520, RTS-01-131), so a human worker
    /// never walks to an elf monument or the hero monument.
    ///
    /// Ours, for two states the original never has: a monument claimed without a bind (our
    /// computer player's) takes the workers of its own race's place, and a worker without a place
    /// (a save from before RTS-01-44) goes to any monument.
    fn takes_worker_of(&self, m: &crate::rts::monument::Monument, place: u8) -> bool {
        if m.is_bindstone() {
            return false;
        }
        match self.rts.bound_places.get(&m.object) {
            _ if place == 0 => true,
            Some(held) if !held.is_empty() => held.contains(&place),
            _ => crate::rts::monument::race_place(self.engine_monument(m.kind)) == Some(place),
        }
    }

    /// A gatherer's drop at a refinery (the drops 0x006EF7D0, 0x006EEAD0, 0x006EBFD0): when
    /// the building it walked to (x-data `0x10`) is a sawmill, a stonemason's hut or a smelter
    /// for the chain's good, that building gets a load (0x006DA230 with `0x28`, 1).
    fn refinery_load(&mut self, index: u16, resource: Resource) {
        if self.figure(index).is_none_or(|f| f.good == 0) {
            return;
        }
        let to = self.rts.workers.get(&index).map_or(0, |d| d.deliver_to);
        let takes = self.rts.records.get(&to).is_some_and(|r| {
            crate::rts::economy::takes_loads(self.engine_building(r.kind), resource)
        });
        if takes {
            let d = self.rts.building_data.entry(to).or_default();
            d.loads = d.loads.saturating_add(1);
        }
    }

    /// Put the carried good into the player's stock (+10).
    pub(crate) fn deliver(&mut self, index: u16) {
        let Some(f) = self.figure_mut(index) else {
            return;
        };
        let carried = std::mem::take(&mut f.good);
        let (owner, race) = (f.owner, f.race);
        if carried == 0 {
            return;
        }

        let g = delivered(carried);
        self.rts
            .stocks
            .get_mut(owner)
            .add(side_of_race(race), g, DELIVERY);
        self.rts.events.push(RtsEvent::Delivered {
            figure: index,
            player: owner,
            good: g,
            amount: DELIVERY,
        });
        self.stat_resource(owner, g, DELIVERY);
    }

    /// A cell to stand on by a building: the nearest walkable cell to its anchor in the walker's
    /// sector. An anchor on the footprint's open edge (a food store's: flag `BUILDING` without
    /// `BLOCKED`) is not a place to stand (ours: the walk there finds no way), so the search
    /// starts on the ring around it.
    pub(crate) fn door_of(&self, index: u16, building: u16) -> Option<Cell> {
        let anchor = self.buildings.get(building)?.cell;
        let c = self.nudge(index, anchor, 12);
        if c == anchor && self.grid.flags(anchor) & crate::map::cell_flags::BUILDING != 0 {
            return self.standing_place_from(index, anchor, 1, 12, false);
        }
        (c != Cell::new(0, 0)).then_some(c)
    }

    /// The arrival of a worker at the door of its building (the walk-step handler 0x007693A0, case
    /// job 13): at a completed building of the door types (0x006C7530) it first goes in - job 68
    /// with a countdown of `SpecialWalkJobDuration * 10 / 1000` ticks (0x006E25A0) - and starts
    /// the work when that is over; any other building starts the work at once. `true` when the
    /// dwell was entered (RACE-01-37).
    fn enter_door(&mut self, index: u16) -> bool {
        let Some(building) = self.figure(index).map(|f| f.building) else {
            return false;
        };
        let Some(ticks) = self.door_ticks(building) else {
            return false;
        };
        let at = self.cell_of(index);
        self.enter(
            index,
            jobs::ENTER_BUILDING,
            0,
            building_target(building),
            at,
            0,
            ticks,
        );
        true
    }

    /// The door dwell of `building` in ticks (both setups 0x006E25A0 / 0x006E2640:
    /// `SpecialWalkJobDuration * 10 / 1000`): `None` unless it is complete, of the door types
    /// (0x006C7530) and its dwell is not zero.
    fn door_ticks(&self, building: u16) -> Option<u16> {
        let rec = self.rts.records.get(&building)?;
        let kind = rec.kind;
        // A copied faction's building plays a shipped building's role (FACTION-01).
        if !rec.is_complete() || !DOOR_TYPES.contains(&self.engine_building(kind)) {
            return None;
        }
        let ticks = self.leave_ticks(building);
        (ticks != 0).then_some(ticks)
    }

    /// The ticks a building takes for the way out (0x006E2640: the type's
    /// `SpecialWalkJobDuration * 10 / 1000`, 0 for a type without one). Job 69's dwell is this
    /// and nothing else: unlike job 68 it is not gated on the door types (0x006C7530) - the leave
    /// handlers (0x006E4440 family) start it for every building that still stands, and a type
    /// without a duration comes out in one tick.
    pub(crate) fn leave_ticks(&self, building: u16) -> u16 {
        let Some(rec) = self.rts.records.get(&building) else {
            return 0;
        };
        let ms = self
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.buildings.get(&rec.kind))
            .map_or(0, |d| d.door_ms);
        (u32::from(ms) * 10 / 1000) as u16
    }

    /// The free standing place a worker leaving `building` is put on (the leave handlers call
    /// 0x0074E9A0 and then 0x00702CD6; job 69's setup 0x006E2640 does the same): the first cell in
    /// the engine's offset table (0x006C1BA0) within ten cells of the anchor (the packed ring
    /// range `0xa0000` = rows 0..10), walkable, in the **anchor cell's** sector (the search's
    /// fourth argument is the anchor's sector word, not the figure's) and without a figure or a
    /// work mark (the cell word's `0x110`). `None` when no such cell exists; the figure then stays
    /// where it is (ours: the engine's search failing leaves it too).
    pub(crate) fn door_place(&self, index: u16, anchor: Cell) -> Option<Cell> {
        let sector = self.grid.sector(anchor);
        let own = self.figure(index).map(|f| f.cell);
        let occupants = self.occupants(index);
        let size = i32::from(self.grid.size());
        // 4r(r+1) with r = 10: the last index of the tenth ring.
        let last = 4 * 10 * 11;
        for &(dx, dy) in crate::spells::spiral().iter().take(last + 1) {
            let (x, y) = (
                i32::from(anchor.x) + i32::from(dx),
                i32::from(anchor.y) + i32::from(dy),
            );
            if x < 0 || y < 0 || x >= size || y >= size {
                continue;
            }
            let cell = Cell::new(x as u16, y as u16);
            let Some(c) = self.grid.cell(cell) else {
                continue;
            };
            if c.path_bits == 0
                || c.flags & crate::map::cell_flags::WORK != 0
                || c.sector != sector
                || occupants.contains_key(&cell)
                || own == Some(cell)
            {
                continue;
            }
            return Some(cell);
        }
        None
    }

    /// An employed worker given an order of its own leaves its workplace (RACE-01-38): a worker
    /// in one of the building-work jobs ([`INSIDE_JOBS`]) first comes out of the door - job 69
    /// with the type's `SpecialWalkJobDuration` while **the building still has life** (the leave
    /// handlers' test `+0x11 != 0`, e.g. 0x006E4440: the record's life word is our
    /// `BuildingRecord::health`) - and one leaving a building at 0 life (falling, destroyed), or
    /// in any other job, leaves at once. Job 69's setup (0x006E2640) keeps the building as the
    /// job's own (x-data `0x10`) for the drawing's walk out (0x007DCA00); the order waits in
    /// `next_job` until the dwell's last tick (`may_switch`), as the engine's leave answers "not
    /// done yet" (`*argument 4 = 0`). The placement on the free place at the door is
    /// [`World::leave_workplace`]'s, for every leave. `true` when job 69 started, so the caller
    /// puts its new job in the pending record (`next_job`) instead of giving it in this tick.
    pub(crate) fn leave_through_door(&mut self, index: u16) -> bool {
        let inside = self.figure(index).and_then(|f| {
            (f.building != 0
                && is_civilian(f.job.task)
                && f.job.task != task::WORKER
                && INSIDE_JOBS.contains(&f.job.id.0))
            .then_some(f.building)
        });
        let ticks = inside.and_then(|b| {
            let alive = self.rts.records.get(&b).is_some_and(|r| r.health != 0);
            alive.then(|| (b, self.leave_ticks(b)))
        });
        self.leave_workplace(index);
        let Some((building, ticks)) = ticks else {
            return false;
        };
        let at = self.cell_of(index);
        self.enter(
            index,
            jobs::EXIT_BUILDING,
            0,
            building_target(building),
            at,
            0,
            ticks,
        );
        true
    }

    /// The arrival of a worker sent to a building (job 13, 0x006EDA00): it wears the employed
    /// body (0x006F84C1) and starts the building's work: a gatherer its chain's search, a
    /// production worker its job at the building, counted for the army's goods.
    fn start_work(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (building, owner) = (f.building, f.owner);
        let Some(rec) = self.rts.records.get(&building) else {
            self.civilian_idle(index);
            return;
        };
        let (anchor, race, kind) = (rec.cell, rec.race, rec.kind);
        let engine_kind = self.engine_building(kind);
        let Some(place) = crate::rts::construction::workplace(engine_kind) else {
            self.civilian_idle(index);
            return;
        };
        let figure_race = self.figure(index).map_or(race, |f| f.race);
        let engine = self.engine_race(figure_race);
        let body = self.worker_body(figure_race);
        if let Some(f) = self.figure_mut(index) {
            dress_worker(f, body, true);
        }
        // No tool call at all leaves the hand tool where it is (0x006EDA00, building 0x52).
        if let Some((hand, ranged)) = work_tools(engine_kind, engine, self.engine_race(race)) {
            self.hold_tools(index, hand, ranged);
        }
        if let Some(d) = self.rts.workers.get_mut(&index) {
            d.deliver_to = 0;
            d.ring = 0;
            d.phase = 0;
        }
        let resource = match place.work {
            crate::rts::construction::Work::Gather(r) => r,
            crate::rts::construction::Work::Hunt => {
                let d = self.rts.workers.entry(index).or_default();
                d.area = anchor;
                d.work = 0;
                d.phase = 0;
                let at = self.cell_of(index);
                self.enter(index, place.first_job, 0, JobTarget::default(), at, 0, 1);
                return;
            }
            crate::rts::construction::Work::Produce(category) => {
                let n = self
                    .rts
                    .production_workers
                    .entry((owner, race, category))
                    .or_default();
                *n = n.saturating_add(1);
                let at = self.cell_of(index);
                let dwell = self.jobs.dwell(place.first_job).max(1);
                self.enter(
                    index,
                    place.first_job,
                    0,
                    building_target(building),
                    at,
                    0,
                    dwell,
                );
                return;
            }
            // The farmer's wait and the fisher's search get their time (82: 5400 ms, 95:
            // 3000 ms); the other first jobs are searches that run on the next tick (0x006E2180).
            crate::rts::construction::Work::Farm | crate::rts::construction::Work::Fish => {
                self.rts.workers.entry(index).or_default().area = anchor;
                self.enter_timed(index, place.first_job, JobTarget::default());
                return;
            }
            crate::rts::construction::Work::Refine
            | crate::rts::construction::Work::Breed
            | crate::rts::construction::Work::Berries
            | crate::rts::construction::Work::Shrine => {
                self.rts.workers.entry(index).or_default().area = anchor;
                self.enter_search(index, place.first_job);
                return;
            }
            // The forester and the corpse collector search from the building's anchor: the
            // forester's cells and the collector's corpses are in its sector (RTS-01-29, -30).
            crate::rts::construction::Work::Plant | crate::rts::construction::Work::Corpses => {
                let d = self.rts.workers.entry(index).or_default();
                d.area = anchor;
                d.ring = 0;
                d.plants = 0;
                d.phase = 0;
                self.enter_search(index, place.first_job);
                return;
            }
            crate::rts::construction::Work::Other => {
                self.civilian_idle(index);
                return;
            }
        };
        let d = self.rts.workers.entry(index).or_default();
        d.area = anchor;
        d.work = 0;
        d.phase = 0;
        let chain = Chain::of(resource);
        let at = self.cell_of(index);
        self.enter(index, chain.search, 0, JobTarget::default(), at, 0, 1);
    }

    /// Put the race's tools `hand` (melee slot) and `ranged` (ranged slot) in a worker's hands
    /// (0x006FD783: tool table 0x00BCA098; index 0 empties the slot) and set its weapon blocks.
    pub(crate) fn hold_tools(&mut self, index: u16, hand: usize, ranged: usize) {
        let units = self.units.clone();
        let body = self.figure(index).map_or(0, |f| self.engine_race(f.race));
        let Some(f) = self.figure_mut(index) else {
            return;
        };
        give_tools(units.as_deref(), f, body, hand, ranged);
    }

    /// Every dressing a worker of `template`'s race can take, for the renderer to read its models
    /// ahead (hitch-final): the plain body, and the employed body with each pair of tools the
    /// building types hand out ([`work_tools`]). Reads the world, changes nothing.
    pub fn worker_dressings(&self, template: &crate::figure::Figure) -> Vec<crate::figure::Figure> {
        let engine = self.engine_race(template.race);
        let body = self.worker_body(template.race);
        let mut pairs = std::collections::BTreeSet::new();
        pairs.insert((0, 0));
        for building in 0..=u8::MAX {
            for building_race in 1..=6u8 {
                pairs.insert(work_tools(building, engine, building_race).unwrap_or((HAND_TOOL, 0)));
            }
        }
        let mut out = Vec::new();
        let mut plain = template.clone();
        dress_worker(&mut plain, body, false);
        // A plain worker holds the race's hand tool (index 1, [`HAND_TOOL`]); the template may
        // be a working one, so the tools are set, not kept.
        give_tools(self.units.as_deref(), &mut plain, engine, HAND_TOOL, 0);
        out.push(plain);
        for (hand, ranged) in pairs {
            let mut f = template.clone();
            dress_worker(&mut f, body, true);
            give_tools(self.units.as_deref(), &mut f, engine, hand, ranged);
            // A worker that put its tools down is in its plain body again with the tools'
            // weapon blocks still on it (seen on the retail Eloni save: a plain worker with
            // grip weapon 5 and 1, no tool item): the grip is part of the model's recipe.
            if hand != 0 || ranged != 0 {
                let mut idle = f.clone();
                dress_worker(&mut idle, body, false);
                for slot in [crate::units::MELEE_SLOT, crate::units::RANGED_SLOT] {
                    if let Some(s) = idle.equipment.get_mut(slot) {
                        *s = 0;
                    }
                }
                out.push(idle);
            }
            out.push(f);
        }
        // The same dressings on a worker whose task is a producer's (not a civilian one: the
        // goods-carrying part of the recipe follows the task).
        if let Some(producer) = crate::rts::construction::PRODUCER_KINDS.first() {
            let producing: Vec<crate::figure::Figure> = out
                .iter()
                .map(|f| {
                    let mut f = f.clone();
                    f.job.task = *producer;
                    f
                })
                .collect();
            out.extend(producing);
        }
        out
    }

    /// Whether a production building has work: its x-data `0x0E` (read by the search and work
    /// handlers 0x006ED7E0 / 0x006ED900), set when an army unit whose goods need it starts at
    /// a monument and cleared when it is released or cancelled ([`World::set_work_flags`],
    /// 0x007028E5 / 0x00702A12, RTS-01-20).
    pub fn production_demand(&self, building: u16) -> bool {
        self.building_data(building).has_work
    }

    /// A production worker's turn (0x006ED7E0 search, 0x006ED900 work, by job pair): waiting
    /// (119 / 62 / 28) it re-arms its time until the building has work, then works (120 / 63 /
    /// 37, the building's flag 4 set: 0x006C85A0); working it carries on while there is work,
    /// else waits again with the flag cleared (0x006C6170). Tool changes (0x006FD783, the
    /// race's row of [`TOOLS`] picks the items): the smith (pair 0) takes tools 9 and 10 to
    /// work and keeps 9 after (the orcs' row 0x13 / 0x12; the elves none); the club maker
    /// (pair 2, 0x006E7CD0 / 0x006E7DD0) takes 0x13 and 0x12 to work and puts 0x13 down after,
    /// keeping 0x12, for every race (no race switch); the priest (pair 1, 0x006ECBC0 /
    /// 0x006ECCA0) takes none.
    fn production_job(&mut self, index: u16, id: JobId) {
        let Some(f) = self.figure(index) else { return };
        let (building, race) = (f.building, self.engine_race(f.race));
        let pair = jobs::PRODUCTION
            .iter()
            .position(|j| *j == id)
            .map(|k| (k, false))
            .or_else(|| {
                jobs::PRODUCTION_WORK
                    .iter()
                    .position(|j| *j == id)
                    .map(|k| (k, true))
            });
        let Some((k, working)) = pair else { return };
        let (Some(&wait), Some(&work)) = (jobs::PRODUCTION.get(k), jobs::PRODUCTION_WORK.get(k))
        else {
            return;
        };
        let demand = self.production_demand(building);
        let smith = k == 0;
        let club_maker = k == 2;
        let next = match (working, demand) {
            (false, false) | (true, true) => id,
            (false, true) => {
                if let Some(r) = self.rts.records.get_mut(&building) {
                    r.flags |= crate::rts::construction::building_flags::WORKING;
                }
                if smith {
                    match race {
                        4 => self.hold_tools(index, 0x13, 0x12),
                        3 => {}
                        _ => self.hold_tools(index, 9, 10),
                    }
                } else if club_maker {
                    self.hold_tools(index, 0x13, 0x12);
                }
                work
            }
            (true, false) => {
                if let Some(r) = self.rts.records.get_mut(&building) {
                    r.flags &= !crate::rts::construction::building_flags::WORKING;
                }
                if smith {
                    match race {
                        4 => self.hold_tools(index, 0, 0x12),
                        3 => {}
                        _ => self.hold_tools(index, 9, 0),
                    }
                } else if club_maker {
                    self.hold_tools(index, 0, 0x12);
                }
                wait
            }
        };
        let dwell = self.jobs.dwell(next).max(1);
        if next != id {
            let at = self.cell_of(index);
            self.enter(index, next, 0, building_target(building), at, 0, dwell);
        } else if let Some(f) = self.figure_mut(index) {
            f.countdown = dwell;
            f.anim_length = dwell;
        }
    }

    /// A worker employed at a building leaves it (another order): its place is free again, a
    /// production worker no longer counts for its category (0x006A1D00), and it is a plain
    /// worker again: plain body and the hand tool (0x006F83D0, 0x006FD767: [`HAND_TOOL`]).
    /// A worker in one of the building-work jobs ([`INSIDE_JOBS`]) is put on the free place at
    /// its building's door (0x0074E9A0 with the anchor's sector, then 0x00702CD6, in every leave
    /// handler and in job 69's setup); its own drawn walk out is the drawing's (0x007DCA00).
    /// Draft: the engine's call sites of the leave were not all read; every order to an employed
    /// worker leaves.
    pub fn leave_workplace(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        if f.building == 0 || !is_civilian(f.job.task) || f.job.task == task::WORKER {
            // A plain worker has no workplace to leave, but its chosen object is released all
            // the same (0x006E5B20 clears the chosen cell's mark on every gather-job end; the
            // death path reaches this leave first, so a plain worker killed on the walk does
            // not leak its tree or vein). An employed worker's leave releases it at the
            // corresponding place below.
            self.release_reservation(index);
            let released_object = self.rts.workers.get_mut(&index).map_or(0, |d| {
                d.phase = 0;
                std::mem::take(&mut d.target)
            });
            if released_object != 0 {
                if let Some(cell) = self
                    .rts
                    .objects
                    .resources
                    .get(&released_object)
                    .map(|o| o.cell)
                {
                    self.unmark_work(cell);
                }
            }
            return;
        }
        let (building, owner, kind) = (f.building, f.owner, f.job.task);
        let inside = INSIDE_JOBS.contains(&f.job.id.0);
        let anchor = self.rts.records.get(&building).map(|r| r.cell);
        let engine_kind = self
            .rts
            .records
            .get(&building)
            .map_or(0, |r| self.engine_building(r.kind));
        let body = self.worker_body(f.race);
        self.handlers.script.worker_leave(building, index, owner);
        if let Some(rec) = self.rts.records.get_mut(&building) {
            rec.workers = rec.workers.saturating_sub(1);
            let race = rec.race;
            if let Some(crate::rts::construction::Work::Produce(category)) =
                crate::rts::construction::workplace(engine_kind).map(|w| w.work)
            {
                if crate::rts::construction::PRODUCER_KINDS.contains(&kind) {
                    if let Some(n) = self
                        .rts
                        .production_workers
                        .get_mut(&(owner, race, category))
                    {
                        *n = n.saturating_sub(1);
                    }
                }
            }
        }
        // A hunter's prey and a collector's corpse are free again: the claim goes and with it the
        // keep flag that held the corpse from rotting (0x006E5870, 0x006E4B10).
        let claims = [
            self.rts.hunts.remove(&index),
            self.rts.corpses.remove(&index),
        ];
        for corpse in claims.into_iter().flatten() {
            if let Some(c) = self.figure_mut(corpse) {
                c.job.flags &= !crate::loot::KEEP_CORPSE;
            }
        }
        self.release_reservation(index);
        // The cells the job held let their Work marks go: the cell of the object recorded in
        // x-data `0x1A` (`WorkerData::target`, the tree/field/deposit the worker was on, cleared
        // by 0x006E5490 and 0x006E6270 with `*cell &= 0xfeff`), and a farmer's sow cell (x-data
        // 3/4, 0x006E4E60's tail; the sow search 0x006E9070 marked it).
        let (released_area, released_object) =
            self.rts.workers.get_mut(&index).map_or((None, 0), |d| {
                d.deliver_to = 0;
                d.ring = 0;
                d.phase = 0;
                (Some(d.area), std::mem::take(&mut d.target))
            });
        if let Some(cell) = released_area {
            self.unmark_work(cell);
        }
        let released_object_cell = if released_object == 0 {
            None
        } else {
            self.rts
                .objects
                .resources
                .get(&released_object)
                .map(|o| o.cell)
        };
        if let Some(cell) = released_object_cell {
            self.unmark_work(cell);
        }
        // Back to a plain worker: the plain body and the hand tool (0x006E46C0's end, 0x006FD767).
        self.hold_tools(index, HAND_TOOL, 0);
        if let Some(f) = self.figure_mut(index) {
            f.building = 0;
            f.good = 0;
            f.job.task = task::WORKER;
            dress_worker(f, body, false);
        }
        // Off the work bone: on the free place at the door (0x00702CD6), where the drawing's walk
        // out ends (0x007DCA00's last slot is the figure's cell).
        if inside {
            if let Some(cell) = anchor.and_then(|a| self.door_place(index, a)) {
                if let Some(f) = self.figure_mut(index) {
                    f.cell = cell;
                    // The door is no base point: the work order emptied it and only a fight
                    // start marks one (0x006FA35B; COMBAT-01-40 item 6).
                    f.destination = Cell::default();
                    f.route = None;
                }
            }
        }
    }
}

/// Whether a job holds its object chosen (the walk to it and the work on it; the engine's cell
/// mark `0x100` is set by the search and cleared by the take).
pub fn gathering(id: JobId) -> bool {
    use crate::rts::economy::jobs as e;
    [WOOD, STONE, IRON]
        .iter()
        .any(|c| c.walk == id || c.work == id)
        || [
            e::FARMER_WALK_TO_HARVEST,
            e::FARMER_HARVEST,
            e::FISHER_WALK,
            e::FISHER_WORK,
            e::GATHERER_WALK,
            e::GATHERER_WORK,
            e::SHRINE_WALK,
            e::SHRINE_TAKE,
        ]
        .contains(&id)
}

pub(crate) fn object_target(object: u16) -> JobTarget {
    JobTarget {
        kind: 3,
        index: object,
        x: 0,
        y: 0,
    }
}

pub(crate) fn building_target(building: u16) -> JobTarget {
    JobTarget {
        kind: 2,
        index: building,
        x: 0,
        y: 0,
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]
    use super::*;

    #[test]
    fn strokes_match_the_traced_work_times() {
        // A stroke on arrival, then one per dwell: the take is on stroke ceil(1000/w) + 1.
        let strokes = |w: u16| u32::from(1000u16.div_ceil(w)) + 1;
        assert_eq!((strokes(stroke_work(task::WORKER)) - 1) * 10, 400);
        assert_eq!((strokes(stroke_work(task::WOODCUTTER)) - 1) * 10, 160);
        assert_eq!((strokes(stroke_work(task::STONECUTTER)) - 1) * 8, 128);
        assert_eq!((strokes(stroke_work(task::MINER)) - 1) * 13, 208);
    }

    /// The buildings without the same tools for every race (0x006EDA00).
    #[test]
    fn a_trade_without_a_tool_call_keeps_the_hand_tool() {
        assert_eq!(work_tools(0x89, 5, 5), Some((0, 0x12)));
        assert_eq!(tool(5, 0x12), 3294, "the club maker's tool");
        assert_eq!(work_tools(0x52, 4, 4), None, "the corpse collector");
        assert_eq!(tool(4, HAND_TOOL), 2689);
        assert_eq!(work_tools(0x10, 1, 1), Some((0x0F, 0)));
        assert_eq!(work_tools(0x1B, 3, 3), Some((0, 0)));
        assert_eq!(work_tools(0x45, 2, 2), None);
    }

    #[test]
    fn chains_are_found_by_any_of_their_jobs() {
        assert_eq!(Chain::of_job(JobId(10)), Some(WOOD));
        assert_eq!(Chain::of_job(JobId(33)), Some(STONE));
        assert_eq!(Chain::of_job(JobId(45)), Some(IRON));
        assert_eq!(Chain::of_job(JobId(38)), None);
        assert_eq!(delivered(good::LOG), good::WOOD);
    }

    #[test]
    fn every_work_place_kind_has_a_trade_name_and_a_plain_worker_none() {
        // The kinds of 0x006EDA00 and RTS-01-11 / -23..-30, plus the plain worker.
        for kind in [
            3u8, 4, 5, 6, 7, 13, 14, 15, 16, 18, 21, 22, 23, 24, 25, 26, 27, 29, 30, 32,
        ] {
            assert!(role_name(kind).is_some(), "kind {kind} has no trade");
        }
        assert_eq!(role_name(task::WORKER), None);
        assert_eq!(role_name(3), Some("Woodcutter"));
        assert_eq!(role_name(18), Some("Master Woodcutter"));
        assert_eq!(role_name(4), Some("Stonecutter"));
        assert_eq!(role_name(6), Some("Blacksmith"));
    }

    /// RTS-01-20 (0x006E5490, 0x006E6270, 0x006E4E60): a worker taken off its job clears the Work
    /// bit (`0x100`) of the object recorded in x-data `0x1A` - here the field it walked to
    /// harvest - as well as the sow cell in x-data 3/4. Before, only the sow cell went, so the
    /// field kept the mark and the next search skipped it.
    #[test]
    fn leaving_work_clears_the_marked_object_cell() {
        use crate::figure::Figure;
        use crate::map::cell_flags as cf;
        use crate::rts::construction::{building_flags, BuildingRecord};
        use crate::rts::farming::field_kind;
        use crate::rts::objects::ResourceObject;
        use crate::{JobTable, MapGrid};

        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let field_cell = Cell::new(30, 30);
        w.rts
            .objects
            .resources
            .insert(7, ResourceObject::placed(field_kind(1), field_cell, 0, 100));
        w.rts.records.insert(
            5,
            BuildingRecord {
                owner: 1,
                kind: 12,
                race: 1,
                cell: Cell::new(20, 20),
                flags: building_flags::COMPLETE | building_flags::STANDING,
                max_workers: 3,
                ..BuildingRecord::default()
            },
        );
        let mut farmer = Figure {
            owner: 1,
            cell: Cell::new(20, 21),
            building: 5,
            race: 1,
            ..Figure::default()
        };
        farmer.job.task = task::FARMER;
        w.insert(9, farmer);
        w.rts.workers.insert(
            9,
            WorkerData {
                area: Cell::new(20, 20),
                target: 7,
                ..WorkerData::default()
            },
        );
        w.mark_work(field_cell);
        assert_ne!(w.grid.flags(field_cell) & cf::WORK, 0, "the harvest's mark");

        w.leave_workplace(9);

        assert_eq!(
            w.grid.flags(field_cell) & cf::WORK,
            0,
            "the field's mark goes with the job"
        );
        assert!(
            !w.rts.marked.contains(&field_cell),
            "and the world's own set"
        );
        assert_eq!(
            w.rts.workers.get(&9).map(|d| d.target),
            Some(0),
            "the object is forgotten"
        );
    }

    /// FIG-JOB-03 (0x006EE340): job 34 re-searches when the chosen object's kind is no stone
    /// (outside `0x100..0x1FF`); the wrong target's reservation is released with the job change.
    #[test]
    fn the_stone_check_researches_a_non_stone_target() {
        use crate::figure::Figure;
        use crate::rts::objects::ResourceObject;
        use crate::{GridPlanner, JobTable, MapGrid};

        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        w.rts
            .objects
            .resources
            .insert(7, ResourceObject::placed(0x205, Cell::new(30, 30), 0, 80));
        let mut miner = Figure {
            owner: 1,
            cell: Cell::new(29, 30),
            race: 1,
            ..Figure::default()
        };
        miner.job.id = JobId(34);
        miner.job.task = task::STONECUTTER;
        w.insert(9, miner);
        w.rts.workers.insert(
            9,
            WorkerData {
                target: 7,
                ..WorkerData::default()
            },
        );
        w.rts.reserved.insert(7);

        assert!(w.rts_job(9, &mut GridPlanner));

        assert_eq!(
            w.figure(9).map(|f| f.job.id),
            Some(JobId(32)),
            "a non-stone target re-arms the search (job 0x20)"
        );
        assert!(
            !w.rts.reserved.contains(&7),
            "the wrong stone is choosable again"
        );
    }

    /// FIG-JOB-03 (0x006EE340): at a stone the check clears the work fields (x-data 5 and
    /// 0xE) and starts the crush (35) — a stale "ready to take" phase must not take on the
    /// first stroke.
    #[test]
    fn the_stone_check_starts_the_crush_at_a_stone() {
        use crate::figure::Figure;
        use crate::rts::objects::ResourceObject;
        use crate::{GridPlanner, JobTable, MapGrid};

        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        w.rts
            .objects
            .resources
            .insert(7, ResourceObject::placed(0x105, Cell::new(30, 30), 0, 100));
        let mut miner = Figure {
            owner: 1,
            cell: Cell::new(29, 30),
            race: 1,
            ..Figure::default()
        };
        miner.job.id = JobId(34);
        miner.job.task = task::STONECUTTER;
        w.insert(9, miner);
        w.rts.workers.insert(
            9,
            WorkerData {
                target: 7,
                phase: 1,
                work: 500,
                ..WorkerData::default()
            },
        );
        w.rts.reserved.insert(7);

        assert!(w.rts_job(9, &mut GridPlanner));

        assert_eq!(w.figure(9).map(|f| f.job.id), Some(JobId(35)));
        let d = w.rts.workers.get(&9).copied().unwrap_or_default();
        assert_eq!(d.work, stroke_work(task::STONECUTTER), "one fresh stroke");
        assert_eq!(d.phase, 0, "not ready to take yet");
        assert!(
            w.rts.reserved.contains(&7),
            "the stone stays chosen until the take"
        );
    }

    /// FIG-JOB-58 (0x006E5B20): a plain worker's leave releases its chosen object
    /// — the death path reaches the leave first, so a worker killed on the walk to a tree
    /// no longer leaks the reservation (before, the plain-worker's early return skipped
    /// the release the employed path has).
    #[test]
    fn a_plain_workers_leave_releases_its_object() {
        use crate::figure::Figure;
        use crate::rts::objects::ResourceObject;
        use crate::{JobTable, MapGrid};

        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        w.rts
            .objects
            .resources
            .insert(7, ResourceObject::placed(0x205, Cell::new(30, 30), 0, 80));
        let mut worker = Figure {
            owner: 1,
            cell: Cell::new(29, 30),
            race: 1,
            ..Figure::default()
        };
        worker.job.task = task::WORKER;
        w.insert(9, worker);
        w.rts.workers.insert(
            9,
            WorkerData {
                area: Cell::new(30, 30),
                target: 7,
                ..WorkerData::default()
            },
        );
        w.rts.reserved.insert(7);

        w.leave_workplace(9);

        assert!(!w.rts.reserved.contains(&7), "the tree is choosable again");
        assert_eq!(w.rts.workers.get(&9).map(|d| d.target), Some(0));
    }

    /// FIG-JOB-03 (0x006EC620): the civilian idle re-arm adds the sim draw's low bit to the
    /// dwell, and a previous job 38 in walking mode 2 is restored at once (0x006ECD60,
    /// reading the previous record) instead of idling.
    #[test]
    fn the_civilian_idle_rearms_with_the_draw_and_promotes_a_pending_goto() {
        use crate::figure::Figure;
        use crate::job::JobRecord;
        use crate::{GridPlanner, JobTable, MapGrid};

        let jobs = JobTable::from_millis(&[(JobId(1), 1000)]);
        let mut w = World::new(MapGrid::flat(48), jobs);
        let mut worker = Figure {
            owner: 1,
            cell: Cell::new(20, 20),
            race: 1,
            ..Figure::default()
        };
        worker.job.id = JobId(1);
        worker.job.task = task::WORKER;
        w.insert(9, worker);
        let mut probe = w.rng;
        let expected = w.jobs.dwell(JobId(1)) + (probe.draw(u16::MAX) & 1);

        assert!(w.rts_job(9, &mut GridPlanner));
        assert_eq!(
            w.figure(9).map(|f| f.countdown),
            Some(expected),
            "the dwell plus the draw's low bit"
        );

        let mut w = World::new(MapGrid::flat(48), JobTable::from_millis(&[]));
        let mut worker = Figure {
            owner: 1,
            cell: Cell::new(20, 20),
            race: 1,
            ..Figure::default()
        };
        worker.job.id = JobId(1);
        worker.job.task = task::WORKER;
        worker.previous_job = JobRecord {
            id: JobId::GOTO,
            walking_mode: 2,
            ..JobRecord::default()
        };
        w.insert(9, worker);

        assert!(w.rts_job(9, &mut GridPlanner));
        assert_eq!(
            w.figure(9).map(|f| f.job.id),
            Some(JobId::GOTO),
            "the previous goto is restored, not idled away"
        );
        assert_eq!(w.figure(9).map(|f| f.countdown), Some(0));
    }

    /// FORMATION-01-03 / SIM-28: an order of its own takes a figure out of its formation
    /// (0x006FA3CE). The object gather (0x006FBC91) and the three area gathers
    /// (0x006FB12A/-B1CC/-B26E) call that cancel, so a worker ordered to gather leaves its slot;
    /// before, it wrote the gather job over its formation job and kept standing in the shape.
    #[test]
    fn a_gather_order_takes_a_worker_out_of_its_formation() {
        use crate::figure::Figure;
        use crate::formation::kind;
        use crate::rts::objects::ResourceObject;
        use crate::{JobTable, MapGrid};

        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let tree = Cell::new(30, 30);
        w.rts
            .objects
            .resources
            .insert(7, ResourceObject::placed(0x205, tree, 0, 80));
        // The worker and two soldiers of the player, side by side.
        for (slot, cell, task) in [
            (9u16, Cell::new(20, 20), task::WORKER),
            (10, Cell::new(21, 20), 11),
            (11, Cell::new(20, 21), 11),
        ] {
            let mut figure = Figure {
                owner: 1,
                unit_id: 1,
                cell,
                ..Figure::default()
            };
            figure.job.task = task;
            figure.job.id = crate::JobId::WARRIOR_NOTHING;
            w.insert(slot, figure);
        }
        assert!(w.toggle_formation(&[9, 10, 11], kind::LOOSE));
        let first = w.figure(9).map_or(0, |f| f.formation);
        assert_ne!(first, 0, "the worker joined");

        assert!(w.order_gather(9, 7));
        assert_eq!(w.figure(9).map(|f| f.formation), Some(0), "gather left");
        assert_eq!(
            w.figure(9).map(|f| f.formation_walk_modifier),
            Some(-10),
            "released as a member is"
        );
        // The other two are one member short: the loose record keeps its two.
        assert_eq!(w.formations.get(first).map(|f| f.members.len()), Some(2));

        // The area gather is an order of its own as well.
        assert!(w.toggle_formation(&[9, 10, 11], kind::LOOSE));
        let second = w.figure(9).map_or(0, |f| f.formation);
        assert_ne!(second, 0);
        assert!(w.order_gather_area(9, tree, Resource::Tree));
        assert_eq!(w.figure(9).map(|f| f.formation), Some(0));
        assert_eq!(w.formations.get(second).map(|f| f.members.len()), Some(2));
    }

    /// FORMATION-01-03 / SIM-28: the go-to-work command (0x006FD4C7) cancels the worker's
    /// activity once its validator accepted (0x006F9CB3), so a worker sent to work or to build
    /// leaves its formation. A refused order changes nothing.
    #[test]
    fn a_go_to_work_order_takes_a_worker_out_of_its_formation() {
        use crate::buildings::Building;
        use crate::figure::Figure;
        use crate::formation::kind;
        use crate::rts::construction::{building_flags, BuildingRecord};
        use crate::{JobTable, MapGrid};

        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        // A finished woodcutter's hut (kind 4, Gather(Tree) workplace) of the player.
        let hut = Cell::new(30, 30);
        w.rts.records.insert(
            5,
            BuildingRecord {
                owner: 1,
                kind: 4,
                race: 1,
                cell: hut,
                flags: building_flags::COMPLETE | building_flags::STANDING,
                max_workers: 5,
                ..BuildingRecord::default()
            },
        );
        w.buildings.insert(
            5,
            Building {
                cell: hut,
                owner: 1,
                kind: 4,
            },
        );
        for (slot, cell, task) in [
            (9u16, Cell::new(20, 20), task::WORKER),
            (10, Cell::new(21, 20), 11),
            (11, Cell::new(20, 21), 11),
        ] {
            let mut figure = Figure {
                owner: 1,
                race: 1,
                unit_id: 1,
                cell,
                ..Figure::default()
            };
            figure.job.task = task;
            figure.job.id = crate::JobId::WARRIOR_NOTHING;
            w.insert(slot, figure);
        }
        assert!(w.toggle_formation(&[9, 10, 11], kind::LOOSE));
        let id = w.figure(9).map_or(0, |f| f.formation);
        assert_ne!(id, 0);
        assert!(w.employ(9, 5));
        assert_eq!(w.figure(9).map(|f| f.formation), Some(0), "employed");
        assert_eq!(w.formations.get(id).map(|f| f.members.len()), Some(2));

        // A refused go-to-work (a full crew) leaves the worker in the formation it is in.
        if let Some(r) = w.rts.records.get_mut(&5) {
            r.workers = r.max_workers;
        }
        w.rts.records.insert(
            6,
            BuildingRecord {
                owner: 1,
                kind: 4,
                race: 1,
                cell: Cell::new(40, 40),
                flags: building_flags::COMPLETE | building_flags::STANDING,
                workers: 5,
                max_workers: 5,
                ..BuildingRecord::default()
            },
        );
        w.buildings.insert(
            6,
            Building {
                cell: Cell::new(40, 40),
                owner: 1,
                kind: 4,
            },
        );
        assert!(w.toggle_formation(&[9, 10, 11], kind::LOOSE));
        let id = w.figure(9).map_or(0, |f| f.formation);
        assert_ne!(id, 0);
        assert!(!w.employ(9, 6), "the crew is full");
        assert_eq!(w.figure(9).map(|f| f.formation), Some(id));
    }

    /// FORMATION-01-03 / SIM-28: a build order is the go-to-work command for each selected
    /// worker (0x006FBE11 -> 0x006FD4C7), so a builder leaves its formation as well.
    #[test]
    fn a_build_order_takes_a_worker_out_of_its_formation() {
        use crate::figure::Figure;
        use crate::formation::kind;
        use crate::rts::construction::BuildingRecord;
        use crate::{JobTable, MapGrid};

        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        // An unfinished site (kind 0x16) with its worker places.
        w.rts.records.insert(
            5,
            BuildingRecord {
                owner: 1,
                kind: 0x16,
                race: 1,
                cell: Cell::new(30, 30),
                max_workers: 3,
                ..BuildingRecord::default()
            },
        );
        w.buildings.insert(
            5,
            crate::buildings::Building {
                cell: Cell::new(30, 30),
                owner: 1,
                kind: 0x16,
            },
        );
        for (slot, cell, task) in [
            (9u16, Cell::new(20, 20), task::WORKER),
            (10, Cell::new(21, 20), 11),
            (11, Cell::new(20, 21), 11),
        ] {
            let mut figure = Figure {
                owner: 1,
                unit_id: 1,
                cell,
                ..Figure::default()
            };
            figure.job.task = task;
            figure.job.id = crate::JobId::WARRIOR_NOTHING;
            w.insert(slot, figure);
        }
        assert!(w.toggle_formation(&[9, 10, 11], kind::LOOSE));
        let id = w.figure(9).map_or(0, |f| f.formation);
        assert_ne!(id, 0);
        w.order_build(&[9], 5);
        assert_eq!(w.figure(9).map(|f| f.formation), Some(0), "building");
        assert_eq!(w.formations.get(id).map(|f| f.members.len()), Some(2));
    }

    /// A woodcutter (or, with `kind`, another worker) of hut 5 at (20, 20) in its search, with
    /// the work area at `area` and no tree on the map.
    fn searcher(at: Cell, area: Cell, kind: u8) -> World {
        use crate::figure::Figure;
        use crate::rts::construction::{building_flags, BuildingRecord};
        use crate::{JobTable, MapGrid};
        let jobs = JobTable::from_millis(&[(jobs::NOTHING, 1000), (jobs::WOOD_SEARCH, 5000)]);
        let mut w = World::new(MapGrid::flat(64), jobs);
        w.rts.records.insert(
            5,
            BuildingRecord {
                owner: 1,
                kind: 4,
                race: 1,
                cell: Cell::new(20, 20),
                flags: building_flags::COMPLETE | building_flags::STANDING,
                max_workers: 3,
                ..BuildingRecord::default()
            },
        );
        let mut f = Figure {
            owner: 1,
            cell: at,
            building: 5,
            race: 1,
            ..Figure::default()
        };
        f.job.task = kind;
        w.insert(9, f);
        w.enter_search(9, jobs::WOOD_SEARCH);
        w.rts.workers.entry(9).or_default().area = area;
        w
    }

    /// RTS-01-130 (0x006EF320's tail): with nothing found, a woodcutter by its building makes the
    /// building its work area and waits the search's own time, and is offered as an idle worker.
    /// The old rule measured from the work area and put it into job 1.
    #[test]
    fn a_gatherer_by_its_building_waits_there_with_nothing_to_gather() {
        let mut w = searcher(Cell::new(28, 20), Cell::new(60, 60), task::WOODCUTTER);
        let site = Cell::new(30, 30);
        assert!(
            w.nearest_idle_workers(1, site, 9).is_empty(),
            "a search about to run is no wait"
        );
        w.search(9, WOOD);
        let f = w.figure(9).cloned().unwrap_or_default();
        assert_eq!((f.job.id, f.cell), (jobs::WOOD_SEARCH, Cell::new(28, 20)));
        assert_eq!(f.countdown, w.jobs.dwell(jobs::WOOD_SEARCH));
        assert_eq!(
            w.rts.workers.get(&9).map(|d| d.area),
            Some(Cell::new(20, 20))
        );
        assert_eq!(w.nearest_idle_workers(1, site, 9), vec![9]);
    }

    /// Nine cells from the building it walks home to a place beside it, however near its work
    /// area is.
    #[test]
    fn a_gatherer_far_from_its_building_walks_home_with_nothing_to_gather() {
        let at = Cell::new(29, 20);
        let mut w = searcher(at, at, task::WOODCUTTER);
        w.search(9, WOOD);
        let f = w.figure(9).cloned().unwrap_or_default();
        assert_eq!(f.job.id, WOOD.home);
        let to = Cell::new(f.job.walk_to.0, f.job.walk_to.1);
        assert_ne!(to, Cell::new(20, 20), "not the building's own cell");
        assert!(engine_distance(to, Cell::new(20, 20)) <= gathering::HOME_RINGS);
    }

    /// A plain worker with nothing to gather goes idle (kind 2, 0x006DF980).
    #[test]
    fn a_plain_worker_with_nothing_to_gather_idles() {
        let at = Cell::new(40, 20);
        let mut w = searcher(at, at, task::WORKER);
        w.search(9, WOOD);
        assert_eq!(w.figure(9).map(|f| f.job.id), Some(jobs::NOTHING));
    }
    /// RTS-01-20 (0x006E7CD0 / 0x006E7DD0 -> 0x006FD783): the club maker (jobs 28 / 37) takes
    /// tools 0x13 and 0x12 when its building has work and puts tool 0x13 down (keeping 0x12)
    /// when the work is gone; the call is the same for every race (no race switch): the tool
    /// table's row of the figure's race picks the items (the orc row 5: 3292 hand, 3294 ranged).
    #[test]
    fn the_club_maker_takes_its_tools_to_work_and_puts_the_hand_tool_down_after() {
        use crate::figure::Figure;
        use crate::rts::construction::{building_flags, BuildingRecord};
        use crate::rts::workers::tool;
        use crate::{JobId, JobTable, MapGrid};
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let at = Cell::new(30, 30);
        w.rts.records.insert(
            5,
            BuildingRecord {
                owner: 1,
                kind: 0x89,
                race: 5,
                cell: at,
                flags: building_flags::COMPLETE | building_flags::STANDING,
                max_workers: 3,
                ..BuildingRecord::default()
            },
        );
        let mut f = Figure {
            owner: 1,
            race: 5,
            cell: Cell::new(31, 30),
            building: 5,
            ..Figure::default()
        };
        f.job.task = 19;
        w.insert(9, f);
        let melee = crate::units::MELEE_SLOT;
        let ranged = crate::units::RANGED_SLOT;
        w.rts.building_data.entry(5).or_default().has_work = true;
        w.production_job(9, JobId(28));
        assert_eq!(w.figure(9).map(|f| f.job.id.0), Some(37), "working");
        assert!(
            w.rts.records[&5].flags & building_flags::WORKING != 0,
            "flag 4 set"
        );
        let tools = |w: &World, slot: usize| w.figure(9).map(|f| f.equipment[slot]);
        assert_eq!(
            (tools(&w, melee), tools(&w, ranged)),
            (Some(tool(5, 0x13)), Some(tool(5, 0x12))),
            "tools 0x13 and 0x12 of the race's row"
        );
        assert_eq!((tool(5, 0x13), tool(5, 0x12)), (3292, 3294));
        // Still work: it stays in job 37 with the tools.
        w.production_job(9, JobId(37));
        assert_eq!(w.figure(9).map(|f| f.job.id.0), Some(37));
        // The work is gone: job 28 again, the hand tool is put down, the ranged tool stays.
        w.rts.building_data.entry(5).or_default().has_work = false;
        w.production_job(9, JobId(37));
        assert_eq!(w.figure(9).map(|f| f.job.id.0), Some(28), "waiting");
        assert!(
            w.rts.records[&5].flags & building_flags::WORKING == 0,
            "flag 4 cleared"
        );
        assert_eq!(
            (tools(&w, melee), tools(&w, ranged)),
            (Some(0), Some(tool(5, 0x12))),
            "0x13 goes, 0x12 stays"
        );
    }
}

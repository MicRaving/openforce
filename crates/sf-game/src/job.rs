// SPDX-License-Identifier: GPL-3.0-or-later
//! Figure jobs: ids, the job table and the job record (FIG-JOB-01..05).
//!
//! Every figure always has a current job. A job's handler runs when the figure's countdown
//! reaches 0; how long a job waits on entry comes from the game's own `data\JobData.des`, which is
//! read from the player's install, never shipped here.

use sf_assets::{DesBlock, DesDocument};

/// A job id (the engine's `kGdJob*` numbers, 0..=142).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct JobId(pub u16);

impl JobId {
    pub const NONE: JobId = JobId(0);
    pub const NOTHING: JobId = JobId(1);
    pub const WALK_TO_BASE_POINT: JobId = JobId(6);
    /// Walk to an object (a monument or bindstone) to attack it (0x006FAF7A: an attack order
    /// whose target record is kind 3 arms job 8; its arrival is job 40, FIG-JOB-07).
    pub const WALK_TO_ATTACK_MONUMENT: JobId = JobId(8);
    pub const CAST_RESOLVE: JobId = JobId(7);
    pub const GOTO: JobId = JobId(38);
    pub const HUNT_TARGET: JobId = JobId(39);
    pub const HIT_TARGET: JobId = JobId(40);
    pub const DIE: JobId = JobId(41);
    /// `kGdJobMeleeAbility`: an AI figure that cast an aura line (0x94..=0x96, War Cry and its
    /// kin) stands in its ability pose for the row's `Params[0]` ms, then falls idle (SPELL-01-05;
    /// the orc drummer/blower pose, whose movie carries `battle_orcdrummer`/`battle_orcblower`).
    pub const MELEE_ABILITY: JobId = JobId(81);
    pub const WARRIOR_NOTHING: JobId = JobId(42);
    pub const CAST: JobId = JobId(43);
    pub const PRE_CAST: JobId = JobId(103);
    /// PetIdle: a summoned pet's routine job (the job-3 dispatch, FIG-JOB-05's CHECK_BATTLE list).
    pub const PET_IDLE: JobId = JobId(106);
    /// AnimalIdle: a roaming animal's wait (0x006E3FD0, FIG-JOB-52; the walk job 109
    /// leads back into it).
    pub const ANIMAL_IDLE: JobId = JobId(108);
    pub const WALK_TO_NPC: JobId = JobId(110);
    pub const CRITICAL_HIT: JobId = JobId(111);
    pub const MANUAL_WALK_TO_TARGET: JobId = JobId(125);
    pub const CAST_POST_RESOLVE: JobId = JobId(138);
    /// CheckBattleSleep (FIG-JOB-03): an idling fighter's wait job.
    pub const CHECK_BATTLE_SLEEP: JobId = JobId(140);
    pub const WALK_TO_MASTER: JobId = JobId(139);
    /// HitTargetRange2 (COMBAT-01-09): the shot's recovery job.
    pub const HIT_TARGET_RANGE2: JobId = JobId(74);
    /// WarTowerIdle: a tower crew's routine job (the job-3 dispatch).
    pub const WAR_TOWER_IDLE: JobId = JobId(142);
    /// Walk to a building to attack it (INPUT-01-04: an attack order whose target is kind 2).
    pub const WALK_TO_ATTACK_BUILDING: JobId = JobId(141);
    /// Walk onto a portal object (INPUT-01-07, CAMPAIGN-01-05).
    pub const WALK_TO_PORTAL: JobId = JobId(102);
}

/// The engine's idle class (0x006E3940): Nothing (1) and the other jobs in which a figure
/// stands and waits (WarriorNothing 42, PetIdle 106, CheckBattleSleep 140 and the rest). The
/// talk-target test (handlers), the script's `FigureJob{Job = JobIdle}` (pump), the standing
/// placement (figure_motion) and the drawing's job-1 movie arm (0x007DAB80 maps every one of
/// these jobs to draw job 1) all read this one list.
pub const IDLE_JOBS: [u16; 20] = [
    1, 19, 23, 28, 32, 42, 44, 47, 51, 52, 76, 82, 95, 104, 106, 112, 119, 126, 134, 140,
];

/// Whether `job` is in the engine's idle class (0x006E3940).
pub fn is_idle_class(job: u16) -> bool {
    IDLE_JOBS.contains(&job)
}

/// The number of rows the engine reads from the job table (`J0`..`J142`).
pub const JOB_TABLE_ROWS: usize = 143;

/// Job durations, from `JobData.des` (`[JobData]`, keys `J0`..`J142` in milliseconds).
///
/// The engine stores each row as `(ms / 100) << 16`: the high word is the dwell in ticks, the
/// whole value the walking cost base (FIG-JOB-08).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobTable {
    rows: [u32; JOB_TABLE_ROWS],
}

impl Default for JobTable {
    /// A table with no row: every job lasts 0 ms (the engine's answer for a missing key).
    fn default() -> Self {
        Self {
            rows: [0; JOB_TABLE_ROWS],
        }
    }
}

/// Why a job table could not be built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobTableError {
    NoJobDataSection,
    BadValue { key: String, value: String },
}

impl std::fmt::Display for JobTableError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JobTableError::NoJobDataSection => write!(f, "no [JobData] section"),
            JobTableError::BadValue { key, value } => {
                write!(f, "JobData row {key} has a non-numeric value '{value}'")
            }
        }
    }
}

impl std::error::Error for JobTableError {}

impl JobTable {
    /// Build the table from a parsed `JobData.des`. Rows the file does not carry stay 0, as in
    /// the engine (a missing key reads as 0 ms).
    pub fn from_des(doc: &DesDocument) -> Result<Self, JobTableError> {
        let section = find_block(&doc.root, "JobData").ok_or(JobTableError::NoJobDataSection)?;
        let mut rows = [0u32; JOB_TABLE_ROWS];
        for record in section.all_records() {
            let Some(index) = record
                .key
                .strip_prefix('J')
                .and_then(|n| n.parse::<usize>().ok())
            else {
                continue;
            };
            let Some(row) = rows.get_mut(index) else {
                continue;
            };
            let ms: u32 = record
                .value
                .trim()
                .parse()
                .map_err(|_| JobTableError::BadValue {
                    key: record.key.clone(),
                    value: record.value.clone(),
                })?;
            *row = (ms / 100) << 16;
        }
        Ok(Self { rows })
    }

    /// A table from explicit millisecond values (tests, tools).
    pub fn from_millis(ms: &[(JobId, u32)]) -> Self {
        let mut rows = [0u32; JOB_TABLE_ROWS];
        for &(id, value) in ms {
            if let Some(row) = rows.get_mut(usize::from(id.0)) {
                *row = (value / 100) << 16;
            }
        }
        Self { rows }
    }

    /// The whole row: dwell ticks in the high word.
    pub fn row(&self, id: JobId) -> u32 {
        self.rows.get(usize::from(id.0)).copied().unwrap_or(0)
    }

    /// The dwell on entry, in ticks.
    pub fn dwell(&self, id: JobId) -> u16 {
        (self.row(id) >> 16) as u16
    }
}

fn find_block<'a>(block: &'a DesBlock, name: &str) -> Option<&'a DesBlock> {
    if block.name == name {
        return Some(block);
    }
    block.children().find_map(|child| find_block(child, name))
}

/// What a job aims at: nothing, a figure, a building or an object, with its cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct JobTarget {
    /// 0 none, 1 figure, 2 building, 3 object.
    pub kind: u8,
    pub index: u16,
    pub x: u16,
    pub y: u16,
}

/// A job record (the figure carries three: current, next and previous).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct JobRecord {
    pub id: JobId,
    pub task: u8,
    pub flags: u16,
    pub pathing_mode: u8,
    pub target: JobTarget,
    /// The order's action: for an attack `10000` (a normal blow), for a cast the spell line and
    /// the spell id (INPUT-01-04, INPUT-01-08; record +14 and +16).
    pub action_type: u16,
    pub action_sub: u16,
    pub walking_mode: u8,
    pub walk_to: (u16, u16),
}

/// Job-record flag bits (`job.flags`).
pub mod job_flags {
    /// A switch to this record is pending (next record), or the job was ordered.
    pub const MANUAL_JOB_CHANGE: u16 = 0x0001;
    pub const SKIP_ONCE: u16 = 0x0002;
    pub const MANUAL_HIT_TARGET: u16 = 0x0004;
    /// A walk starts (set by a walk order, cleared by the first step; 0x007693A0, 0x006E3660).
    pub const START_WALK: u16 = 0x0010;
    pub const RUN_MODE: u16 = 0x0020;
    pub const WAR: u16 = 0x0040;
    pub const CHECK_BATTLE: u16 = 0x0080;
    pub const SUPERIOR_PATHING: u16 = 0x0400;
    /// The running blow is the dwarf Warrior's whirl (set as the blow is armed, 0x006E0830;
    /// FIG-JOB-T4). Read by the drawing alone.
    pub const ROUND_HIT: u16 = 0x0800;
    /// The running blow is the orc Spearman's wide swing; as [`ROUND_HIT`].
    pub const SCYTHE_HIT: u16 = 0x1000;
    /// The mark a dying Assassin's job record takes (0x006FA035, SPELL-01-44).
    pub const DEATH_RING: u16 = 0x2000;
    /// The three marks of a blow: every job entry clears them, and so does job 40 when its cycle
    /// ran out (0x006F14B0, its case 0x28).
    pub const BLOW_MARKS: u16 = ROUND_HIT | SCYTHE_HIT | DEATH_RING;
    /// Ours (CUTSCENE-01-18): the walk is a script's `Goto`. A script walk that a hard blocker
    /// (an enemy or the avatar) refuses after its ten waits re-plans instead of giving up, so the
    /// figure goes round or waits for the blocker to move. Set on the pending record by the script
    /// pump; the engine's own walks do not carry it.
    ///
    /// Bit 0x0200 is outside the mask an entering job clears (`enter_job_flags` drops 0x38C0 =
    /// WAR, CHECK_BATTLE, 0x0800, 0x1000, 0x2000), so the flag survives the switch from the pending
    /// record to the running job. On 0x0800 it was cleared there and the rule never ran.
    pub const SCRIPT_GOTO: u16 = 0x0200;
    /// Ours (not read): command `0xFB8`'s third byte - the attack-anything byte - carried on the
    /// kind-2 job record from the order to its blow. The engine needs no such byte at the blow
    /// (its kind-2 swing 0x006E0B00 has no owner test, RTS-01-121), but ours keeps the listed
    /// deviation for **unforced** orders only: `building_swing` lets an own or allied building
    /// take the blow only while this bit is set (PARITY "Own buildings", owner 2026-11-30). It
    /// rides the job's flags word, so a save writes it with the job (SAVE-01's figure record).
    /// Nothing else sets it: `World::issue` copies it from the pending record alone, so an AI or
    /// script order without the byte and a fight the figure picks itself never carry it.
    pub const ATTACK_ANYTHING: u16 = 0x0008;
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

    #[test]
    fn the_table_reads_milliseconds_and_floors_to_ticks() {
        let text = b"[JobData]\n{\n// ms\n\tJ0  =     0\n\tJ7  =  1000 // kGdJobCastPreResolve\n\tJ38 =   790\n\tJ142 = 1599\n}\n";
        let doc = DesDocument::parse(text).unwrap();
        let table = JobTable::from_des(&doc).unwrap();
        assert_eq!(table.dwell(JobId(7)), 10);
        assert_eq!(table.dwell(JobId(38)), 7);
        assert_eq!(table.row(JobId(38)), 7 << 16);
        assert_eq!(table.dwell(JobId(142)), 15);
        assert_eq!(table.dwell(JobId(200)), 0, "rows past the table read 0");
    }

    #[test]
    fn the_idle_class_is_the_engines_twenty_jobs() {
        // 0x006E3940: Nothing (1), WarriorNothing (42) and the rest of the stand-and-wait jobs.
        for job in [
            1u16, 19, 23, 28, 32, 42, 44, 47, 51, 52, 76, 82, 95, 104, 106, 112, 119, 126, 134, 140,
        ] {
            assert!(is_idle_class(job), "job {job} is in the idle class");
        }
        // A walk, a blow, a shot, a cast, an ability and a tower's idle (142) are not.
        for job in [
            0u16, 2, 7, 10, 18, 26, 38, 39, 40, 41, 43, 71, 74, 81, 103, 108, 125, 139, 141, 142,
        ] {
            assert!(!is_idle_class(job), "job {job} is outside the idle class");
        }
    }

    #[test]
    fn a_file_without_the_section_is_refused() {
        let doc = DesDocument::parse(b"[Other]\n{\n\tJ1 = 5\n}\n").unwrap();
        assert_eq!(
            JobTable::from_des(&doc),
            Err(JobTableError::NoJobDataSection)
        );
    }
}

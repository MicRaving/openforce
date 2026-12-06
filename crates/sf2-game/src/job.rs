// SPDX-License-Identifier: GPL-3.0-or-later
//! Jobs: the timed actions a figure's chains run (`SF2-RULES-C-JOBS`, `SF2-WORLD-JOBS`).
//!
//! A job is a kind, a start tick and the ticks its steps fall on. The kinds and their shipped
//! durations come from `gdbasevalues.xml` (`<JobData>`); the timing rules are the constructors'
//! (melee blow at 55 % of the duration, the die job's 5 / 10 / 30 ticks). This module is pure: it
//! knows nothing of the world, so every rule here has a unit test.

use std::collections::BTreeMap;

use crate::stats::FigureStats;

/// The blow of a melee job lands at this share of its duration (`src: 0x0088ED20 [decomp]`).
pub const BLOW_SHARE: f32 = 0.55;

/// A `CGdJobIdle` runs one step after this many ticks (1 s), then its chain starts a new one
/// (`src: 0x0084E370`, `0x0084E710` [decomp]; `SF2-RULES-C-JOBS`).
pub const IDLE_TICKS: u64 = 10;

/// The die job's duration when the figure has neither die flag: the table value of job 10
/// (`gdbasevalues.xml`, 1000 ms) in ticks.
pub const DIE_TICKS_TABLE: u64 = 10;
/// The die job of a figure with the long-die flag (`+0xc4` bit `0x20`): 30 ticks, 10 when the
/// figure's class (`+0xdc`) is 5 (`src: 0x00877A90 [decomp]`).
pub const DIE_TICKS_LONG: u64 = 30;
/// The die job of a figure with the short-die flag (`+0xc4` bit 0): 5 ticks.
pub const DIE_TICKS_SHORT: u64 = 5;
/// The long-die figure of class 5.
pub const DIE_TICKS_LONG_CLASS5: u64 = 10;

/// The corpse of a figure of class 2 or 3 lies this long, counted from the start of the die job
/// (`src: 0x008C41D0 [decomp]`): 3 minutes.
pub const CORPSE_TICKS_CLASS23: u64 = 1800;
/// The corpse of a class 3 figure in single player: 6 minutes (`src: 0x008C41D0 [decomp]`).
pub const CORPSE_TICKS_CLASS3_SINGLE: u64 = 3600;

/// What a job is (the ids of `gdbasevalues.xml` `<JobData>`; the other kinds arrive with their
/// chains).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum JobKind {
    /// `CGdJobIdle`, id 1.
    Idle,
    /// `CGdJobGoto`, id 2.
    Goto,
    /// `CGdJobHitTargetMelee`, id 5.
    HitMelee,
    /// `CGdJobHitTargetRanged1`, id 6: the draw of the bow; its end step launches the projectile.
    HitRanged1,
    /// `CGdJobHitTargetRanged2`, id 7: the follow-through after the launch.
    HitRanged2,
    /// `CGdJobDie`, id 10.
    Die,
    /// `CGdJobCorpseRot`, id 11.
    CorpseRot,
    /// `CGdJobCast`, id 8: the cast time of a spell (`SF2-RULES-E-CAST`).
    Cast,
    /// `CGdJobCastResolve`, id 9: the resolve half after a timed cast.
    CastResolve,
    /// `CGdJobInstantCast`, id 30: one tick after an instant cast.
    InstantCast,
    /// `CGdJobEvisceration`, id 23: the animation job of command 125 (`SF2-RULES-E-MELEE`).
    Evisceration,
}

impl JobKind {
    /// The kind's id in `gdbasevalues.xml`.
    #[must_use]
    pub fn id(self) -> u32 {
        match self {
            Self::Idle => 1,
            Self::Goto => 2,
            Self::HitMelee => 5,
            Self::HitRanged1 => 6,
            Self::HitRanged2 => 7,
            Self::Die => 10,
            Self::CorpseRot => 11,
            Self::Cast => 8,
            Self::CastResolve => 9,
            Self::InstantCast => 30,
            Self::Evisceration => 23,
        }
    }
}

/// How a job (and then its chain) ended (`SF2-RULES-C-JOBS`: "result codes seen by the chains").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum JobResult {
    /// 1: the job ran to its end.
    Done,
    /// 2: aborted or cancelled.
    Aborted,
    /// 3: the target is gone or the way is lost; the chain cannot continue.
    TargetLost,
    /// 4: a failure kind that also notifies the figure's AI.
    Failed4,
    /// 5: the other failure kind that notifies the AI.
    Failed5,
}

impl JobResult {
    /// The code the original's chains see.
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            Self::Done => 1,
            Self::Aborted => 2,
            Self::TargetLost => 3,
            Self::Failed4 => 4,
            Self::Failed5 => 5,
        }
    }

    /// Is it one of the failure codes 3 to 5 that notify the AI?
    #[must_use]
    pub fn is_failure(self) -> bool {
        self.code() >= 3
    }
}

/// How a chain is asked to stop (`SF2-RULES-C-JOBS`, chain virtuals 8 and 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cancel {
    /// Chain slot 8: a melee blow that has landed still runs to its end.
    Soft,
    /// Chain slot 9: the job is dropped at once.
    Hard,
}

/// One running job: its kind and the ticks its steps fall on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Job {
    /// What it is.
    pub kind: JobKind,
    /// The tick it was created on.
    pub start: u64,
    /// The tick of its end step (step 1); `u64::MAX` for a job that ends when its work is done
    /// (the walk).
    pub end: u64,
    /// The tick of the blow (step 3) of a melee job.
    pub blow: Option<u64>,
    /// Has the blow landed? (A soft abort lets a job that has struck run on.)
    pub blow_done: bool,
}

/// Round a tick count the way the job constructors do: to the nearest tick, half up.
fn round_ticks(value: f32) -> u64 {
    value.max(0.0).round() as u64
}

impl Job {
    /// A job with one end step `ticks` after `now`; a duration that rounds to nothing is one tick
    /// (the constructor's "JobDuration <= 0" warning, `SF2-RULES-C-JOBS`).
    #[must_use]
    pub fn timed(kind: JobKind, now: u64, ticks: u64) -> Self {
        Self {
            kind,
            start: now,
            end: now + ticks.max(1),
            blow: None,
            blow_done: false,
        }
    }

    /// An idle job: one step after [`IDLE_TICKS`].
    #[must_use]
    pub fn idle(now: u64) -> Self {
        Self::timed(JobKind::Idle, now, IDLE_TICKS)
    }

    /// A walk: no timed step, it ends when the figure has arrived or cannot go on.
    #[must_use]
    pub fn goto(now: u64) -> Self {
        Self {
            kind: JobKind::Goto,
            start: now,
            end: u64::MAX,
            blow: None,
            blow_done: false,
        }
    }

    /// A melee hit job (`src: 0x0088ED20 [decomp]`): `attack_ms` is the attack entry's duration
    /// as stored, rounded to 100 ms as the loader does (`(x + 50) / 100 * 100`); the end is
    /// `round(duration x factor x 10 x 0.001)` ticks after the start and step 3 falls at
    /// `round(length x 0.55)` ticks after it, never on the start tick itself.
    #[must_use]
    pub fn melee(now: u64, attack_ms: u32, factor: f32) -> Self {
        let rounded_ms = (attack_ms + 50) / 100 * 100;
        let length = round_ticks(rounded_ms as f32 * factor * 10.0 * 0.001).max(1);
        let blow = round_ticks(length as f32 * BLOW_SHARE).clamp(1, length);
        Self {
            kind: JobKind::HitMelee,
            start: now,
            end: now + length,
            blow: Some(now + blow),
            blow_done: false,
        }
    }

    /// The length in ticks of a finite job.
    #[must_use]
    pub fn length(&self) -> u64 {
        self.end.saturating_sub(self.start)
    }
}

/// The duration factor of an attack (`SF2-RULES-A-SPEED`, `src: 0x0080FE70 [decomp]`): 2.0, 1.33,
/// 0.8 or 0.66 by which of the status ids `0x3d..=0x40` the figure carries (checked in id
/// order; the pairing of id and factor follows the listing order and is `conf: low`), minus
/// `slow x 0.01` for a slow effect, times 0.8 when riding (`src: 0x0088ED20`). A factor above 1
/// makes the attack slower.
#[must_use]
pub fn speed_factor(stats: &FigureStats, riding: bool, slow: f32) -> f32 {
    const BY_STATUS: [(u16, f32); 4] = [(0x3d, 2.0), (0x3e, 1.33), (0x3f, 0.8), (0x40, 0.66)];
    let mut factor = BY_STATUS
        .iter()
        .find(|(status, _)| stats.statuses.contains(status))
        .map_or(1.0, |(_, factor)| *factor);
    factor -= slow * 0.01;
    factor = factor.max(0.01);
    if riding {
        factor *= 0.8;
    }
    factor
}

/// The flags of a figure that pick its die job and its corpse (`SF2-RULES-C-JOBS`). The bits sit
/// in the figure's flag words (`+0xc4`, `+0xc6`) and the class word `+0xdc`; **which unit or
/// ability sets them is not found**, so a figure carries none until a rule or a test sets them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeathFlags {
    /// `+0xc4` bit 0: a 5-tick die job and no corpse.
    pub short: bool,
    /// `+0xc4` bit `0x20`: a 30-tick die job (10 for class 5) and no corpse.
    pub long: bool,
    /// The class word `+0xdc` (0 when unknown).
    pub class: u8,
    /// `+0xc6` bit 0: the corpse never rots.
    pub lasting: bool,
}

impl DeathFlags {
    /// The die job's length in ticks (`src: 0x00877A90 [decomp]`).
    #[must_use]
    pub fn die_ticks(&self) -> u64 {
        if self.long {
            if self.class == 5 {
                DIE_TICKS_LONG_CLASS5
            } else {
                DIE_TICKS_LONG
            }
        } else if self.short {
            DIE_TICKS_SHORT
        } else {
            DIE_TICKS_TABLE
        }
    }

    /// Is the figure removed the moment the die job ends, leaving no corpse
    /// (`src: 0x00877B10 [decomp]`)?
    #[must_use]
    pub fn leaves_no_corpse(&self) -> bool {
        self.short || self.long
    }

    /// The corpse-rot step's delay in ticks after the die job ends: `max(1, T - D)` with `D` the
    /// table length of the die job and `T` 1800 for class 2 or 3, 3600 for class 3 in single
    /// player, else the table length of the rot job (`src: 0x008C41D0 [decomp]`). `None` when the
    /// corpse never rots.
    #[must_use]
    pub fn rot_delay(&self, single_player: bool, values: &GameValues) -> Option<u64> {
        if self.lasting {
            return None;
        }
        let total = if self.class == 3 && single_player {
            CORPSE_TICKS_CLASS3_SINGLE
        } else if self.class == 2 || self.class == 3 {
            CORPSE_TICKS_CLASS23
        } else {
            values.job_ticks(JobKind::CorpseRot)
        };
        Some(total.saturating_sub(values.job_ticks(JobKind::Die)).max(1))
    }
}

/// One `<WalkType>` row of `gdbasevalues.xml`: speeds in world units per second.
#[derive(Debug, Clone, PartialEq)]
pub struct WalkType {
    /// `slow`, `normal`, `fast`, `veryfast`, `titan`.
    pub name: String,
    /// `speedwalk`.
    pub walk: f32,
    /// `speedrun`.
    pub run: f32,
    /// `acceleration` (not used by the walk; kept as read).
    pub acceleration: f32,
}

/// The numbers of `gdbasevalues.xml` the job machine reads: the job durations and the walk types.
#[derive(Debug, Clone, PartialEq)]
pub struct GameValues {
    job_ms: BTreeMap<u32, u32>,
    walk_types: Vec<WalkType>,
}

/// The walk type a figure has until a unit or rule names another. **Open:** no unit field that
/// selects a walk type was found (`SF2-WORLD-JOBS`); `normal` is the stand-in.
pub const DEFAULT_WALK_TYPE: &str = "normal";

fn attribute(tag: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let at = tag.find(&needle)? + needle.len();
    let rest = tag.get(at..)?;
    let end = rest.find('"')?;
    Some(rest.get(..end)?.to_owned())
}

impl GameValues {
    /// The rows of the shipped `base\data\gdbasevalues.xml` (Gold, Faith in Destiny and Demons
    /// of the Past agree; `[data gdbasevalues.xml]`). A test compares them with the file.
    #[must_use]
    pub fn shipped() -> Self {
        let jobs = [
            (1, 0),
            (2, 0),
            (3, 1000),
            (4, 1000),
            (7, 1000),
            (8, 1000),
            (9, 1000),
            (10, 1000),
            (11, 19000),
            (12, 1000),
            (15, 300),
            (17, 1500),
            (20, 1000),
            (23, 1000),
            (24, 1000),
            (25, 1000),
            (26, 1000),
        ];
        let walks = [
            ("slow", 2.3, 2.3, 0.2),
            ("normal", 2.3, 4.8, 0.5),
            ("fast", 2.3, 5.8, 0.5),
            ("veryfast", 2.3, 8.0, 0.5),
            ("titan", 2.3, 4.8, 0.3),
        ];
        Self {
            job_ms: jobs.into_iter().collect(),
            walk_types: walks
                .into_iter()
                .map(|(name, walk, run, acceleration)| WalkType {
                    name: name.to_owned(),
                    walk,
                    run,
                    acceleration,
                })
                .collect(),
        }
    }

    /// Read the `<Job id duration>` and `<WalkType ...>` rows of a `gdbasevalues.xml` text.
    #[must_use]
    pub fn from_xml(text: &str) -> Self {
        let mut job_ms = BTreeMap::new();
        let mut walk_types = Vec::new();
        for tag in text.split('<').skip(1) {
            let tag = tag.split('>').next().unwrap_or("");
            if let Some(rest) = tag.strip_prefix("Job ") {
                let id = attribute(rest, "id").and_then(|v| v.parse::<u32>().ok());
                let ms = attribute(rest, "duration").and_then(|v| v.parse::<u32>().ok());
                if let (Some(id), Some(ms)) = (id, ms) {
                    job_ms.insert(id, ms);
                }
            } else if let Some(rest) = tag.strip_prefix("WalkType ") {
                let number = |key: &str| attribute(rest, key).and_then(|v| v.parse::<f32>().ok());
                if let (Some(name), Some(walk), Some(run), Some(acceleration)) = (
                    attribute(rest, "name"),
                    number("speedwalk"),
                    number("speedrun"),
                    number("acceleration"),
                ) {
                    walk_types.push(WalkType {
                        name,
                        walk,
                        run,
                        acceleration,
                    });
                }
            }
        }
        Self { job_ms, walk_types }
    }

    /// The default duration of a job kind in ticks: `round(ms x 10 x 0.001)`
    /// (`SF2-RULES-A-TICK`), at least one.
    #[must_use]
    pub fn job_ticks(&self, kind: JobKind) -> u64 {
        let ms = self.job_ms.get(&kind.id()).copied().unwrap_or(0);
        u64::from((ms + 50) / 100).max(1)
    }

    /// The table duration of the job with this id in milliseconds (0 when the file lists none).
    #[must_use]
    pub fn job_ms(&self, id: u32) -> u32 {
        self.job_ms.get(&id).copied().unwrap_or(0)
    }

    /// One walk type by name.
    #[must_use]
    pub fn walk_type(&self, name: &str) -> Option<&WalkType> {
        self.walk_types.iter().find(|row| row.name == name)
    }

    /// The walk types, file order.
    #[must_use]
    pub fn walk_types(&self) -> &[WalkType] {
        &self.walk_types
    }
}

impl Default for GameValues {
    fn default() -> Self {
        Self::shipped()
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_enum!(JobKind {
    0 => Idle {}, 1 => Goto {}, 2 => HitMelee {}, 3 => HitRanged1 {}, 4 => HitRanged2 {},
    5 => Die {}, 6 => CorpseRot {}, 7 => Cast {}, 8 => CastResolve {}, 9 => InstantCast {},
    10 => Evisceration {},
});
crate::codec::codec_enum!(JobResult {
    0 => Done {}, 1 => Aborted {}, 2 => TargetLost {}, 3 => Failed4 {}, 4 => Failed5 {},
});
crate::codec::codec_struct!(Job {
    kind,
    start,
    end,
    blow,
    blow_done
});
crate::codec::codec_struct!(DeathFlags {
    short,
    long,
    class,
    lasting
});
crate::codec::codec_struct!(WalkType {
    name,
    walk,
    run,
    acceleration
});
crate::codec::codec_struct!(GameValues { job_ms, walk_types });

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::stats::FigureClass;

    #[test]
    fn a_melee_job_strikes_at_55_percent_and_never_on_its_first_tick() {
        // 1000 ms -> 10 ticks, blow after round(5.5) = 6.
        let job = Job::melee(100, 1000, 1.0);
        assert_eq!((job.start, job.end, job.blow), (100, 110, Some(106)));
        // 1040 ms rounds to 1000 first (`(x + 50) / 100 * 100`).
        assert_eq!(Job::melee(0, 1040, 1.0).end, 10);
        assert_eq!(Job::melee(0, 1050, 1.0).end, 11);
        // A very short job still strikes one tick after the start (the 150 ms clamp).
        let short = Job::melee(7, 100, 0.66);
        assert_eq!((short.end, short.blow), (8, Some(8)));
        // The factor scales the length: 1500 ms x 2.0 = 30 ticks, blow at round(16.5) = 17.
        let slow = Job::melee(0, 1500, 2.0);
        assert_eq!((slow.length(), slow.blow), (30, Some(17)));
    }

    #[test]
    fn the_speed_factor_follows_the_status_slow_and_riding() {
        let mut stats = FigureStats::from_values(10, 0, 0, 1, FigureClass::Other);
        assert!((speed_factor(&stats, false, 0.0) - 1.0).abs() < 1e-6);
        stats.statuses.insert(0x3e);
        assert!((speed_factor(&stats, false, 0.0) - 1.33).abs() < 1e-6);
        assert!((speed_factor(&stats, false, 30.0) - 1.03).abs() < 1e-5);
        assert!((speed_factor(&stats, true, 0.0) - 1.064).abs() < 1e-5);
    }

    #[test]
    fn the_die_job_is_5_10_or_30_ticks_by_figure() {
        let none = DeathFlags::default();
        assert_eq!(none.die_ticks(), 10);
        assert!(!none.leaves_no_corpse());
        let short = DeathFlags {
            short: true,
            ..none
        };
        assert_eq!(short.die_ticks(), 5);
        assert!(short.leaves_no_corpse());
        let long = DeathFlags { long: true, ..none };
        assert_eq!(long.die_ticks(), 30);
        let class5 = DeathFlags {
            long: true,
            class: 5,
            ..none
        };
        assert_eq!(class5.die_ticks(), 10);
    }

    #[test]
    fn the_corpse_rots_after_190_1800_or_3600_ticks_counted_from_the_die_job() {
        let values = GameValues::shipped();
        let flags = |class, lasting| DeathFlags {
            class,
            lasting,
            ..DeathFlags::default()
        };
        // The delay after the die job ends is T - D with D = 10.
        assert_eq!(flags(0, false).rot_delay(true, &values), Some(180));
        assert_eq!(flags(2, false).rot_delay(true, &values), Some(1790));
        assert_eq!(flags(3, false).rot_delay(false, &values), Some(1790));
        assert_eq!(flags(3, false).rot_delay(true, &values), Some(3590));
        assert_eq!(flags(3, true).rot_delay(true, &values), None, "never rots");
    }

    #[test]
    fn the_shipped_values_read_back_from_their_xml() {
        let xml = r#"<JobData>
            <Job id="10" duration="1000" />
            <Job id="11" duration="19000" />
            <Job id="15" duration="300" />
        </JobData>
        <WalkSpeeds>
            <WalkType name="normal" speedwalk="2.3" speedrun="4.8" acceleration="0.5" />
            <WalkType name="slow" speedwalk="2.3" speedrun="2.3" acceleration="0.2" />
        </WalkSpeeds>"#;
        let read = GameValues::from_xml(xml);
        let shipped = GameValues::shipped();
        for kind in [JobKind::Die, JobKind::CorpseRot] {
            assert_eq!(read.job_ticks(kind), shipped.job_ticks(kind));
        }
        assert_eq!(read.job_ticks(JobKind::CorpseRot), 190);
        assert_eq!(read.walk_type("normal"), shipped.walk_type("normal"));
        assert_eq!(read.walk_type("slow"), shipped.walk_type("slow"));
        assert!(read.walk_type("titan").is_none());
    }
}

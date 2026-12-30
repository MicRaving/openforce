// SPDX-License-Identifier: GPL-3.0-or-later
//! Which animation a figure plays and how far into it: pure functions of the figure's job.
//!
//! The engine registers each figure's clips by job (`object/object_figure_init.lua`,
//! `CreateMovieLib`: `kGdJobDefault` -> idle, `kGdJobGroupWalk` -> walk/run, `kGdJobStrike` and
//! friends -> `attack*`, `kGdJobCast` -> `cast*`, `kGdJobCriticalHit` -> `hit*`, `kGdJobDie` ->
//! `die`). The job ids are FIG-JOB's (38 goto, 40 hit target, 41 die, 42 warrior nothing, 43 cast,
//! 110 walk to NPC, 111 critical hit, 125 manual walk). One-shot clips are played *stretched*
//! over the job's own length (`kDrwPlayStretched`): the clip time is the fraction of the
//! countdown that has elapsed. Walk cycles advance with distance (`SetWalkCycleDistance`), so
//! the feet do not slide.
//!
//! The draw job is not always the sim job: `0x007DAB80` maps job 7 (CastPreResolve) to 138
//! (CastResolve), so the one `resolveenemy`/`resolveself` movie spans the whole resolve phase
//! (jobs 7 and 138) and is not restarted when 138 begins (FIG-JOB-T4 rule 8). A walking figure
//! below 26 % life, or one falling back, plays the walk group's `retreat` movie (`0x007DB5F0`,
//! job 2 of the draw namespace; FIG-JOB-T4 rule 10).
//!
//! Which `.bob` a [`ClipKind`] resolves to is [`ClipKind::candidates`]; the rest of the
//! pipeline lives in `figure_model.rs`.

/// The job-record flag that turns a walk into a run (`FIG-JOB`: job flags 0x20).
pub const RUN_MODE: u16 = 0x0020;

/// The job-record flag that turns a walk into the war walk (`FIG-JOB`: job flags 0x40). The
/// engine's walk branch reads it **before** the run flag (`0x007DB5F0`, draw job 2), so a
/// figure with both walks the war clip.
pub const WAR_MODE: u16 = 0x0040;

/// The animation family a job plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClipKind {
    Idle,
    Walk,
    Run,
    /// The walk group's war walk (`kDrwAnimWar`): the movie a walking figure plays while its
    /// job's WAR flag (0x40) is set and its life left is above 25 % — the `run` clip in the
    /// human library, its own `runwar` in most others, and always its own `walkcycle`
    /// ([`crate::walk_cycles::walk_cycle`]). The engine checks it before the run
    /// (`0x007DB5F0`, draw job 2; FIG-JOB-T4 rule 10).
    War,
    Attack,
    /// The draw of a shot (job 71, `kGdJobHitTargetRange1`).
    Aim,
    /// The release of a shot (job 74, `kGdJobHitTargetRange2`).
    Shoot,
    /// The wind-up of a cast (job 43, `kGdJobCast`, played stretched over the job).
    Cast,
    /// The release of a cast at another figure or a position (job 138, `kGdJobCastResolve`,
    /// the first movie of the entry: `resolveenemy`).
    Resolve,
    /// The release of a cast at the caster itself (the entry's second movie: `resolveself`).
    ResolveSelf,
    Hit,
    Die,
    /// The idle variant `n` (`1..=6`): the library's `kDrwAnimSpecial<n>` of the "nothing" job
    /// group (FIG-JOB-T4 rule 6). A library without that variant plays the plain idle.
    Special(u8),
    /// The "nothing" job group's war idle (`kDrwAnimWar = "idlewar"`, FIG-JOB-T4 rule 6): a
    /// job-1 figure whose job's WAR flag (0x40) is set and that is neither speaking nor in a
    /// dialog. A library without it falls back to its special or the plain idle.
    IdleWar,
    /// The "nothing" job group's talking idle (`kDrwAnimTalkIdle`, FIG-JOB-T4 rule 6): a job-1
    /// figure a dialog is open on (figure flag CUR_ACTIVE_DIALOG) that is not speaking itself.
    TalkIdle,
    /// The "nothing" job group's talking movie (`kDrwAnimTalk`): a job-1 figure that is speaking
    /// (figure flag IS_TALKING). The libraries register `{"talkidle", "talk1", "talk2"}`, the
    /// hero male its own `talk3..8`, as variants: one is drawn at random each time the movie is
    /// selected ([`ClipKind::variants_for`], [`MovieChoice`]; RENDER-06-V1).
    Talk,
    /// The walk group's wounded/limping walk (`kDrwAnimRetreat = "retreat"`): the clip a figure
    /// below 26 % life, or one that is falling back, plays instead of the walk or run
    /// (`0x007DB5F0` job 2; FIG-JOB-T4 rule 10).
    Retreat,
    /// The walk group's carry movies (`kDrwAnimFront = "carryfront"`, Shoulder = "carryshoulder",
    /// Magic = "carrymagic"): the walk a worker plays while it carries a good home. Which of the
    /// four a good picks is [`carry_walk`] (`0x007D9EC0`).
    CarryFront,
    CarryShoulder,
    CarryMagic,
    /// The fisher's walk-home movie (`kGdJobFisherWalkHome`, `carryfishnet_full`) is a **job**
    /// movie of the human library, not a walk-group variant: a carried fish selects the walk
    /// group's `kDrwAnimFish` subtype (13), which no library registers, so the pick falls back to
    /// the walk group's default - the plain walk ([`ClipKind::candidates_for`], `0x008AEDD0`).
    CarryFish,
    /// The economy job `n`'s movie (`object_figure_init.lua`, "economy global job animations":
    /// `kGdJobBuilderBuild` -> `build`, `kGdJobWoodCutterCutTree` -> `cuttreeworker`, ...);
    /// see [`WORK_CLIPS`].
    Work(u16),
    /// One row of the figure's own library ([`crate::movie_library`]): a blow, a shot's half, the
    /// melee ability, a stoop or the standing with a load. The model says which
    /// ([`crate::FigureModel::blow_kind`] and its neighbours).
    Movie(crate::movie_library::MovieKey),
}

/// Every economy job of `object_figure_init.lua` and the **union** of the movie names its rows
/// register, in library order: `(job, names, looped)`. `looped` is the human worker's mode, the
/// job's default. A stretched movie plays once over the job's time (`kDrwPlayStretched`), a looped
/// one runs on the clock.
///
/// This list is only the fallback for a base we cannot place - a mod's library, a bare mesh stem,
/// an NPC or hero library (the data registers no economy row there). For the six worker libraries
/// [`WORK_MOVIES`] holds the exact rows: a library plays **its own** row and nothing else, and a
/// worker library with no row for a job plays its idle (RACE-01-40, the engine's lookup
/// `0x008AEDD0`: the job's subtype 0, then `kGdJobDefault` 0, the idle).
pub const WORK_CLIPS: [(u16, &[&str], bool); 22] = [
    // kGdJobCarpenterWork
    (
        5,
        &["work_sawmill", "work_stonemasonhut", "workstonemasonhut"],
        false,
    ),
    // kGdJobWoodCutterStoopToDropLog, kGdJobStoneMinerStoopToDropStone (kGdJobStoop:
    // `dropfront2`, the front carry's `dropfront1`, the shoulder's `dropshoulder1`)
    (10, &["dropshoulder1", "dropfront2", "dropfront1"], false),
    (30, &["dropfront2", "dropfront1", "dropshoulder1"], false),
    // kGdJobBuilderBuild
    (18, &["build"], false),
    // kGdJobWoodCutterCutTree
    (26, &["cuttreeworker", "cuttreeaxe"], false),
    // kGdJobStoneMinerCrushStone
    (35, &["cutstonepike", "cutstoneworker"], false),
    // kGdJobSmelterWork
    (48, &["work_smeltingworks", "worksmeltingworks"], false),
    // kGdJobShrineWorkerTakeMana
    (54, &["pickaria", "picklenya"], false),
    // kGdJobFoodWorkerWork
    (57, &["work_foodstore", "workfoodstore"], false),
    // kGdJobGathererWork
    (60, &["pickfruits"], false),
    // kGdJobPriestWork
    (
        63,
        &[
            "work_templeoflight",
            "work_ailantary",
            "work_shamanhut",
            "workonyxtower",
        ],
        false,
    ),
    // kGdJobFarmerSow, kGdJobFarmerHarvest, kGdJobFisherWork (looped)
    (85, &["seed"], true),
    // (the dark elf slave's harvest is `pickmushroom`)
    (90, &["harvest", "pickmushroom"], true),
    // kGdJobFisherWork: the human's `fish`, the orc's `work_smeltingworks` (RACE-01-40)
    (98, &["fish", "work_smeltingworks"], true),
    // kGdJobMinerWork
    (113, &["cutstonepike", "cutstoneworker"], false),
    // kGdJobSmithWork (looped: `smithhold`, `smithhammer`; the elves' `work_armory`, the
    // dwarves' and orcs' `work_forge`, the trolls' `work_clubmaker`)
    (
        120,
        &[
            "smithhold",
            "smithhammer",
            "work_armory",
            "work_forge",
            "work_clubmaker",
        ],
        true,
    ),
    // kGdJobHunterCutCorpse
    (122, &["eviscerate"], false),
    // kGdJobForesterPlant (RTS-01-29, `object_figure_init.lua`)
    (78, &["eviscerate"], false),
    // kGdJobCorpseCollectorCutCorpse (RTS-01-30, the same movie)
    (87, &["eviscerate"], false),
    // kGdJobHunterHitTarget, `kDrwPlayStretched`: each library registers its own ranged movie
    // (`attackcrossbow2`, `attackbow1`, `attackleftweapon2`, `attackbothmace1`)
    (
        128,
        &[
            "attackcrossbow2",
            "attackbow1",
            "attackleftweapon2",
            "attackbothmace1",
        ],
        false,
    ),
    // kGdJobCattleBreederFeed (RTS-01-27)
    // (the dwarf's swine farm, the orc's boar breeding, the dark elf slave's `workbreeder`)
    (
        135,
        &[
            "work_cattlebreeding",
            "work_swinefarm",
            "work_boarbreeding",
            "workbreeder",
        ],
        false,
    ),
    // kGdJobClubMakerWork (the orcs' mace carver; only the orc library registers it)
    (37, &["work_macecarver"], false),
];

/// One library's economy movie: the figure library, the job, the movie names in the engine's
/// variant order and the play mode (`object_figure_init.lua`, the economy rows of every
/// `CreateMovieLib`). RACE-01-39: the modes are per library - the elf's sawmill loops while the
/// human's sawmill, the dwarf's and orc's forge and the troll's club maker stretch over the
/// stroke - and a library that registers no row for a job plays its idle (RACE-01-40).
pub struct WorkMovie {
    pub library: &'static str,
    pub job: u16,
    pub names: &'static [&'static str],
    pub looped: bool,
}

/// Every economy-movie row of the six worker libraries (`object_figure_init.lua`: the "economy
/// global job animations" and "Economy local building animations" rows of each `CreateMovieLib`;
/// the dwarf rows share `DwarfAnims`, the dark elf slave's its own block with its compact names).
/// Row for row the data's, generated from the Lua and checked against it by
/// `tests/work_clips_race.rs`. Only these six libraries register one; every other library (a
/// hero, an NPC, an animal) has none and plays its idle for an economy job.
pub const WORK_MOVIES: [WorkMovie; 71] = [
    // figure_human
    WorkMovie {
        library: "figure_human",
        job: 5,
        names: &["work_sawmill"],
        looped: false,
    },
    WorkMovie {
        library: "figure_human",
        job: 18,
        names: &["build"],
        looped: false,
    },
    WorkMovie {
        library: "figure_human",
        job: 26,
        names: &["cuttreeworker"],
        looped: false,
    },
    WorkMovie {
        library: "figure_human",
        job: 35,
        names: &["cutstonepike"],
        looped: false,
    },
    WorkMovie {
        library: "figure_human",
        job: 48,
        names: &["work_smeltingworks"],
        looped: false,
    },
    WorkMovie {
        library: "figure_human",
        job: 54,
        names: &["pickaria"],
        looped: false,
    },
    WorkMovie {
        library: "figure_human",
        job: 57,
        names: &["work_foodstore"],
        looped: false,
    },
    WorkMovie {
        library: "figure_human",
        job: 63,
        names: &["work_templeoflight"],
        looped: false,
    },
    WorkMovie {
        library: "figure_human",
        job: 85,
        names: &["seed"],
        looped: true,
    },
    WorkMovie {
        library: "figure_human",
        job: 90,
        names: &["harvest"],
        looped: true,
    },
    WorkMovie {
        library: "figure_human",
        job: 98,
        names: &["fish"],
        looped: true,
    },
    WorkMovie {
        library: "figure_human",
        job: 113,
        names: &["cutstonepike"],
        looped: false,
    },
    WorkMovie {
        library: "figure_human",
        job: 120,
        names: &["smithhold", "smithhammer"],
        looped: true,
    },
    WorkMovie {
        library: "figure_human",
        job: 122,
        names: &["eviscerate"],
        looped: false,
    },
    WorkMovie {
        library: "figure_human",
        job: 128,
        names: &["attackcrossbow2"],
        looped: false,
    },
    WorkMovie {
        library: "figure_human",
        job: 135,
        names: &["work_cattlebreeding"],
        looped: false,
    },
    // figure_elf
    WorkMovie {
        library: "figure_elf",
        job: 5,
        names: &["work_sawmill"],
        looped: true,
    },
    WorkMovie {
        library: "figure_elf",
        job: 18,
        names: &["build"],
        looped: false,
    },
    WorkMovie {
        library: "figure_elf",
        job: 26,
        names: &["cuttreeaxe"],
        looped: false,
    },
    WorkMovie {
        library: "figure_elf",
        job: 35,
        names: &["cutstonepike"],
        looped: false,
    },
    WorkMovie {
        library: "figure_elf",
        job: 54,
        names: &["picklenya"],
        looped: false,
    },
    WorkMovie {
        library: "figure_elf",
        job: 57,
        names: &["work_foodstore"],
        looped: true,
    },
    WorkMovie {
        library: "figure_elf",
        job: 60,
        names: &["pickfruits"],
        looped: false,
    },
    WorkMovie {
        library: "figure_elf",
        job: 63,
        names: &["work_ailantary"],
        looped: true,
    },
    WorkMovie {
        library: "figure_elf",
        job: 78,
        names: &["eviscerate"],
        looped: false,
    },
    WorkMovie {
        library: "figure_elf",
        job: 113,
        names: &["cutstonepike"],
        looped: false,
    },
    WorkMovie {
        library: "figure_elf",
        job: 120,
        names: &["work_armory"],
        looped: true,
    },
    WorkMovie {
        library: "figure_elf",
        job: 122,
        names: &["eviscerate"],
        looped: false,
    },
    WorkMovie {
        library: "figure_elf",
        job: 128,
        names: &["attackbow1"],
        looped: false,
    },
    // figure_dwarf
    WorkMovie {
        library: "figure_dwarf",
        job: 5,
        names: &["work_stonemasonhut"],
        looped: false,
    },
    WorkMovie {
        library: "figure_dwarf",
        job: 18,
        names: &["build"],
        looped: false,
    },
    WorkMovie {
        library: "figure_dwarf",
        job: 35,
        names: &["cutstoneworker"],
        looped: false,
    },
    WorkMovie {
        library: "figure_dwarf",
        job: 48,
        names: &["work_smeltingworks"],
        looped: false,
    },
    WorkMovie {
        library: "figure_dwarf",
        job: 57,
        names: &["work_foodstore"],
        looped: false,
    },
    WorkMovie {
        library: "figure_dwarf",
        job: 113,
        names: &["cutstoneworker"],
        looped: false,
    },
    WorkMovie {
        library: "figure_dwarf",
        job: 120,
        names: &["work_forge"],
        looped: false,
    },
    WorkMovie {
        library: "figure_dwarf",
        job: 135,
        names: &["work_swinefarm"],
        looped: false,
    },
    // figure_orc
    WorkMovie {
        library: "figure_orc",
        job: 18,
        names: &["build"],
        looped: false,
    },
    WorkMovie {
        library: "figure_orc",
        job: 26,
        names: &["cuttreeworker"],
        looped: false,
    },
    WorkMovie {
        library: "figure_orc",
        job: 37,
        names: &["work_macecarver"],
        looped: false,
    },
    WorkMovie {
        library: "figure_orc",
        job: 48,
        names: &["work_smeltingworks"],
        looped: false,
    },
    WorkMovie {
        library: "figure_orc",
        job: 54,
        names: &["picklenya"],
        looped: false,
    },
    WorkMovie {
        library: "figure_orc",
        job: 57,
        names: &["work_foodstore"],
        looped: false,
    },
    WorkMovie {
        library: "figure_orc",
        job: 63,
        names: &["work_shamanhut"],
        looped: false,
    },
    WorkMovie {
        library: "figure_orc",
        job: 98,
        names: &["work_smeltingworks"],
        looped: true,
    },
    WorkMovie {
        library: "figure_orc",
        job: 113,
        names: &["cutstoneworker"],
        looped: false,
    },
    WorkMovie {
        library: "figure_orc",
        job: 120,
        names: &["work_forge"],
        looped: false,
    },
    WorkMovie {
        library: "figure_orc",
        job: 122,
        names: &["eviscerate"],
        looped: false,
    },
    WorkMovie {
        library: "figure_orc",
        job: 128,
        names: &["attackleftweapon2"],
        looped: false,
    },
    WorkMovie {
        library: "figure_orc",
        job: 135,
        names: &["work_boarbreeding"],
        looped: false,
    },
    // figure_troll
    WorkMovie {
        library: "figure_troll",
        job: 18,
        names: &["build"],
        looped: false,
    },
    WorkMovie {
        library: "figure_troll",
        job: 26,
        names: &["cuttreeworker"],
        looped: false,
    },
    WorkMovie {
        library: "figure_troll",
        job: 35,
        names: &["cutstonepike"],
        looped: false,
    },
    WorkMovie {
        library: "figure_troll",
        job: 57,
        names: &["work_foodstore"],
        looped: false,
    },
    WorkMovie {
        library: "figure_troll",
        job: 87,
        names: &["eviscerate"],
        looped: false,
    },
    WorkMovie {
        library: "figure_troll",
        job: 113,
        names: &["cutstonepike"],
        looped: false,
    },
    WorkMovie {
        library: "figure_troll",
        job: 120,
        names: &["work_clubmaker"],
        looped: false,
    },
    WorkMovie {
        library: "figure_troll",
        job: 122,
        names: &["eviscerate"],
        looped: false,
    },
    WorkMovie {
        library: "figure_troll",
        job: 128,
        names: &["attackbothmace1"],
        looped: false,
    },
    // figure_darkelf_worker
    WorkMovie {
        library: "figure_darkelf_worker",
        job: 5,
        names: &["workstonemasonhut"],
        looped: false,
    },
    WorkMovie {
        library: "figure_darkelf_worker",
        job: 18,
        names: &["build"],
        looped: false,
    },
    WorkMovie {
        library: "figure_darkelf_worker",
        job: 35,
        names: &["cutstonepike"],
        looped: false,
    },
    WorkMovie {
        library: "figure_darkelf_worker",
        job: 48,
        names: &["worksmeltingworks"],
        looped: false,
    },
    WorkMovie {
        library: "figure_darkelf_worker",
        job: 54,
        names: &["pickaria"],
        looped: false,
    },
    WorkMovie {
        library: "figure_darkelf_worker",
        job: 57,
        names: &["workfoodstore"],
        looped: false,
    },
    WorkMovie {
        library: "figure_darkelf_worker",
        job: 63,
        names: &["workonyxtower"],
        looped: false,
    },
    WorkMovie {
        library: "figure_darkelf_worker",
        job: 85,
        names: &["seed"],
        looped: true,
    },
    WorkMovie {
        library: "figure_darkelf_worker",
        job: 90,
        names: &["pickmushroom"],
        looped: true,
    },
    WorkMovie {
        library: "figure_darkelf_worker",
        job: 113,
        names: &["cutstonepike"],
        looped: false,
    },
    WorkMovie {
        library: "figure_darkelf_worker",
        job: 120,
        names: &["smithhold", "smithhammer"],
        looped: true,
    },
    WorkMovie {
        library: "figure_darkelf_worker",
        job: 135,
        names: &["workbreeder"],
        looped: false,
    },
];

/// The library's own name for a base: a recipe's animset may name several libraries with `+`.
fn library_stem(base: &str) -> &str {
    base.split('+').next().unwrap_or(base)
}

/// The economy-movie row a library registers for a job, if any.
pub fn work_movie(job: u16, library: &str) -> Option<&'static WorkMovie> {
    let stem = library_stem(library);
    WORK_MOVIES
        .iter()
        .find(|m| m.job == job && m.library == stem)
}

/// Whether `library` plays job `job`'s movie looped (`kDrwPlayLooped`) rather than stretched over
/// the stroke (`kDrwPlayStretched`). A job or library without a row falls back to the job's
/// default (the human library's mode), which is all a library the data does not name can mean.
pub fn work_looped(job: u16, library: &str) -> bool {
    work_movie(job, library).map_or_else(
        || work_clip(job).is_some_and(|(_, _, looped)| looped),
        |m| m.looped,
    )
}

/// The library whose rows are the job-level default in [`WORK_CLIPS`]: the human worker's. Every
/// job's fallback name list carries the human library's play mode, which the table test checks.
pub const DEFAULT_WORK_LIBRARY: &str = "figure_human";

/// Whether `library` is one of the six worker libraries of [`WORK_MOVIES`]: those play only their
/// own rows, every other library (a hero, an NPC, an animal, a mod's) the union fallback.
fn is_worker_library(library: &str) -> bool {
    WORK_MOVIES.iter().any(|m| m.library == library)
}

/// The movie names `base` registers for a Work job, from the library's own `CreateMovieLib` rows
/// (`object_figure_init.lua`, RACE-01-40). A worker library that registers no row for the job
/// yields **no name**: the engine's lookup (`0x008AEDD0`) tries the job's subtype 0, then the
/// job id 0 - `kGdJobDefault`, the idle - and never another library's file, so the model falls to
/// the idle (this is the orc fisher, job 98: its library registers `work_smeltingworks`, not the
/// human's `fish`). A base we cannot place (a hero, an NPC, a mod's library, a bare mesh stem)
/// keeps the job's union list, [`WORK_CLIPS`].
fn work_candidates(job: u16, base: &str) -> &'static [&'static str] {
    let stem = library_stem(base);
    if let Some(m) = work_movie(job, stem) {
        return m.names;
    }
    if is_worker_library(stem) {
        return &[];
    }
    WORK_CLIPS
        .iter()
        .find(|(j, _, _)| *j == job)
        .map_or(&[], |(_, names, _)| *names)
}

/// The movie entry of an economy job, library-free: the union row of [`WORK_CLIPS`].
fn work_clip(job: u16) -> Option<(u16, &'static [&'static str], bool)> {
    WORK_CLIPS.iter().copied().find(|(j, _, _)| *j == job)
}

impl ClipKind {
    pub const ALL: [ClipKind; 48] = [
        ClipKind::Work(5),
        ClipKind::Work(10),
        ClipKind::Work(30),
        ClipKind::Work(37),
        ClipKind::Work(18),
        ClipKind::Work(26),
        ClipKind::Work(35),
        ClipKind::Work(48),
        ClipKind::Work(54),
        ClipKind::Work(57),
        ClipKind::Work(60),
        ClipKind::Work(63),
        ClipKind::Work(85),
        ClipKind::Work(90),
        ClipKind::Work(98),
        ClipKind::Work(113),
        ClipKind::Work(120),
        ClipKind::Work(122),
        ClipKind::Work(78),
        ClipKind::Work(87),
        ClipKind::Work(135),
        ClipKind::Work(128),
        ClipKind::Idle,
        ClipKind::Walk,
        ClipKind::Run,
        ClipKind::War,
        ClipKind::Retreat,
        ClipKind::CarryFront,
        ClipKind::CarryShoulder,
        ClipKind::CarryMagic,
        ClipKind::CarryFish,
        ClipKind::Attack,
        ClipKind::Aim,
        ClipKind::Shoot,
        ClipKind::Cast,
        ClipKind::Resolve,
        ClipKind::ResolveSelf,
        ClipKind::Hit,
        ClipKind::Die,
        ClipKind::Special(1),
        ClipKind::Special(2),
        ClipKind::Special(3),
        ClipKind::Special(4),
        ClipKind::Special(5),
        ClipKind::Special(6),
        ClipKind::IdleWar,
        ClipKind::TalkIdle,
        ClipKind::Talk,
    ];

    /// Whether the figure's library answers the kind alone, so that no clip is looked up for it by
    /// name: the hurt, the cast and its two releases, which are one row each, and the blow and the
    /// two halves of a shot, whose row follows the hands ([`crate::FigureModel::blow_kind`]).
    pub fn by_library(self) -> bool {
        matches!(
            self,
            ClipKind::Hit
                | ClipKind::Cast
                | ClipKind::Resolve
                | ClipKind::ResolveSelf
                | ClipKind::Attack
                | ClipKind::Aim
                | ClipKind::Shoot
        )
    }

    /// Whether the clip loops (idle and the walk cycles) or plays once over the job: the
    /// **library-free** answer. An economy movie's mode is its library's (the elf's sawmill loops,
    /// the human's stretches; RACE-01-39), so a caller that knows the figure's library asks
    /// [`ClipKind::loops_for`]; here a Work clip answers the job's default (the human library's).
    pub fn loops(self) -> bool {
        match self {
            ClipKind::Work(job) => work_clip(job).is_some_and(|(_, _, looped)| looped),
            _ => matches!(
                self,
                ClipKind::Idle
                    | ClipKind::Walk
                    | ClipKind::Run
                    | ClipKind::War
                    | ClipKind::Retreat
                    | ClipKind::CarryFront
                    | ClipKind::CarryShoulder
                    | ClipKind::CarryMagic
                    | ClipKind::CarryFish
                    | ClipKind::Special(_)
                    | ClipKind::IdleWar
                    | ClipKind::TalkIdle
                    | ClipKind::Talk
            ),
        }
    }

    /// [`ClipKind::loops`] for the figure library `library` (`figure_elf`): whether a `Work` clip
    /// is one play stretched over the stroke or the library's own loop (`kDrwPlayStretched` /
    /// `kDrwPlayLooped` of its `CreateMovieLib` row; [`WORK_MOVIES`], RACE-01-39). Every other
    /// kind plays the same in every library.
    pub fn loops_for(self, library: &str) -> bool {
        match self {
            ClipKind::Work(job) => work_looped(job, library),
            _ => self.loops(),
        }
    }

    /// [`ClipKind::candidates`] for the library `base` (`figure_hero_male_...`): the hero
    /// libraries register their idle variants under the movies `idlespecial4..7`
    /// (`object_figure_init.lua`, `figure_hero_male` / `figure_hero_female`), every other
    /// library under `idlespecial<n>` (the human, elf, golem and zombie sets call the first one
    /// plain `idlespecial`, the lesser demon `idle_special<n>`).
    pub fn candidates_for(self, base: &str) -> &'static [&'static str] {
        match self {
            ClipKind::Special(n) if base.starts_with("figure_hero") => match n {
                1 => &["idlespecial4"],
                2 => &["idlespecial5"],
                3 => &["idlespecial6"],
                4 => &["idlespecial7"],
                _ => &[],
            },
            ClipKind::War => war_candidates(base),
            ClipKind::Walk
            | ClipKind::Run
            | ClipKind::Retreat
            | ClipKind::CarryFront
            | ClipKind::CarryShoulder
            | ClipKind::CarryMagic
            | ClipKind::CarryFish => {
                walk_group_candidates(base, self).unwrap_or_else(|| self.candidates())
            }
            ClipKind::Talk => talk_variants(base),
            ClipKind::TalkIdle if base == "figure_npc_gargoyle_normal" => &["talkidle"],
            ClipKind::Work(job) => work_candidates(job, base),
            ClipKind::Hit => match hit_variants(base) {
                [] => self.candidates(),
                list => list,
            },
            _ => self.candidates(),
        }
    }

    /// The movie's **variants** in the library `base` (`object_figure_init.lua`: a list given to
    /// one subtype, `kDrwAnimTalk = {"talkidle", "talk1", "talk2"}` or `kGdJobCriticalHit =
    /// {{"hit1", "hit2", "hit3"}}`, registers each name as its own variant of that subtype,
    /// `AddNewMovie(job, subtype, variant)` 0x008AEB10). The engine picks one at random each time
    /// the movie is selected ([`MovieSeed`], 0x008AEDD0). Empty for a movie with one variant; a
    /// flat job-level list (`{"cuttreeworker", "cuttreeaxe"}`) is subtypes, not variants.
    pub fn variants_for(self, base: &str) -> &'static [&'static str] {
        match self {
            ClipKind::Talk => talk_variants(base),
            ClipKind::Hit => hit_variants(base),
            // The smith's movie is a pair of clips in the human and dark-elf worker libraries
            // (`{{smithhold, smithhammer}}`, one movie of two variants): the row's whole list,
            // whose first shipped name is the clip and the rest its variants.
            ClipKind::Work(job) => work_movie(job, base).map_or(&[], |m| m.names),
            _ => &[],
        }
    }

    /// The animation-name suffixes to try, in order, after `<set>_`. The first that ships wins.
    pub fn candidates(self) -> &'static [&'static str] {
        match self {
            ClipKind::Idle => &["idle"],
            ClipKind::Walk => &["walk", "walk2"],
            ClipKind::Run => &["run", "walk"],
            // The war walk of a library that registers no `runwar`: the human, dark elf, hero
            // male, wraith, skeleton, bonecrusher, wolf, bear, the titans, the animals and the
            // swarm/siege rows all key `kDrwAnimWar` to their `run` (`object_figure_init.lua`);
            // `candidates_for` resolves the libraries that register `runwar` instead.
            ClipKind::War => &["run", "walk"],
            // `kDrwAnimRetreat = "retreat"` (the human library's walk group, walkcycle 1.4): a
            // wounded figure limps. A set without it falls back to the walk rather than the idle.
            ClipKind::Retreat => &["retreat", "walk", "walk2"],
            // The walk group's carry variants (`kDrwAnimShoulder` / `Front` / `Magic`). A set
            // without one falls back to the plain walk (the library lookup is non-strict).
            ClipKind::CarryFront => &["carryfront", "walk", "walk2"],
            ClipKind::CarryShoulder => &["carryshoulder", "walk", "walk2"],
            ClipKind::CarryMagic => &["carrymagic", "carryfront", "walk", "walk2"],
            // The fish carry has no row anywhere (`kDrwAnimFish` is registered by no library):
            // the walk group's default decides, i.e. the plain walk ([`walk_group_candidates`]).
            ClipKind::CarryFish => &["walk", "walk2"],
            // The generic strike: the engine's last fallback is the default Strike movie, whose
            // first variants are the plain sword and mace blows. Names are bare; the clip
            // loader tries `attack<name>` before `<name>` (the library's own rule).
            ClipKind::Attack => &[
                "rightswordempty1",
                "rightmaceempty1",
                "righthand1",
                "rightswordweapon1",
                "rightmaceweapon1",
                "righthand2",
                "lefthand1",
                "1",
                "",
            ],
            ClipKind::Aim => &[
                "attackbow_aim_01",
                "attackbow_aim_1",
                "attackbow_aim",
                "attackcrossbow_aim_1",
                "attackcrossbow_aim",
                "attackthrow_aim1",
                "attackhammer_aim",
            ],
            ClipKind::Shoot => &[
                "attackbow_shoot_01",
                "attackbow_shoot_1",
                "attackbow1",
                "attackcrossbow_shoot_1",
                "attackcrossbow_shoot",
                "attackthrow_shoot1",
                "attackhammer_throw",
            ],
            // `kGdJobCast` / `kGdJobCastResolve` of `object_figure_init.lua`: `cast` or
            // `castdamage` (the troll's `attackhammer_aim`), then `resolveenemy` / `resolveself`
            // (`resolve`, `resolvearea`, the troll's `attackhammer_throw`, the titan's `warcry`).
            ClipKind::Cast => &["castdamage", "cast", "attackhammer_aim"],
            ClipKind::Resolve => &[
                "resolveenemy",
                "resolve",
                "attackhammer_throw",
                "warcry",
                "resolveself",
            ],
            ClipKind::ResolveSelf => &[
                "resolveself",
                "resolvearea",
                "resolve",
                "resolveenemy",
                "attackhammer_throw",
                "warcry",
            ],
            // The critical-hit variants of the libraries: `hit1..` (most), `hit`, and the hero's
            // `hitweak1..` (`object_figure_init.lua`, `kGdJobCriticalHit`).
            ClipKind::Hit => &["hit1", "hit", "hitweak1", "hitweak", "hit2", "hitstrong1"],
            ClipKind::Die => &["die"],
            ClipKind::Special(1) => &["idlespecial1", "idlespecial", "idle_special1"],
            ClipKind::Special(2) => &["idlespecial2", "idle_special2"],
            ClipKind::Special(3) => &["idlespecial3"],
            ClipKind::Special(4) => &["idlespecial4"],
            ClipKind::Special(5) => &["idlespecial5"],
            ClipKind::Special(6) => &["idlespecial6"],
            ClipKind::Special(_) => &[],
            // The "nothing" group's war idle, talking idle and talking movies
            // (`object_figure_init.lua`, `kGdJobGroupNothing`): the libraries that register
            // nothing for one of them fall back to the plain idle.
            ClipKind::IdleWar => &["idlewar", "idlespecial", "idle"],
            // A dialog's listener stands in the plain idle: every library that names the
            // talking idle keys it to `idle` (`kDrwAnimTalkIdle = "idle"`), only the gargoyle to
            // its own `talkidle` ([`ClipKind::candidates_for`]). The `talkidle` clip is the
            // first **talk** variant, a speaker's movie whose weight shifts swing the hips
            // 15-20 cm (vis-fig-r50: the owner's legs rocking while a figure talks).
            ClipKind::TalkIdle => &["idle"],
            ClipKind::Talk => &[],
            ClipKind::Work(job) => work_clip(job).map_or(&[], |(_, names, _)| names),
            // The library's row names the files itself.
            ClipKind::Movie(_) => &[],
        }
    }

    /// The walk-cycle length in cells of the plain human library (`walkcycle`, used when a set
    /// has no row of its own). The retreat walk's cycle is 1.4 (`kDrwAnimRetreat`); the carry
    /// variants' too (`kDrwAnimShoulder` / `Front` / `Magic` / `Fish` = 1.4).
    pub fn cycle_cells(self) -> f32 {
        match self {
            ClipKind::Run | ClipKind::War => 2.7,
            ClipKind::Retreat
            | ClipKind::CarryFront
            | ClipKind::CarryShoulder
            | ClipKind::CarryMagic
            | ClipKind::CarryFish => 1.4,
            _ => 1.3,
        }
    }
}

/// The libraries whose walk group registers `kDrwAnimWar = "runwar"` instead of the plain run
/// (`object/object_figure_init.lua`, every `CreateMovieLib` block's `kGdJobGroupWalk`; the dwarf
/// rows share `DwarfAnims`, whose `base_name` is `figure_dwarf`).
const WAR_RUNWAR: [&str; 50] = [
    "figure_boss_demon",
    "figure_boss_giant_bronce",
    "figure_boss_rohan_on_saurian_undead",
    "figure_boss_soulforger",
    "figure_darkelf_siege",
    "figure_darkelf_worker",
    "figure_dwarf",
    "figure_dwarf_battlepriest",
    "figure_dwarf_demolisher",
    "figure_dwarf_elder",
    "figure_dwarf_siege",
    "figure_elf",
    "figure_elf_siege",
    "figure_hero_female",
    "figure_human_siege_mage",
    "figure_npc_basilisk",
    "figure_npc_beastman",
    "figure_npc_blade_minion",
    "figure_npc_blade_weaver",
    "figure_npc_demon_lesser",
    "figure_npc_elemental",
    "figure_npc_gargoyle_normal",
    "figure_npc_ghoul",
    "figure_npc_giant",
    "figure_npc_giantape",
    "figure_npc_giantbeetle",
    "figure_npc_giantspider",
    "figure_npc_goblin",
    "figure_npc_golem",
    "figure_npc_manticore",
    "figure_npc_mantis",
    "figure_npc_medusa",
    "figure_npc_minotaur",
    "figure_npc_mumie",
    "figure_npc_muscleman",
    "figure_npc_ogre",
    "figure_npc_reptileman",
    "figure_npc_saurian_undead",
    "figure_npc_scorpionblade",
    "figure_npc_screamer",
    "figure_npc_skerg",
    "figure_npc_smalldragon",
    "figure_npc_spectre_normal",
    "figure_npc_succubus_normal",
    "figure_npc_zombie",
    "figure_orc",
    "figure_orc_hornblower",
    "figure_orc_siege",
    "figure_troll",
    "figure_troll_siege",
];

/// The carry movies each library's walk group registers (`object_figure_init.lua`,
/// `kGdJobGroupWalk`: `kDrwAnimShoulder` / `Front` / `Magic`): `(library, variant, movie)`. The bow
/// elf reads the elf's table. Checked against the Lua over every library by
/// `tests/walk_group_movies.rs`.
const CARRY_REGISTERED: [(&str, &str, &str); 19] = [
    ("figure_darkelf_worker", "Front", "carryfront"),
    ("figure_darkelf_worker", "Magic", "carryfront"),
    ("figure_dwarf", "Front", "carryfront"),
    ("figure_dwarf_battlepriest", "Front", "carryfront"),
    ("figure_dwarf_elder", "Front", "carryfront"),
    ("figure_elf", "Shoulder", "carryshoulder"),
    ("figure_elf", "Front", "carrymagic"),
    ("figure_elf", "Magic", "carrymagic"),
    ("figure_elf_bow", "Shoulder", "carryshoulder"),
    ("figure_elf_bow", "Front", "carrymagic"),
    ("figure_elf_bow", "Magic", "carrymagic"),
    ("figure_human", "Shoulder", "carryshoulder"),
    ("figure_human", "Front", "carryfront"),
    ("figure_human", "Magic", "carryfront"),
    ("figure_orc", "Shoulder", "carryshoulder"),
    ("figure_orc", "Front", "carryfront"),
    ("figure_orc", "Magic", "carrymagic"),
    ("figure_troll", "Shoulder", "carryshoulder"),
    ("figure_troll", "Front", "carryfront"),
];

/// The libraries whose walk group registers `kDrwAnimRetreat = "retreat"`
/// (`object/object_figure_init.lua`, every `CreateMovieLib` block's `kGdJobGroupWalk`; the dwarf
/// rows share `DwarfAnims`, the bow elf and the dervish read the elf's table). The goblin
/// registers `"walk"` for it. Checked against the Lua over every library by
/// `tests/walk_group_movies.rs`.
const REGISTERS_RETREAT: [&str; 33] = [
    "figure_boss_bonecrusher",
    "figure_boss_demon",
    "figure_boss_giant_bronce",
    "figure_boss_soulforger",
    "figure_darkelf_worker",
    "figure_dwarf",
    "figure_dwarf_battlepriest",
    "figure_dwarf_demolisher",
    "figure_dwarf_elder",
    "figure_elf",
    "figure_elf_bow",
    "figure_human",
    "figure_npc_basilisk",
    "figure_npc_beastman",
    "figure_npc_demon_lesser",
    "figure_npc_dervish",
    "figure_npc_elemental",
    "figure_npc_gargoyle",
    "figure_npc_gargoyle_normal",
    "figure_npc_ghoul",
    "figure_npc_giant",
    "figure_npc_golem",
    "figure_npc_manticore",
    "figure_npc_medusa",
    "figure_npc_minotaur",
    "figure_npc_muscleman",
    "figure_npc_ogre",
    "figure_npc_skerg",
    "figure_npc_smalldragon",
    "figure_npc_spectre_normal",
    "figure_npc_succubus_normal",
    "figure_npc_zombie",
    "figure_troll",
];

/// Whether the library of `animset` (its key, or the `<key>_normal` its files carry) registers a
/// retreat movie of its own; a library that does not limps on its walk movie.
pub fn registers_retreat(animset: &str) -> bool {
    let key = animset.strip_suffix("_normal").unwrap_or(animset);
    REGISTERS_RETREAT
        .iter()
        .any(|n| *n == animset || n.strip_suffix("_normal").unwrap_or(n) == key)
}

/// The war walk's animation names for `base`: the library's own `runwar` where its walk group
/// registers one, the plain `run` otherwise. The orc drummer's group keys the war walk to
/// `walk_drum_faster` (`object_figure_init.lua`).
/// The walk-group movie a library registers when it is **not** the usual name
/// (`object/object_figure_init.lua`, the `kGdJobGroupWalk` table: `kDrwAnimDefault`, `Run`,
/// `Retreat`, `Shoulder`, `Front`, `Magic`). The engine plays the name the row holds, not any
/// movie that happens to share the variant's usual name. The goblin is the case that bites
/// (r63, item 16): `kDrwAnimRetreat = "walk"` - its limp is its walk at the retreat row's 0.7
/// cycle - while the library also ships a `retreat` movie, the second critical-hit variant
/// (`kGdJobCriticalHit = {{"hitweak1", "retreat"}}"), so the usual order played the scream
/// clip for a hurt goblin on the move. A library not named here keeps the ordinary candidates.
fn walk_group_candidates(base: &str, kind: ClipKind) -> Option<&'static [&'static str]> {
    use ClipKind::*;
    // The wounded walk: a library plays the retreat movie only when its walk group registers one;
    // every other library (the orcs, the dark elf, both hero bodies, the skeleton, the wraith,
    // the goblin, ...) has no retreat movie and plays its own walk, whether or not a file named
    // `<lib>_retreat.bob` happens to ship (it is a critical-hit or scream clip there).
    if kind == Retreat && !REGISTERS_RETREAT.contains(&base) {
        return walk_group_candidates(base, Walk).or(Some(Walk.candidates()));
    }
    // The carry walks (kDrwAnimShoulder / Front / Magic): the movie the walk group registers
    // for the variant, else the library's walk movie - the same rule as the limp. 16 rows register
    // one (CARRY_REGISTERED); every other library carries on its walk.
    //
    // The fish carry is the fourth modifier (`kDrwAnimFish`, 13) and **no** `CreateMovieLib`
    // registers a row for subtype 13 (`kDrwAnimFish` appears in no Lua source). The engine's movie
    // lookup takes the subtype, then the walk group's default (`0x008AEDD0`: the exact key, then
    // job + subtype 0), so a carried fish plays the walk group's `kDrwAnimDefault` - the plain walk
    // - in every library, the human's included. The human's `carryfishnet_full` is the fisher's
    // *job* movie (`kGdJobFisherWalkHome`, job 99), not a walk-group variant, and job 99's draw
    // job is the walk (`0x007E3DE0`), so it is never selected here.
    let carry = match kind {
        CarryShoulder => Some("Shoulder"),
        CarryFront => Some("Front"),
        CarryMagic => Some("Magic"),
        // The walk group's default, before the library's fallbacks: the same answer as `Walk`.
        CarryFish => return walk_group_candidates(base, Walk).or_else(|| Some(Walk.candidates())),
        _ => None,
    };
    if let Some(variant) = carry {
        let registered = CARRY_REGISTERED
            .iter()
            .find(|(b, v, _)| *b == base && *v == variant)
            .map(|(_, _, name)| *name);
        return Some(match registered {
            Some("carryshoulder") => &["carryshoulder", "walk", "walk2"],
            Some("carryfront") => &["carryfront", "walk", "walk2"],
            Some(_) => &["carrymagic", "walk", "walk2"],
            None => return walk_group_candidates(base, Walk).or(Some(Walk.candidates())),
        });
    }
    Some(match (base, kind) {
        // The skeleton and Aryn's small rig register `walk2` as their walk.
        ("figure_npc_skeleton" | "figure_npc_aryn_small", Walk) => &["walk2", "walk"],
        // The giant's run is its walk.
        ("figure_npc_giant", Run) => &["walk", "walk2"],
        _ => return None,
    })
}

fn war_candidates(base: &str) -> &'static [&'static str] {
    if base == "figure_orc_drummer" {
        &["walk_drum_faster", "run", "walk"]
    } else if WAR_RUNWAR.contains(&base) {
        &["runwar", "run", "walk"]
    } else {
        &["run", "walk"]
    }
}

/// The talking movie's variants in the library whose files are `base_*`
/// (`kGdJobGroupNothing.kDrwAnimTalk`, `object_figure_init.lua`). A library without the row
/// (the gargoyle, Belial, every animal) has none: the lookup falls back to the "nothing"
/// group's default, the plain idle. The dwarf rows share `DwarfAnims` (`figure_dwarf`); the
/// dervish's library reads the elf's files.
fn talk_variants(base: &str) -> &'static [&'static str] {
    match base {
        "figure_hero_male" => &["talk3", "talk5", "talk6", "talk7", "talk8"],
        "figure_hero_female" => &[
            "talkidle", "talk1", "talk2", "talk3", "talk5", "talk6", "talk7", "talk8",
        ],
        "figure_boss_dryade" => &["talkidle", "talk1", "talk2", "talk3"],
        "figure_npc_giant" => &["idlespecial2", "idlespecial3"],
        "figure_npc_screamer" => &["talk"],
        "figure_boss_fial_darg" => &["talkidle"],
        "figure_human"
        | "figure_elf"
        | "figure_dwarf"
        | "figure_orc"
        | "figure_darkelf"
        | "figure_npc_muscleman" => &["talkidle", "talk1", "talk2"],
        _ => &[],
    }
}

/// The critical-hit movie's variants in the library `base` (`kGdJobCriticalHit = {{...}}`, the
/// nested lists of `object_figure_init.lua`; a flat list there is subtypes and plays its first
/// name). Empty: the generic [`ClipKind::candidates`] list.
fn hit_variants(base: &str) -> &'static [&'static str] {
    HIT_VARIANTS
        .iter()
        .find(|(b, _)| *b == base)
        .map_or(&[], |(_, names)| *names)
}

/// The libraries whose critical hit is a variant list (`object_figure_init.lua`,
/// `kGdJobCriticalHit = {{...}}`), by their files' base name. The dervish's library also reads
/// `figure_elf`; the elf library's own row is the one listed.
const HIT_VARIANTS: &[(&str, &[&str])] = &[
    ("figure_human", &["hit", "hit2", "hit3", "hit4", "hit5"]),
    ("figure_elf", &["hit1", "hit2", "hit3", "hit4", "hit5"]),
    (
        "figure_dwarf",
        &["hitweak1", "hitweak2", "hitweak3", "hitweak4", "hitweak5"],
    ),
    ("figure_orc", &["hit", "hit2", "hit3", "hit4", "hit5"]),
    (
        "figure_orc_drummer",
        &["hit1", "hit2", "hit3", "hit4", "hit5"],
    ),
    (
        "figure_orc_hornblower",
        &["hit1", "hit2", "hit3", "hit4", "hit5"],
    ),
    (
        "figure_troll",
        &["hitweak1", "hitweak2", "hitweak3", "hitweak4", "hitweak5"],
    ),
    (
        "figure_hero_female",
        &["hitweak1", "hitweak2", "hitweak3", "hitweak4", "hitweak5"],
    ),
    (
        "figure_hero_male",
        &["hitweak1", "hitweak2", "hitweak3", "hitweak4", "hitweak5"],
    ),
    ("figure_npc_goblin", &["hitweak1", "retreat"]),
    ("figure_npc_ghoul", &["hit", "hitstrong1", "hitweak1"]),
    ("figure_npc_succubus_normal", &["hit1", "hit2", "hit3"]),
    ("figure_boss_dragon", &["hitweak1", "hitweak2"]),
    ("figure_boss_demon", &["hit1", "hit2", "hit3"]),
    ("figure_titan_orc", &["hit1", "hit2", "hit3"]),
    ("figure_titan_troll", &["hit1", "hit2", "hit3"]),
    ("figure_titan_elf", &["hit1", "hit2", "hit3"]),
    ("figure_titan_darkelf", &["hit1", "hit2", "hit3"]),
    ("figure_titan_human", &["hit1", "hit2", "hit3"]),
    ("figure_titan_dwarf", &["hit1", "hit2", "hit3"]),
    ("figure_npc_gladiator", &["hit1", "hit2", "hit3"]),
    ("figure_npc_sabretooth", &["hit1", "hit2", "hit3"]),
    ("figure_npc_kithar", &["hit1", "hit2", "hit3"]),
    ("figure_npc_toad", &["hit1", "hit2", "hit3"]),
    ("figure_npc_treewraith", &["hit1", "hit2", "hit3"]),
    ("figure_npc_werewolf", &["hit1", "hit2", "hit3"]),
    ("figure_npc_zhuul", &["hit1", "hit2", "hit3"]),
    ("figure_boss_fial_darg", &["hit1", "hit2", "hit3"]),
    ("figure_npc_headtoucher", &["hit1", "hit2", "hit3"]),
    ("figure_npc_aryn_small", &["hit01", "hit02", "hit03"]),
    ("figure_boss_aryn", &["hit1", "hit2", "hit3"]),
    ("figure_human_siege_mage", &["hit1", "hit2", "hit3"]),
    ("figure_elf_siege", &["hit1", "hit2", "hit3"]),
    ("figure_dwarf_siege", &["hit1", "hit2", "hit3"]),
    ("figure_orc_siege", &["hit1", "hit2", "hit3"]),
    ("figure_darkelf_siege", &["hit1", "hit2", "hit3"]),
    ("figure_troll_siege", &["hit1", "hit2", "hit3"]),
    ("figure_human_swarm_dog", &["hit1", "hit2", "hit3"]),
    ("figure_troll_swarm_vulture", &["hit1", "hit2", "hit3"]),
    ("figure_orc_swarm_wildboar", &["hit1", "hit2", "hit3"]),
    ("figure_dwarf_swarm_ram", &["hit1", "hit2", "hit3"]),
    ("figure_elf_swarm_pixie", &["hit1", "hit2", "hit3"]),
    ("figure_darkelf_swarm_bat", &["hit1", "hit2", "hit3"]),
    (
        "figure_npc_muscleman",
        &["hit", "hit2", "hit3", "hit4", "hit5"],
    ),
    ("figure_npc_mumie", &["hit1", "hit2", "hit3"]),
    ("figure_boss_belial", &["hit1", "hit2", "hit3"]),
];

/// One movie library's variant stream (0x008AEDD0): the library keeps a 15-bit seed (`+0xC`,
/// 0 from its constructor 0x008AE8B0) and every pick steps it
/// `seed = ((seed * 0xC1C64E6D + 12345678) >> 16) & 0x7FFF` and takes `seed % count`. The stream
/// is the library's, shared by every figure that draws from it, and is the drawing's own: the
/// sim's RNG never sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MovieSeed(u32);

impl MovieSeed {
    /// The next variant of a movie with `count` variants (0 for one or none).
    pub fn pick(&mut self, count: usize) -> usize {
        self.0 = (self.0.wrapping_mul(0xC1C6_4E6D).wrapping_add(12_345_678) >> 16) & 0x7FFF;
        if count == 0 {
            0
        } else {
            self.0 as usize % count
        }
    }
}

/// Every library's [`MovieSeed`], by the library's name (the drawing side's state; one per game).
#[derive(Clone, Debug, Default)]
pub struct MovieSeeds(std::collections::BTreeMap<String, MovieSeed>);

impl MovieSeeds {
    /// The next variant of a movie of `library` with `count` variants.
    pub fn pick(&mut self, library: &str, count: usize) -> usize {
        if let Some(seed) = self.0.get_mut(library) {
            return seed.pick(count);
        }
        let mut seed = MovieSeed::default();
        let v = seed.pick(count);
        self.0.insert(library.to_string(), seed);
        v
    }
}

/// When a figure's movie is selected anew and so draws a new variant (`UpdateAnims` 0x007DBE10
/// from 0x007DC050): the draw job changed (here: the clip kind), a job that is not looped began
/// again (its start tick moved), or a looped movie of the "nothing" group has played to its end
/// (the IS_TALKING bit flipping is a kind change: Talk against TalkIdle or the idle).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MovieChoice {
    current: Option<(ClipKind, u8)>,
    /// The second the variant was selected (a looped movie plays it from there).
    since: f32,
    /// The job's start tick when it was selected.
    job_start: i64,
}

impl MovieChoice {
    /// The movie and variant last selected.
    pub fn current(&self) -> Option<(ClipKind, u8)> {
        self.current
    }

    /// The variant to draw for `kind` (`count` variants, `length_of(v)` each one's seconds) at
    /// `seconds`, in a job that began at `job_start`, drawing new ones from `pick`. `looped` is
    /// whether the figure's library plays this movie looped (`the work movie's row, or
    /// [`ClipKind::loops`]`). Returns the variant and, for a looped movie, the time into it.
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        kind: ClipKind,
        count: usize,
        seconds: f32,
        job_start: i64,
        looped: bool,
        length_of: impl Fn(u8) -> f32,
        pick: impl FnOnce(usize) -> usize,
    ) -> (u8, f32) {
        let renew = match self.current {
            Some((k, v)) if k == kind => {
                if looped {
                    let length = length_of(v);
                    length > 1e-6 && seconds - self.since >= length
                } else {
                    job_start != self.job_start
                }
            }
            _ => true,
        };
        if renew {
            let v = if count > 1 {
                u8::try_from(pick(count)).unwrap_or(0)
            } else {
                0
            };
            self.current = Some((kind, v));
            self.since = seconds;
            self.job_start = job_start;
        }
        let v = self.current.map_or(0, |(_, v)| v);
        (v, (seconds - self.since).max(0.0))
    }
}

// The walk-cycle table (walk_cycle) lives in crate::walk_cycles: the walkcycle of
// every CreateMovieLib row in object/object_figure_init.lua.
pub use crate::walk_cycles::walk_cycle;

/// Which walk movie a carried good picks (`0x007D9EC0`, FIG-JOB-T4 / RENDER-01-20):
///
/// * nothing (0) -> no carry movie, the plain walk;
/// * log (3, `kGdGoodLog`) -> `kDrwAnimShoulder`, the walk group's `carryshoulder`;
/// * fish (11, `kGdGoodFish`) -> `kDrwAnimFish` (13), which **no** library registers: the pick
///   falls back to the walk group's default, the plain walk;
/// * aria (18, `kGdGoodManaElixir`) and lenya (19, `kGdGoodManaHerb`) -> `kDrwAnimMagic`
///   (`carrymagic`, falling back to `carryfront` in libraries without it);
/// * every other good -> `kDrwAnimFront`, `carryfront`.
///
/// The engine's walk branch reads this after the retreat and low-life checks (`0x007DB5F0`
/// job 2): a wounded carrier limps rather than carries.
pub fn carry_walk(good: u8) -> Option<ClipKind> {
    match good {
        0 => None,
        3 => Some(ClipKind::CarryShoulder),
        11 => Some(ClipKind::CarryFish),
        18 | 19 => Some(ClipKind::CarryMagic),
        _ => Some(ClipKind::CarryFront),
    }
}

/// The walk-group clip a figure in a walk job draws, before the model resolves the library's
/// candidate (`0x007DB5F0`'s job 2 branch): the job's walk, run or war variant, then the low-life
/// [`ClipKind::Retreat`] and the carry movie — the same order `pose_updates` applies. `None` when
/// the figure is not drawn walking (a wait, a frozen or rooted walker, any other job). The
/// drawing clock needs the kind's own cycle (FIG-JOB-T8), so the caller asks for this kind even
/// though the pose pass resolves the library's candidate separately.
pub fn walking_clip(figure: &sf_game::Figure, rooted: bool) -> Option<ClipKind> {
    if crate::figure_motion::Stance::of(figure.job.id.0, figure.flags, rooted)
        != crate::figure_motion::Stance::Walk
    {
        return None;
    }
    let mut kind = clip_for_job(figure.job.id.0, figure.job.flags);
    kind = low_life_walk(
        kind,
        figure.stats.life().percent_left(),
        figure.has_flag(sf_game::figure::figure_flags::RETREATING),
    );
    if kind == ClipKind::Walk {
        if let Some(carry) = carry_walk(figure.good) {
            kind = carry;
        }
    }
    Some(kind)
}

/// What a figure holds, as far as its attack animation goes (FIG-JOB-T4).
///
/// `weapon` is the weapon-type id (chunk 2063 / 2015 `WeaponType`, the `kind` of the figure's
/// melee block, which the engine passes straight on as the movie sub-type), `ranged` that of the
/// ranged block, and `shield` whether the item in the left-hand slot is a shield (item sub-category
/// 9).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Grip {
    pub weapon: u16,
    pub ranged: u16,
    pub shield: bool,
}

/// Weapon types 16 and 17: bow and crossbow.
pub(crate) const BOW: u16 = 16;
pub(crate) const CROSSBOW: u16 = 17;

impl Grip {
    /// The attack clip names to try, best first, as bare names (`attack<name>` before `<name>`,
    /// `<set>_<name>.bob`). They are the variants of the movie the engine's pick lands on
    /// (0x007DB5F0, FIG-JOB-T4); the first of each list stands for the engine's random variant.
    /// Clips a set does not ship fall through to the next entry and finally to
    /// [`ClipKind::Attack`]'s generic list.
    pub fn attack_names(self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        let mut put = |names: &[&'static str]| out.extend_from_slice(names);
        match self.weapon {
            // Fists (weapon type 2) and a mouth (19): the Punch movie.
            2 | 19 => put(&["righthand1", "righthand2", "lefthand1"]),
            // Weapon type 3, the dagger class: the Stab movie.
            3 => put(&["rightdagger1", "rightdagger2"]),
            // One-handed sword: Strike, the shield variants when a shield is worn.
            4 if self.shield => put(&["rightswordshield1", "rightswordshield2"]),
            4 => put(&["rightswordempty1", "rightswordweapon1", "rightswordempty2"]),
            // Axe, maces, hammer, claw: the mace blows.
            5..=7 | 18 if self.shield => put(&["rightmaceshield1", "rightmaceshield2"]),
            5..=7 | 18 => put(&["rightmaceempty1", "rightmaceweapon1", "rightmaceempty2"]),
            // The one-handed staff has its own movie in some libraries.
            8 => put(&["rightstaff1", "bothstaff1", "bothstaff2"]),
            // Two-handed staff, spear, halberd: the Staff movie.
            13..=15 => put(&["bothstaff1", "bothstaff2"]),
            // Two-handed sword: the Both movie, swords first.
            9 => put(&["bothsword1", "bothmace1", "bothsword2", "bothmace2"]),
            // Two-handed axe, mace, hammer.
            10..=12 => put(&["bothmace1", "bothsword1", "bothmace2", "bothsword2"]),
            _ => {}
        }
        out
    }

    /// The clip names of a shot's two halves (jobs 71 and 74), full names, best first: the
    /// weapon's own, then [`ClipKind::Aim`] / [`ClipKind::Shoot`]'s generic list.
    pub fn shot_names(self, aim: bool) -> Vec<&'static str> {
        match (self.ranged, aim) {
            (CROSSBOW, true) => vec!["attackcrossbow_aim_1", "attackcrossbow_aim"],
            (CROSSBOW, false) => vec![
                "attackcrossbow_shoot_1",
                "attackcrossbow_shoot",
                "attackcrossbow2",
            ],
            (BOW, true) => vec!["attackbow_aim_01", "attackbow_aim_1", "attackbow_aim"],
            (BOW, false) => vec!["attackbow_shoot_01", "attackbow_shoot_1", "attackbow1"],
            _ => Vec::new(),
        }
    }
}

/// The jobs whose figure moves a cell per step along a path: the rows of FIG-JOB's job table that
/// use the walk-step handler (0x007693A0, FIG-JOB-07). They play the walk clip (or the run clip
/// when the job's run flag is set), with the walk cycle advancing by distance.
pub const WALK_JOBS: [u16; 47] = [
    2, 6, 8, 9, 13, 15, 16, 17, 22, 24, 27, 29, 33, 36, 38, 39, 45, 49, 53, 55, 58, 61, 66, 72, 73,
    77, 79, 80, 84, 86, 88, 89, 91, 93, 96, 99, 100, 102, 107, 110, 125, 127, 129, 132, 133, 139,
    141,
];

/// The clip a figure plays in the job `job` with job flags `flags`.
pub fn clip_for_job(job: u16, flags: u16) -> ClipKind {
    match job {
        // 39 (hunt target) is the war walk: FIG-JOB-05 sets WAR + run on it, and the engine's
        // walk branch reads the war flag before the run (`0x007DB5F0`).
        39 => ClipKind::War,
        _ if WALK_JOBS.contains(&job) => {
            if flags & WAR_MODE != 0 {
                ClipKind::War
            } else if flags & RUN_MODE != 0 {
                ClipKind::Run
            } else {
                ClipKind::Walk
            }
        }
        // The door dwell (68) and its variant (69) are drawn with **draw job 2, the walk**
        // (`0x007DAB80`: `sVar1` 0x44 / 0x45 -> 2 after the walk-job test failed), with that
        // draw job's own war / run variants (the door entry turns the run flag off, FIG-JOB-05).
        // The figure walks the building's work bones over the job's time (0x007DC850,
        // `work_pose::WorkPlace::Path`).
        68 | 69 => {
            if flags & WAR_MODE != 0 {
                ClipKind::War
            } else if flags & RUN_MODE != 0 {
                ClipKind::Run
            } else {
                ClipKind::Walk
            }
        }
        40 => ClipKind::Attack,
        71 => ClipKind::Aim,
        74 => ClipKind::Shoot,
        // The cast chain (SPELL-01-05): the libraries register a movie for job 43 (`kGdJobCast`)
        // and job 138 (`kGdJobCastResolve`) only. The draw job of job 7 (CastPreResolve) is
        // 138 (`0x007DAB80`: `case 7: 0x8a`), so the one resolve movie plays across the whole
        // resolve phase; job 103 (PreCast) has no entry and falls back to the library's
        // `kGdJobDefault` (idle) for its one tick.
        43 => ClipKind::Cast,
        7 | 138 => ClipKind::Resolve,
        111 => ClipKind::Hit,
        // Die, and the feign-death/corpse jobs the engine draws with the die movie: a feigning
        // or rotting figure shows the death clip (`0x007DAB80`: 0x73, 0x7C, 0x89 -> 0x29).
        41 | 115 | 124 | 137 => ClipKind::Die,
        _ if work_clip(job).is_some() => ClipKind::Work(job),
        // The miner's and the hunter's stoop at home have no job of their own in the table
        // above; 114 (MinerStoopToDropGood) stoops like the others.
        114 => ClipKind::Work(30),
        _ => ClipKind::Idle,
    }
}

/// The engine's low-life walk (`0x007DB5F0`, the draw job 2 = walk): a walking figure whose life
/// left is below 26 % (`GetCurrentPercentLeft` `0x006FDDB0`, tested `< 0x1A`), or one falling
/// back (figure flag RETREAT 0x2000), plays the walk group's `kDrwAnimRetreat` movie; the war and
/// run variants play only while the life left is above 25 % (`0x19 < percent`). A non-walking
/// clip is unchanged.
pub fn low_life_walk(kind: ClipKind, life_percent_left: i32, retreating: bool) -> ClipKind {
    if matches!(kind, ClipKind::Walk | ClipKind::Run | ClipKind::War)
        && (retreating || life_percent_left < 26)
    {
        ClipKind::Retreat
    } else {
        kind
    }
}

/// [`clip_for_job`] for a figure whose order targets itself: job 138 plays the entry's second
/// movie (`resolveself`; `{"resolveenemy", "resolveself"}` in `object_figure_init.lua`). Draft:
/// the engine's choice between the two movies is read from the table's order only.
pub fn clip_for_cast(job: u16, flags: u16, at_self: bool) -> ClipKind {
    match clip_for_job(job, flags) {
        ClipKind::Resolve if at_self => ClipKind::ResolveSelf,
        kind => kind,
    }
}

/// The idle variant a figure in the "nothing" job stands in (FIG-JOB-T4 rule 6): the engine's
/// movie pick (0x007DB5F0) draws a modifier `4..=9` from a hash of the figure's id and the
/// global step the pick runs at, which names `kDrwAnimSpecial1..6`, and the library plays that
/// movie looped, or the plain idle when it has none. The hash is the engine's
/// `(0x00BC614E + (id + step) * 0xC1C64E6D) >> 16 & 0x7FFF` (resolved r44 kb2-figjob: the
/// draw object's seed at +0x18C, the step the draw object last saw, is hashed as `id + step`,
/// `0x007D8B00`). The pick runs when the engine applies a movie; while the job and its flags
/// stand, the applied movie is kept until its length has run out (`0x007DC050`,
/// [`IdlePick::holds`]), and the pick then runs again at the step of that moment.
pub fn idle_variant(slot: u16, step: u32) -> ClipKind {
    let hash =
        0x00BC_614Eu32.wrapping_add(u32::from(slot).wrapping_add(step).wrapping_mul(0xC1C6_4E6D));
    let pick = ((hash >> 16) & 0x7FFF) % 6;
    ClipKind::Special(pick as u8 + 1)
}

/// The movie a figure in the engine's "nothing" job (1) draws, in the engine's own order
/// (`0x007DB5F0`, FIG-JOB-T4 rule 6): the talking movie while it speaks (IS_TALKING), the
/// talking idle while a dialog is open on it (CUR_ACTIVE_DIALOG), the war idle while its job's
/// WAR flag is set, else the per-figure `Special1..6` from [`idle_variant`]. Every job in the
/// engine's idle list (`0x006E3940`; job 1, 42 and the rest) is drawn as draw job 1
/// (`0x007DAB80`), so the original reads these flags for all of them; our caller applies this to
/// every figure whose job is in the idle class (`sf_game::job::is_idle_class`).
pub fn nothing_clip(job_flags: u16, figure_flags: u32, slot: u16, step: u32) -> ClipKind {
    if figure_flags & sf_game::figure::figure_flags::IS_TALKING != 0 {
        ClipKind::Talk
    } else if figure_flags & sf_game::figure::figure_flags::CUR_ACTIVE_DIALOG != 0 {
        ClipKind::TalkIdle
    } else if job_flags & WAR_MODE != 0 {
        ClipKind::IdleWar
    } else {
        idle_variant(slot, step)
    }
}

/// The idle movie a figure stands in, chosen by [`nothing_clip`] at a step, with the state it
/// was chosen in and the length of the movie the library resolved (`0x007DC050`,
/// FIG-JOB-T4 rule 6).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IdlePick {
    /// The sim job the pick was made for.
    pub job: sf_game::JobId,
    /// The job's flags then (war, run, the battle check...).
    pub job_flags: u16,
    /// The figure's flags then (IS_TALKING, CUR_ACTIVE_DIALOG...).
    pub flags: u32,
    /// The clip the pick named, before the library resolves it.
    pub kind: ClipKind,
    /// The pose clock (`seconds`) at which the engine applied the movie.
    pub since: f32,
    /// The applied movie's length in seconds; 0 until the first pose resolved it.
    pub length: f32,
}

impl IdlePick {
    /// Whether the picked movie still stands at `seconds` for a figure whose job, job flags and
    /// figure flags are these. `0x007DC050` for a job in the idle list (`0x006E3940`) with a
    /// movie applied: it returns while the IS_TALKING bit is unchanged and
    /// `now - max(start, end) <= 0x0086AEF0()` (the applied movie's length); once the movie has
    /// run out it stamps start and end again and runs `0x007DBE10` -> `0x007DB5F0`, which hashes
    /// the step of that moment. A job, job-flag or figure-flag change re-picks too, and a movie
    /// of no length never runs out.
    pub fn holds(&self, job: sf_game::JobId, job_flags: u16, flags: u32, seconds: f32) -> bool {
        (self.job, self.job_flags, self.flags) == (job, job_flags, flags)
            && !(self.length > 0.0 && seconds - self.since > self.length)
    }
}

/// The idle voice a library's special idle carries (`object_figure_init.lua`, the `sound =` of
/// the `kGdJobGroupNothing` specials): the registration attaches it to the movie
/// (`pMovie:AddSound`, `object_figure_init.lua` lines 171-180), so it plays while the clip
/// plays and a looped movie's sound range repeats (`SetRangeAndModes`, the registration's
/// `length or 0.5`). The shipped attachments are the blade figures' `idle_npc_*` voices —
/// every other idle special carries none. Ours fires the cue once per loop of the clip (an
/// `idlespecial` runs seconds; the stems are 1-4 s utterances), not on the engine's
/// half-second sound range: draft, the range's exact replay rule is not decoded.
pub fn idle_special_sound(base: &str, special: u8) -> Option<&'static str> {
    let stem = base.split('+').next().unwrap_or(base);
    match (stem, special) {
        ("figure_npc_blade_weaver", 1) => Some("idle_npc_bladeweaver"),
        ("figure_npc_blade_minion", 2) => Some("idle_npc_blademinion"),
        ("figure_npc_blade_principal", 1) => Some("idle_npc_blademinion"),
        _ => None,
    }
}

/// The voice a looped job clip carries: the cue and the length of the sound range the movie
/// repeats it over, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JobLoopSound {
    /// The `DrwSound` name (`battle_orcdrummer`, `battle_orcblower`).
    pub cue: &'static str,
    /// The `length` of the registration's sound range: the cue restarts every `period` seconds
    /// while the clip loops.
    pub period: f32,
}

/// The sound the **melee-ability job (81)** carries for a figure library. Only the orc drummer
/// and the orc hornblower have one: their `kGdJobMeleeAbility` movie loops `idlespecial1` /
/// `idleblow` with `sound = {name = "battle_orcdrummer", offset = 0, length = 5.160}` /
/// `{"battle_orcblower", 0, 5}` (`object_figure_init.lua` lines 803-806 and 844-847). This is
/// the hook the sim's job 81 calls (sim-r59): start the cue when the job starts, restart it
/// every [`JobLoopSound::period`], stop it when the job ends.
///
/// The three `idle_npc_*` stems that no library attaches (`idle_npc_orcdrummer`,
/// `idle_npc_orcblower`, `idle_npc_manticore`) are never played by the engine's data: the
/// registration's `sound =` appears only on the blade weaver/minion/principal specials
/// ([`idle_special_sound`]); the manticore's `idlespecial1` and the two orcs' idles carry none.
pub fn job_loop_sound(base: &str) -> Option<JobLoopSound> {
    let stem = base.split('+').next().unwrap_or(base);
    match stem {
        "figure_orc_drummer" => Some(JobLoopSound {
            cue: "battle_orcdrummer",
            period: 5.16,
        }),
        "figure_orc_hornblower" => Some(JobLoopSound {
            cue: "battle_orcblower",
            period: 5.0,
        }),
        _ => None,
    }
}

/// The shipped `sound =` rows of the **ranged release** movie (`kGdJobHitTargetRange2`, job 74) -
/// `object_figure_init.lua` line 176's `pMovie:AddSound(DrwSoundId[sound.name], …)` - as
/// `(library, cue)`. Only the two hero libraries name one: `figure_hero_female` (release
/// `attackbow_shoot_01`, `sound = "battle_fire_arrow"`, lines 1259-1266) and `figure_hero_male`
/// (lines 1370-1377). Every other library's ranged rows carry no `sound` row at all - the human,
/// elf, dwarf and orc archers shoot in silence and no war cry plays on a shot
/// (SOUND-01-SCREAM's open row: the war cry belongs to the strike/punch movies, not the bow).
const RANGED_RELEASE_SOUNDS: &[(&str, &str)] = &[
    ("figure_hero_female", "battle_fire_arrow"),
    ("figure_hero_male", "battle_fire_arrow"),
];

/// The cue a figure library attaches to its ranged release (see [`RANGED_RELEASE_SOUNDS`]).
pub fn ranged_release_sound(base: &str) -> Option<&'static str> {
    let stem = base.split('+').next().unwrap_or(base);
    RANGED_RELEASE_SOUNDS
        .iter()
        .find(|(library, _)| *library == stem)
        .map(|(_, cue)| *cue)
}

/// One `sound = {name, offset, length}` row of an economy job, from `object_figure_init.lua`'s
/// `CreateMovieLib` registration of a figure library.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkJobSound {
    /// The `DrwSound` cue name.
    pub cue: &'static str,
    /// The row's `offset` on the clip, in seconds (0 when the row gives none).
    pub offset: f32,
    /// The row's `length` on the clip, in seconds (0.5 when the row gives none, the
    /// registration's `length or 0.5`).
    pub length: f32,
    /// `true` for a `kDrwPlayLooped` clip: the sound range repeats every `length` while the job
    /// lasts; `false` for a stretched clip: the range plays once per play of the clip.
    pub looping: bool,
}

/// The figure library a model name belongs to, for the economy rows: `object_figure_init.lua`
/// gives each `CreateMovieLib` block its own `kGdJob*Work` rows, and the dwarf variants
/// (`DwarfAnims`) share one block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkLibrary {
    Human,
    Elf,
    Dwarf,
    Orc,
    DarkElfWorker,
    Troll,
}

/// The `CreateMovieLib` block names of `object_figure_init.lua` and the library each one is. The
/// dwarf variants (`figure_dwarf_battlepriest`, `figure_dwarf_elder`) share `DwarfAnims`, and
/// `Movies.figure_elf_bow = Movies.figure_elf` (`object_figure_init.lua:537`).
const WORK_LIBRARIES: &[(&str, WorkLibrary)] = &[
    ("figure_human", WorkLibrary::Human),
    ("figure_elf", WorkLibrary::Elf),
    ("figure_elf_bow", WorkLibrary::Elf),
    ("figure_dwarf", WorkLibrary::Dwarf),
    ("figure_dwarf_battlepriest", WorkLibrary::Dwarf),
    ("figure_dwarf_elder", WorkLibrary::Dwarf),
    ("figure_orc", WorkLibrary::Orc),
    ("figure_darkelf_worker", WorkLibrary::DarkElfWorker),
    ("figure_troll", WorkLibrary::Troll),
];

fn work_library(stem: &str) -> Option<WorkLibrary> {
    WORK_LIBRARIES
        .iter()
        .find(|(name, _)| *name == stem)
        .map(|(_, library)| *library)
}

/// The `sound` row a figure library gives economy `job`, if it names one. This is the data's
/// per-template rule (`object_figure_init.lua`): the food worker's row names `work_get_food` in
/// the human library and no sound in the elf, dwarf, orc, dark-elf and troll blocks; the fisher's
/// and the cattle breeder's sounds exist only in the human block; the woodcutter's and the
/// gatherer's rows differ in offset/length (and the dwarf/dark-elf blocks have no woodcutter
/// row). `None` for a job's row that carries no `sound =` and for a model whose library has no
/// economy rows at all.
///
/// Rows read: human 390-397, 404-410; elf 509-534; dwarf 622-639; orc 761-779; dark-elf worker
/// 973-997; troll 1130-1141 (`game_data/lua_sources/object/object_figure_init.lua`).
pub fn job_work_sound(base: &str, job: u16) -> Option<WorkJobSound> {
    let stem = base.split('+').next().unwrap_or(base);
    let library = work_library(stem)?;
    let row = |cue, offset, length, looping| WorkJobSound {
        cue,
        offset,
        length,
        looping,
    };
    match (library, job) {
        // Woodcutter (26): human 1 s, elf 2 s, orc 2 s, troll 1 s; no dwarf or dark-elf row.
        (WorkLibrary::Human | WorkLibrary::Troll, 26) => {
            Some(row("work_cut_tree", 0.20, 1.0, false))
        }
        (WorkLibrary::Elf, 26) => Some(row("work_cut_tree", 0.19, 2.0, false)),
        (WorkLibrary::Orc, 26) => Some(row("work_cut_tree", 0.16, 2.0, false)),
        // Stone miner (35, 113): every block that has an economy table names the chisel.
        (
            WorkLibrary::Human
            | WorkLibrary::Elf
            | WorkLibrary::Dwarf
            | WorkLibrary::Orc
            | WorkLibrary::DarkElfWorker
            | WorkLibrary::Troll,
            35 | 113,
        ) => Some(row("work_cut_stone", 0.15, 1.4, false)),
        // The builder (18) is fired per stroke by its own path; the row is here for the record.
        (
            WorkLibrary::Human
            | WorkLibrary::Elf
            | WorkLibrary::Dwarf
            | WorkLibrary::Orc
            | WorkLibrary::DarkElfWorker
            | WorkLibrary::Troll,
            18,
        ) => Some(row("work_build", 0.0, 1.4, false)),
        // The food store's keeper (57): only the human block names a sound, a 1.4 s stretched
        // range.
        (WorkLibrary::Human, 57) => Some(row("work_get_food", 0.0, 1.4, false)),
        // The berry gatherer (60): only the elf block has the row.
        (WorkLibrary::Elf, 60) => Some(row("work_get_food", 0.0, 1.4, false)),
        // The fisher (98): only the human block names a cue, looped every second.
        (WorkLibrary::Human, 98) => Some(row("work_johnthefisherman", 1.0, 1.0, true)),
        // The cattle breeder (135): only the human block, a 8.2 s stretched range.
        (WorkLibrary::Human, 135) => Some(row("work_cattlebreeding", 2.2, 8.2, false)),
        _ => None,
    }
}

/// Whether a figure library gives the smith job (120) its two-variant loop
/// (`kGdJobSmithWork = {{anim="smithhold", sound={work_smithhold, 0, 5.8}},
/// {anim="smithhammer", sound={work_smithhammer, 0, 7}}}; mode = kDrwPlayLooped`). Only the
/// human block (405-408) and the dark-elf worker block (991-994) carry it; the elf, dwarf, orc
/// and troll smith rows (`work_armory`, `work_forge`, `work_clubmaker`, ...) name no sound.
pub fn smith_work_sound(base: &str) -> bool {
    let stem = base.split('+').next().unwrap_or(base);
    matches!(
        work_library(stem),
        Some(WorkLibrary::Human | WorkLibrary::DarkElfWorker)
    )
}

/// What the renderer knows about a figure's moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipClock {
    /// Ticks until the job's handler runs again (`Figure::countdown`).
    pub countdown: u16,
    /// The job's length in ticks (`Figure::anim_length`).
    pub anim_length: u16,
    /// How far into the next tick the renderer is, `[0, 1)`.
    pub alpha: f32,
    /// Cells walked since the figure appeared.
    pub travelled: f32,
    /// Cells the drawn path covered since the walk job began (`FigureMotion::walked_cells`), in
    /// the **current** clip's cells: the walk cycle's phase is this over the clip's cycle length.
    /// When the walk clip changes its cycle mid-walk (Run/War -> Retreat) `FigureMotion` rescales
    /// the accumulator by `new / old`, the engine's animation-time base (0x007DC050 `+0x1C`): the
    /// clip time is kept, so the stride continues instead of restarting or rescaling the phase.
    pub walked_cells: f32,
    /// The ground one walk cycle spans, in cells, from the figure's own library
    /// ([`walk_cycle`]). 0 falls back to the [`ClipKind::cycle_cells`] default.
    pub walk_cycle: f32,
    /// The figure's own model scale (`0x007DA4B0`: the creature row's `Scaling` clamped to
    /// [50, 200] percent, / 100). The engine's walk clock divides the ground it covered by this
    /// (`0x007D9BD0` returns `base + accumulated / scale`), so a figure scaled up plays its walk
    /// cycle slower by exactly its scale and its feet do not slide. A non-finite or non-positive
    /// value falls back to 1 (no scaling).
    pub walk_scale: f32,
    /// Wall-clock seconds (drives idle loops).
    pub seconds: f32,
    /// A per-figure offset so a crowd does not breathe in step, in seconds.
    pub offset: f32,
    /// Seconds since the cast's resolve movie began (jobs 7 and 138 share one movie; `None`
    /// outside the cast). The resolve movie is not stretched over a job: it plays at its own
    /// speed across both jobs (`kDrwPlayClamped`, `object_figure_init.lua`; FIG-JOB-T4 rule 8).
    pub resolve_seconds: Option<f32>,
    /// Whether the figure's **library** plays its economy movie looped (`kDrwPlayLooped`): only a
    /// [`ClipKind::Work`] reads it, and it is the library's, not the job's (RACE-01-39, the elf's
    /// sawmill loops where the human's stretches). The caller asks its model
    /// ([`crate::figure_model::FigureModel::clip_looped`]).
    pub work_looped: bool,
    /// Whether the library's row for this movie has no play mode, so it runs at its own speed from
    /// the job's start and holds its last frame ([`crate::FigureModel::clip_clamped`]).
    pub clamped: bool,
}

/// A walking figure's animation rate as a ratio to the authored one (clip seconds per second): one
/// stride covers `step_stride` cells and the movie was authored for `cycle_cells` cells per second; the step takes `step_seconds`. The engine's walk-cycle clock
/// advances by the distance drawn (0x007D9BD0), so this is the rate the clip must play at to keep
/// the feet on the ground. A slow step gives a slow clip, a fast step a fast one.
///
/// The walk speed attribute enters here through `step_seconds` alone: the step time is
/// `base * 100 / walk_speed` (0x006F7F68), so a figure at half speed plays the same stride over
/// twice the time and its clip runs at half the rate. The stride the clip covers does not change.
pub fn walk_rate(step_seconds: f32, step_stride: f32, cycle_cells: f32) -> f32 {
    if !(step_seconds.is_finite() && step_seconds > 1e-6)
        || !(cycle_cells.is_finite() && cycle_cells > 1e-6)
    {
        return 0.0;
    }
    step_stride.max(0.0) / cycle_cells / step_seconds
}

/// The time into a clip of `duration` seconds, in `[0, duration]`.
pub fn clip_time(kind: ClipKind, duration: f32, clock: &ClipClock) -> f32 {
    if !(duration.is_finite() && duration > 1e-6) {
        return 0.0;
    }
    let wrap = |t: f32| {
        if t.is_finite() {
            t - (t / duration).floor() * duration
        } else {
            0.0
        }
    };
    match kind {
        ClipKind::Idle
        | ClipKind::Special(_)
        | ClipKind::IdleWar
        | ClipKind::TalkIdle
        | ClipKind::Talk => wrap(clock.seconds + clock.offset),
        ClipKind::Work(_) | ClipKind::Movie(_) | ClipKind::Cast | ClipKind::Hit
            if clock.work_looped =>
        {
            wrap(clock.seconds + clock.offset)
        }
        ClipKind::Walk
        | ClipKind::Run
        | ClipKind::War
        | ClipKind::Retreat
        | ClipKind::CarryFront
        | ClipKind::CarryShoulder
        | ClipKind::CarryMagic
        | ClipKind::CarryFish => {
            // The walk cycle is the ground the drawing covered, over the distance one cycle
            // spans (0x007D9BD0: the clock adds the drawn distance each frame;
            // `SetWalkCycleDistance(walkcycle * 1.4)` gives the movie the cells it spans). The
            // clip's rate is therefore the actual step cadence: a slow walk-speed attribute, a
            // formation's slow march, a swap's own step time or a run all set it, and a figure
            // that waits stands still because the drawn distance stops. The cycle length is the
            // figure's own library's (`clock.walk_cycle`); a set without a row keeps the
            // human's. The engine divides the drawn ground by the model scale (`0x007D9BD0`:
            // `accumulated / 0x007DA4B0`), so a scaled figure's stride covers more world per
            // cycle and the clip plays slower by the scale.
            let cycle = if clock.walk_cycle > 1e-6 {
                clock.walk_cycle
            } else {
                kind.cycle_cells()
            };
            let scale = if clock.walk_scale.is_finite() && clock.walk_scale > 1e-6 {
                clock.walk_scale
            } else {
                1.0
            };
            // The `walkcycle` value is the **ground speed** (cells per second) the movie was
            // authored for - the stance foot of the shipped human walk moves at 1.8 m/s = 1.3
            // cells/s x 1.4 - so the clip's own time is the ground covered over it, in clip
            // seconds, and the clip wraps over its own length. A walk at the authored speed plays
            // at the authored rate; a slower walk plays slower by exactly that ratio.
            wrap(clock.walked_cells / (scale * cycle))
        }
        ClipKind::Resolve | ClipKind::ResolveSelf => match clock.resolve_seconds {
            // The resolve movie plays its own length from the start of job 7 and is clamped at
            // the end (`kDrwPlayClamped`); job 138's entry does not restart it.
            Some(t) if t.is_finite() => t.clamp(0.0, duration),
            _ => {
                let length = f32::from(clock.anim_length.max(1));
                let left = (f32::from(clock.countdown) - clock.alpha).max(0.0);
                ((1.0 - left / length).clamp(0.0, 1.0)) * duration
            }
        },
        ClipKind::Attack
        | ClipKind::Aim
        | ClipKind::Shoot
        | ClipKind::Cast
        | ClipKind::Hit
        | ClipKind::Die
        | ClipKind::Work(_)
        | ClipKind::Movie(_) => {
            let length = f32::from(clock.anim_length.max(1));
            let left = (f32::from(clock.countdown) - clock.alpha).max(0.0);
            if clock.clamped {
                let into = (length - left) * crate::figure_motion::TICK_SECONDS;
                return into.clamp(0.0, duration);
            }
            let progress = (1.0 - left / length).clamp(0.0, 1.0);
            progress * duration
        }
    }
}

/// The clock of the cast's resolve movie across jobs 7 and 138 (FIG-JOB-T4 rule 8): the movie
/// starts when job 7 begins and is not restarted by job 138. `started` is the wall-clock second
/// the movie began (`None` when no resolve is playing).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CastChain {
    started: Option<f32>,
}

impl CastChain {
    /// The seconds into the resolve movie (`None` when `kind` is not one of the resolve clips);
    /// call once per frame with the clip the figure is drawing.
    pub fn step(&mut self, kind: ClipKind, seconds: f32) -> Option<f32> {
        if !matches!(kind, ClipKind::Resolve | ClipKind::ResolveSelf) || !seconds.is_finite() {
            self.started = None;
            return None;
        }
        let started = *self.started.get_or_insert(seconds);
        Some((seconds - started).max(0.0))
    }

    /// The second the running movie began, if one is.
    pub fn started(&self) -> Option<f32> {
        self.started
    }
}

/// The job group of the engine's blending table a clip belongs to (`script/
/// object_blending_init.lua`, which names the blends by job: `kGdJobIdle` is the "nothing"
/// group, `kGdJobWalk` the walk group).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlendJob {
    Idle,
    Walk,
    HitTarget,
    Cast,
    CastResolve,
    CriticalHit,
    Die,
    /// A job the table has no row for (the shots): only the library default applies.
    Other,
}

fn blend_job(kind: ClipKind) -> BlendJob {
    use crate::movie_library::job;
    match kind {
        ClipKind::Idle
        | ClipKind::Special(_)
        | ClipKind::IdleWar
        | ClipKind::TalkIdle
        | ClipKind::Talk => BlendJob::Idle,
        ClipKind::Walk
        | ClipKind::Run
        | ClipKind::War
        | ClipKind::Retreat
        | ClipKind::CarryFront
        | ClipKind::CarryShoulder
        | ClipKind::CarryMagic
        | ClipKind::CarryFish => BlendJob::Walk,
        ClipKind::Attack => BlendJob::HitTarget,
        ClipKind::Movie(key) => match key.job {
            job::STRIKE | job::STAB | job::PUNCH => BlendJob::HitTarget,
            job::NOTHING => BlendJob::Idle,
            _ => BlendJob::Other,
        },
        // The shots and the economy jobs have no row of their own in the table.
        ClipKind::Aim | ClipKind::Shoot | ClipKind::Work(_) => BlendJob::Other,
        ClipKind::Cast => BlendJob::Cast,
        ClipKind::Resolve | ClipKind::ResolveSelf => BlendJob::CastResolve,
        ClipKind::Hit => BlendJob::CriticalHit,
        ClipKind::Die => BlendJob::Die,
    }
}

/// The crossfade, in seconds, from the clip `from` into the clip `to`: the engine's blending
/// library (`object_blending_init.lua`, `AddBlending(from, to, seconds)`, values exact). The
/// table lists, per target job, the blend from named jobs and a `kGdJobDefault` entry for any
/// other; a target with no row gets the library default `kGdJobDefault -> kGdJobDefault` of 0.15.
/// The lookup order (the pair, then the target's default, then the library default) is read
/// from the script's comments only (draft: the engine's reader was not found); the job-group
/// work clips (cutting, mining, building) are not clips of ours yet.
pub fn blend_seconds(from: ClipKind, to: ClipKind) -> f32 {
    const LIBRARY_DEFAULT: f32 = 0.15;
    let (f, t) = (blend_job(from), blend_job(to));
    match t {
        BlendJob::Idle => match f {
            BlendJob::CriticalHit => 0.30,
            _ => 0.35,
        },
        BlendJob::Walk => match f {
            BlendJob::Idle => 0.25,
            BlendJob::Walk => 0.4,
            _ => LIBRARY_DEFAULT,
        },
        BlendJob::HitTarget => match f {
            BlendJob::HitTarget | BlendJob::Walk => 0.5,
            BlendJob::CriticalHit => 0.30,
            _ => 0.1,
        },
        BlendJob::Cast => 0.2,
        BlendJob::CastResolve => 0.1,
        BlendJob::Die => 0.5,
        BlendJob::CriticalHit => 0.2,
        BlendJob::Other => LIBRARY_DEFAULT,
    }
}

/// The ease of a crossfade: smoothstep (ours; the engine's curve is not read).
pub fn blend_ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One figure's crossfade between clips: when the clip changes, the outgoing clip keeps playing
/// (a loop) or holds (a one-shot) for [`blend_seconds`] while the new one takes over.
#[derive(Clone, Copy, Debug, Default)]
pub struct Crossfade {
    last: Option<(ClipKind, u8, f32, bool)>,
    out: Option<(ClipKind, u8, f32, bool)>,
    elapsed: f32,
    duration: f32,
}

impl Crossfade {
    /// Note this frame's clip and its time, `dt` seconds after the last frame; `duration_of`
    /// gives a clip's length (to wrap a looping outgoing clip). Returns the outgoing clip,
    /// its time and its weight (`1` at the switch, `0` when the blend ends) while one runs.
    /// The loop mode is the library-free [`ClipKind::loops`]; a figure asks
    /// [`Crossfade::step_variant`] with its model's answer.
    pub fn step(
        &mut self,
        kind: ClipKind,
        time: f32,
        dt: f32,
        duration_of: impl Fn(ClipKind) -> f32,
    ) -> Option<(ClipKind, f32, f32)> {
        self.step_variant(kind, 0, time, dt, kind.loops(), |k, _| duration_of(k))
            .map(|(k, _, t, w)| (k, t, w))
    }

    /// [`Crossfade::step`] for a movie's variant: a new variant of the same movie blends from
    /// the old one like a change of clip (the engine applies the newly picked movie through the
    /// same blend, 0x007DBE10). `looped` is the figure library's mode of the incoming clip
    /// (RACE-01-39); the outgoing clip keeps the one it was noted with.
    pub fn step_variant(
        &mut self,
        kind: ClipKind,
        variant: u8,
        time: f32,
        dt: f32,
        looped: bool,
        duration_of: impl Fn(ClipKind, u8) -> f32,
    ) -> Option<(ClipKind, u8, f32, f32)> {
        if let Some((previous, previous_variant, at, previous_looped)) = self.last {
            if previous != kind || previous_variant != variant {
                // A variant of the same movie blends by its job's own pair (talk -> talk is the
                // "nothing" group's 0.35 s).
                let seconds = blend_seconds(previous, kind);
                self.out =
                    (seconds > 0.0).then_some((previous, previous_variant, at, previous_looped));
                self.elapsed = 0.0;
                self.duration = seconds;
            }
        }
        self.last = Some((kind, variant, time, looped));
        let (out_kind, out_variant, out_time, out_looped) = self.out?;
        let dt = dt.max(0.0);
        self.elapsed += dt;
        if self.elapsed >= self.duration {
            self.out = None;
            return None;
        }
        let mut time = out_time;
        if out_looped {
            let length = duration_of(out_kind, out_variant);
            time += dt;
            if length > 1e-6 {
                time -= (time / length).floor() * length;
            }
        }
        self.out = Some((out_kind, out_variant, time, out_looped));
        Some((
            out_kind,
            out_variant,
            time,
            1.0 - blend_ease(self.elapsed / self.duration),
        ))
    }

    /// Whether a blend is running (the figure's pose changes every frame).
    pub fn active(&self) -> bool {
        self.out.is_some()
    }
}

/// How fast a figure's drawn heading catches up with its facing, per second (ours: an
/// exponential ease whose time constant is 1/14 s, so a 45 degree step finishes in ~0.2 s).
pub const TURN_EASE_RATE: f32 = 14.0;

/// The drawn heading `dt` seconds on: `current` eased toward `target` along the short arc.
pub fn ease_heading(current: f32, target: f32, dt: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    let mut diff = (target - current) % tau;
    if diff > std::f32::consts::PI {
        diff -= tau;
    } else if diff < -std::f32::consts::PI {
        diff += tau;
    }
    if diff.abs() < 0.005 {
        return target;
    }
    current + diff * (1.0 - (-dt.max(0.0) * TURN_EASE_RATE).exp())
}

/// The yaw (radians, about the vertical axis) of a figure facing game direction `direction`
/// (0 = +x, FIG-JOB-12): the angle of the step's `(dx, dy)` in the game plane.
pub fn heading_of_direction(direction: u8) -> f32 {
    let (dx, dy) = sf_game::Direction::new(direction).delta();
    (dy as f32).atan2(dx as f32)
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
    fn blends_follow_the_engines_table() {
        use ClipKind::*;
        assert_eq!(blend_seconds(Idle, Walk), 0.25);
        assert_eq!(blend_seconds(Walk, Run), 0.4);
        assert_eq!(blend_seconds(Walk, Idle), 0.35);
        assert_eq!(blend_seconds(Walk, Attack), 0.5);
        assert_eq!(blend_seconds(Idle, Attack), 0.1);
        assert_eq!(blend_seconds(Hit, Idle), 0.30);
        assert_eq!(blend_seconds(Idle, Cast), 0.2);
        assert_eq!(blend_seconds(Cast, Resolve), 0.1);
        assert_eq!(blend_seconds(Idle, Die), 0.5);
        assert_eq!(blend_seconds(Idle, Aim), 0.15);
    }

    #[test]
    fn a_crossfade_runs_for_the_table_time_and_ends() {
        let mut fade = Crossfade::default();
        let len = |_| 1.0;
        assert!(fade.step(ClipKind::Idle, 0.0, 0.0, len).is_none());
        // Idle -> Walk: 0.25 s. The first frame of the new clip is wholly the outgoing one.
        let (kind, _, w) = fade.step(ClipKind::Walk, 0.0, 0.0, len).unwrap();
        assert_eq!((kind, w), (ClipKind::Idle, 1.0));
        let mut last = 1.0;
        let mut frames = 0;
        while let Some((_, _, w)) = fade.step(ClipKind::Walk, 0.1, 0.05, len) {
            assert!(w < last, "the outgoing weight only falls");
            last = w;
            frames += 1;
        }
        assert_eq!(frames, 4);
        assert!(!fade.active());
    }

    #[test]
    fn a_heading_turns_the_short_way_without_a_snap() {
        let pi = std::f32::consts::PI;
        // From just under +pi to just over -pi is a short turn through the back, not a lap.
        let h = ease_heading(pi - 0.1, -pi + 0.1, 0.016);
        assert!(h > pi - 0.1, "{h}");
        let mut h = 0.0;
        for _ in 0..60 {
            h = ease_heading(h, 1.0, 1.0 / 60.0);
        }
        assert!((h - 1.0).abs() < 1e-3);
        // Not a snap: one frame moves only part of the way.
        assert!(ease_heading(0.0, 1.0, 1.0 / 60.0) < 0.3);
    }

    fn clock() -> ClipClock {
        ClipClock {
            countdown: 0,
            anim_length: 10,
            alpha: 0.0,
            travelled: 0.0,
            walked_cells: 0.0,
            walk_cycle: 0.0,
            walk_scale: 1.0,
            seconds: 0.0,
            offset: 0.0,
            resolve_seconds: None,
            work_looped: false,
            clamped: false,
        }
    }

    #[test]
    fn jobs_select_their_clip() {
        assert_eq!(clip_for_job(42, 0), ClipKind::Idle);
        assert_eq!(clip_for_job(1, 0), ClipKind::Idle);
        assert_eq!(clip_for_job(38, 0), ClipKind::Walk);
        assert_eq!(clip_for_job(38, RUN_MODE), ClipKind::Run);
        assert_eq!(clip_for_job(125, RUN_MODE | 0x4), ClipKind::Run);
        assert_eq!(clip_for_job(110, 0), ClipKind::Walk);
        assert_eq!(clip_for_job(40, 0), ClipKind::Attack);
        assert_eq!(clip_for_job(43, 0), ClipKind::Cast);
        // The resolve phase is one movie: job 7's draw job is 138 (0x007DAB80).
        assert_eq!(clip_for_job(7, 0), ClipKind::Resolve);
        assert_eq!(clip_for_job(103, 0), ClipKind::Idle);
        assert_eq!(clip_for_job(138, 0), ClipKind::Resolve);
        assert_eq!(clip_for_cast(7, 0, true), ClipKind::ResolveSelf);
        assert_eq!(clip_for_cast(138, 0, true), ClipKind::ResolveSelf);
        assert_eq!(clip_for_cast(43, 0, true), ClipKind::Cast);
        assert_eq!(clip_for_job(111, 0), ClipKind::Hit);
        assert_eq!(clip_for_job(41, 0), ClipKind::Die);
        // Feign death and the corpse jobs draw the die movie (0x007DAB80).
        assert_eq!(clip_for_job(115, 0), ClipKind::Die);
        assert_eq!(clip_for_job(124, 0), ClipKind::Die);
        assert_eq!(clip_for_job(137, 0), ClipKind::Die);
        // The economy jobs play their own movies (`object_figure_init.lua`).
        assert_eq!(clip_for_job(18, 0), ClipKind::Work(18));
        assert_eq!(ClipKind::Work(18).candidates(), &["build"]);
        assert_eq!(clip_for_job(26, 0).candidates()[0], "cuttreeworker");
        assert_eq!(clip_for_job(122, 0).candidates(), &["eviscerate"]);
        // The hunter's shot is each library's own ranged movie (RACE-01-40); the union leads with
        // the human's crossbow clip.
        assert_eq!(clip_for_job(128, 0).candidates()[0], "attackcrossbow2");
        assert_eq!(
            ClipKind::Work(128).candidates_for("figure_orc"),
            &["attackleftweapon2"]
        );
        assert_eq!(clip_for_job(85, 0).candidates(), &["seed"]);
        assert_eq!(clip_for_job(90, 0).candidates()[0], "harvest");
        // Job 98's union holds both the human's `fish` and the orc's `work_smeltingworks`; each
        // library plays only its own (RACE-01-40).
        assert_eq!(
            clip_for_job(98, 0).candidates(),
            &["fish", "work_smeltingworks"]
        );
        assert_eq!(
            ClipKind::Work(98).candidates_for("figure_orc"),
            &["work_smeltingworks"]
        );
        assert_eq!(clip_for_job(135, 0).candidates()[0], "work_cattlebreeding");
        assert!(!ClipKind::Work(18).loops());
        assert!(ClipKind::Work(120).loops());
        // Walking economy jobs still walk.
        assert_eq!(clip_for_job(17, RUN_MODE), ClipKind::Run);
        // The door dwell (68, and 69) is drawn with the walk (0x007DAB80: 0x44 / 0x45 -> draw
        // job 2), so the artisan walks the bones into the building instead of gliding there in
        // the idle loop. Its war / run variants are that draw job's.
        assert_eq!(clip_for_job(68, 0), ClipKind::Walk);
        assert_eq!(clip_for_job(69, 0), ClipKind::Walk);
        assert_eq!(clip_for_job(68, RUN_MODE), ClipKind::Run);
    }

    /// RACE-01-39: the economy movie's play mode is the **figure library's**, not the job's.
    /// The elf's sawmill loops where the human's stretches; the dwarf's and the orc's forge and
    /// the troll's club maker stretch where the human's and the dark elf's smith pair loops.
    #[test]
    fn a_work_movie_loops_as_its_library_says() {
        use ClipKind::Work;
        // The carpenter's sawmill / stonemason hut, job 5.
        assert!(
            !Work(5).loops_for("figure_human"),
            "the human's sawmill stretches"
        );
        assert!(Work(5).loops_for("figure_elf"), "the elf's sawmill saws on");
        assert!(
            !Work(5).loops_for("figure_dwarf"),
            "the dwarf's stonemason stretches"
        );
        assert!(
            !Work(5).loops_for("figure_darkelf_worker"),
            "the dark elf slave's stonemason stretches"
        );
        // The job's own answer is the human library's mode.
        assert!(!Work(5).loops());
        // The smith, job 120: the hold/hammer pair loops for the human and the dark elf; the
        // dwarf's and orc's forge and the troll's club maker are one stroke each.
        assert!(Work(120).loops_for("figure_human"));
        assert!(Work(120).loops_for("figure_darkelf_worker"));
        assert!(!Work(120).loops_for("figure_dwarf"));
        assert!(!Work(120).loops_for("figure_orc"));
        assert!(
            !Work(120).loops_for("figure_troll"),
            "the troll's club maker stretches"
        );
        // The food store and the temple, which only the elf loops.
        assert!(!Work(57).loops_for("figure_human"));
        assert!(Work(57).loops_for("figure_elf"));
        assert!(!Work(63).loops_for("figure_human"));
        assert!(Work(63).loops_for("figure_elf"));
        // The smith's movie is the engine's variant order: hold, then hammer.
        assert_eq!(
            Work(120).candidates_for("figure_human"),
            &["smithhold", "smithhammer"]
        );
        // The orc's club maker is job 37 (its mace carver), a job of its own.
        assert_eq!(clip_for_job(37, 0), Work(37));
        assert_eq!(Work(37).candidates_for("figure_orc"), &["work_macecarver"]);
        assert!(!Work(37).loops_for("figure_orc"));
        // A worker library that registers no row for a job plays its idle: the names of other
        // libraries must not leak in, whichever job (RACE-01-40).
        assert!(Work(37).candidates_for("figure_human").is_empty());
        assert!(Work(5).candidates_for("figure_orc").is_empty());
        assert!(Work(98).candidates_for("figure_troll").is_empty());
        // The orc fisher: its own library registers `work_smeltingworks` for job 98, looped - the
        // one row the old table lacked, so the orc fell through to the human's unshipped `fish`
        // and drew the idle (the owner's report).
        assert_eq!(
            Work(98).candidates_for("figure_orc"),
            &["work_smeltingworks"]
        );
        assert!(Work(98).loops_for("figure_orc"));
        assert_eq!(Work(98).candidates_for("figure_human"), &["fish"]);
        // A library the data does not place (a hero, an NPC) keeps the union list.
        assert_eq!(
            Work(98).candidates_for("figure_npc_gargoyle_normal"),
            &["fish", "work_smeltingworks"]
        );
        // The elf's woodcutter cuts with `cuttreeaxe`, the orc's with `cuttreeworker`, the
        // dwarf's mine with `cutstoneworker`: the rows differ per library even where the jobs
        // share a column.
        assert_eq!(Work(26).candidates_for("figure_elf"), &["cuttreeaxe"]);
        assert_eq!(Work(26).candidates_for("figure_orc"), &["cuttreeworker"]);
        assert_eq!(
            Work(113).candidates_for("figure_dwarf"),
            &["cutstoneworker"]
        );
        assert_eq!(Work(113).candidates_for("figure_elf"), &["cutstonepike"]);
        // The hunter's shot of job 128 is each library's own ranged movie.
        assert_eq!(
            Work(128).candidates_for("figure_orc"),
            &["attackleftweapon2"]
        );
        assert_eq!(Work(128).candidates_for("figure_elf"), &["attackbow1"]);
        // The union list still finds a name for a base the table does not know.
        assert_eq!(clip_for_job(5, 0).candidates()[0], "work_sawmill");
        assert_eq!(clip_for_job(37, 0).candidates(), &["work_macecarver"]);
    }

    /// Every row of [`WORK_MOVIES`] names a movie of the job's list in [`WORK_CLIPS`] (the
    /// loader's library-free fallback), and the human's row is the job's default mode.
    #[test]
    fn the_library_rows_agree_with_the_job_table() {
        for m in &super::WORK_MOVIES {
            let Some((_, names, looped)) = work_clip(m.job) else {
                panic!("{} job {} has no WORK_CLIPS row", m.library, m.job);
            };
            for name in m.names {
                assert!(
                    names.contains(name),
                    "{} job {}: {name} is not in the job's list {names:?}",
                    m.library,
                    m.job
                );
            }
            if m.library == super::DEFAULT_WORK_LIBRARY {
                assert_eq!(
                    m.looped, looped,
                    "job {}: the human row is the job's default",
                    m.job
                );
            }
        }
        // One row per (library, job), and the six worker libraries are the only ones listed.
        for (i, a) in super::WORK_MOVIES.iter().enumerate() {
            for b in &super::WORK_MOVIES[i + 1..] {
                assert!(
                    a.library != b.library || a.job != b.job,
                    "two rows for {} job {}",
                    a.library,
                    a.job
                );
            }
        }
    }

    /// A looped economy movie runs on the clock and wraps; a stretched one is one play over the
    /// job's countdown (`kDrwPlayLooped` / `kDrwPlayStretched`, 0x0089D330's sibling rule for
    /// figures). The mode is the library's: the same job 5 is both.
    #[test]
    fn a_looped_work_movie_wraps_and_a_stretched_one_follows_the_job() {
        let mut c = clock();
        c.anim_length = 100;
        c.countdown = 100;
        c.seconds = 2.0;
        c.work_looped = true;
        // The elf's sawmill wraps at 2.0 s into a 1.5 s clip.
        assert!((clip_time(ClipKind::Work(5), 1.5, &c) - 0.5).abs() < 1e-5);
        // The human's is one play over the job: at its start, at 0.
        c.work_looped = false;
        assert!(clip_time(ClipKind::Work(5), 2.0, &c) < 1e-6);
        // A quarter into the job, a quarter into the clip.
        c.countdown = 75;
        assert!((clip_time(ClipKind::Work(5), 2.0, &c) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn a_follower_walks_like_any_walking_job() {
        // Job 139 (WalkToMaster, the Follow action) walks; it runs when its run flag is set.
        assert_eq!(clip_for_job(139, 0), ClipKind::Walk);
        assert_eq!(clip_for_job(139, RUN_MODE), ClipKind::Run);
        // Every walk-step job plays a walk clip, never the idle loop.
        for job in WALK_JOBS {
            assert_ne!(clip_for_job(job, 0), ClipKind::Idle, "job {job}");
        }
        // The walk clip steps at the walk cycle, the same as the other walking jobs.
        let mut c = clock();
        c.walked_cells = 0.65;
        assert_eq!(
            clip_for_job(139, 0).candidates(),
            ClipKind::Walk.candidates()
        );
        assert!((clip_time(clip_for_job(139, 0), 1.0, &c) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn a_shot_has_two_halves() {
        assert_eq!(clip_for_job(71, 0), ClipKind::Aim);
        assert_eq!(clip_for_job(74, 0), ClipKind::Shoot);
        assert!(!ClipKind::Aim.loops() && !ClipKind::Shoot.loops());
        let bow = Grip {
            ranged: 16,
            ..Grip::default()
        };
        assert_eq!(bow.shot_names(true)[0], "attackbow_aim_01");
        let cross = Grip {
            ranged: 17,
            ..Grip::default()
        };
        assert_eq!(cross.shot_names(false)[0], "attackcrossbow_shoot_1");
        assert!(Grip::default().shot_names(true).is_empty());
    }

    #[test]
    fn the_grip_picks_the_weapons_movie() {
        let grip = |weapon, shield| Grip {
            weapon,
            ranged: 0,
            shield,
        };
        // The hero's dagger class stabs, fists punch, a shield changes the sword blow.
        assert_eq!(grip(3, false).attack_names()[0], "rightdagger1");
        assert_eq!(grip(2, false).attack_names()[0], "righthand1");
        assert_eq!(grip(4, false).attack_names()[0], "rightswordempty1");
        assert_eq!(grip(4, true).attack_names()[0], "rightswordshield1");
        assert_eq!(grip(7, true).attack_names()[0], "rightmaceshield1");
        // Two-handers and staves have their own movies.
        assert_eq!(grip(9, false).attack_names()[0], "bothsword1");
        assert_eq!(grip(11, false).attack_names()[0], "bothmace1");
        assert_eq!(grip(13, false).attack_names()[0], "bothstaff1");
        assert_eq!(grip(15, true).attack_names()[0], "bothstaff1");
        // Nothing wielded (or unknown): the generic list decides.
        assert!(grip(0, false).attack_names().is_empty());
    }

    #[test]
    fn one_shot_clips_stretch_over_the_job() {
        let mut c = clock();
        c.countdown = 10;
        assert_eq!(clip_time(ClipKind::Attack, 2.0, &c), 0.0);
        c.countdown = 5;
        assert!((clip_time(ClipKind::Attack, 2.0, &c) - 1.0).abs() < 1e-5);
        c.alpha = 0.5;
        assert!((clip_time(ClipKind::Attack, 2.0, &c) - 1.1).abs() < 1e-5);
        c.countdown = 0;
        c.alpha = 0.0;
        assert!((clip_time(ClipKind::Die, 2.0, &c) - 2.0).abs() < 1e-5);
        // A countdown longer than the job (a stale length) clamps at the start.
        c.countdown = 30;
        assert_eq!(clip_time(ClipKind::Hit, 2.0, &c), 0.0);
    }

    #[test]
    fn walk_cycles_follow_distance_and_idle_follows_the_clock() {
        let mut c = clock();
        c.walked_cells = 0.65;
        assert!((clip_time(ClipKind::Walk, 1.0, &c) - 0.5).abs() < 1e-5);
        c.walked_cells = 1.3;
        assert!(clip_time(ClipKind::Walk, 1.0, &c) < 1e-4);
        c.walked_cells = 2.7;
        assert!(clip_time(ClipKind::Run, 1.0, &c) < 1e-4);
        c.seconds = 2.25;
        assert!((clip_time(ClipKind::Idle, 2.0, &c) - 0.25).abs() < 1e-5);
        assert_eq!(clip_time(ClipKind::Idle, 0.0, &c), 0.0);
    }

    #[test]
    fn the_walk_clip_rate_follows_the_step_time() {
        // The engine's step time at walk speed 100, 75 and 50 on open ground (0x006F7F68:
        // 20 * 10 / 2 * 7 cells / 100 = 7 ticks, * 120 / 100 = 8.4, times 100 / walk speed).
        // The step covers one cell either way.
        let standard = 8.4 / 10.0;
        let three_quarters = standard * 100.0 / 75.0;
        let half = standard * 100.0 / 50.0;
        let cycle = ClipKind::Walk.cycle_cells();
        let fast = walk_rate(standard, 1.0, cycle);
        let slower = walk_rate(three_quarters, 1.0, cycle);
        let slow = walk_rate(half, 1.0, cycle);
        // A slower walk-speed attribute is the same stride over a longer step: the clip plays at
        // exactly the attribute's fraction of the standard cadence (no other factor).
        assert!((slower / fast - 0.75).abs() < 1e-5, "{slower} vs {fast}");
        assert!((slow / fast - 0.5).abs() < 1e-5, "{slow} vs {fast}");
        // The stride matters too: a diagonal step (sqrt 2 cells) over the same time advances the
        // same distance at a higher rate; the ratio is the engine's distance ratio.
        let diagonal = walk_rate(standard, std::f32::consts::SQRT_2, cycle);
        assert!((diagonal / fast - std::f32::consts::SQRT_2).abs() < 1e-5);
        // The clip's time is the integral of that rate: after `seconds` at a constant cadence the
        // phase is rate * seconds, and the clock that counts the ground covered gives the same.
        for (step, rate) in [(standard, fast), (three_quarters, slower), (half, slow)] {
            for seconds in [0.1, 0.5, 1.0, 2.0] {
                // One cell per step, so the ground covered is the time over the step time.
                let covered = seconds / step;
                let mut c = clock();
                c.walked_cells = covered;
                let phase = clip_time(ClipKind::Walk, 1.0, &c);
                let expected = (rate * seconds).fract();
                assert!(
                    (phase - expected).abs() < 1e-4,
                    "after {seconds} s the clip is {phase}, the rate says {expected}"
                );
            }
        }
        // And a figure that stops (a wait) adds no ground: the clip holds its time.
        let mut c = clock();
        c.walked_cells = 0.9;
        let held = clip_time(ClipKind::Walk, 1.0, &c);
        c.seconds = 5.0;
        assert_eq!(clip_time(ClipKind::Walk, 1.0, &c), held);
    }

    #[test]
    fn each_library_walks_at_its_own_cycle_length() {
        // object_figure_init.lua's `walkcycle` tables: the human 1.3 / 2.7; the hero's own
        // 1.55 / 3.0; a skeleton's 0.7 walk and a wraith's 0.62 (the ones the human constant
        // played nearly twice too fast); a goblin's 1.2 run.
        let of = |set, kind| walk_cycle(set, kind);
        assert!((of("figure_human", ClipKind::Walk) - 1.3).abs() < 1e-6);
        assert!((of("figure_human", ClipKind::Run) - 2.7).abs() < 1e-6);
        assert!((of("figure_hero_male", ClipKind::Walk) - 1.55).abs() < 1e-6);
        assert!((of("figure_hero_male", ClipKind::Run) - 3.0).abs() < 1e-6);
        assert!((of("figure_npc_skeleton", ClipKind::Walk) - 0.7).abs() < 1e-6);
        assert!((of("figure_npc_wraith", ClipKind::Walk) - 0.62).abs() < 1e-6);
        assert!((of("figure_npc_goblin", ClipKind::Run) - 1.2).abs() < 1e-6);
        // The low-life limp follows the library too (the dwarf limps at 1.4, the ghoul at 1).
        assert!((of("figure_dwarf", ClipKind::Retreat) - 1.4).abs() < 1e-6);
        assert!((of("figure_npc_ghoul", ClipKind::Retreat) - 1.0).abs() < 1e-6);
        // The carry walks state their own values where the library has one (the elf's shoulder
        // carry 1.2, front 1.0); the fish carry has no key anywhere and stays 1.4.
        assert!((of("figure_elf", ClipKind::CarryShoulder) - 1.2).abs() < 1e-6);
        assert!((of("figure_elf", ClipKind::CarryFront) - 1.0).abs() < 1e-6);
        assert!((of("figure_elf", ClipKind::CarryFish) - 1.4).abs() < 1e-6);
        // The animals and the creatures of the wider table carry their own rows too (the deer
        // 0.9 / 3.7, the giant spider 1.7 / 4.0).
        assert!((of("figure_animal_deer_old", ClipKind::Walk) - 0.9).abs() < 1e-6);
        assert!((of("figure_animal_deer_old", ClipKind::Run) - 3.7).abs() < 1e-6);
        assert!((of("figure_npc_giantspider", ClipKind::Walk) - 1.7).abs() < 1e-6);
        assert!((of("figure_npc_giantspider", ClipKind::Run) - 4.0).abs() < 1e-6);
        // The libraries the first pass of the table missed (the dragon 1.0 / 2.0, the sitting
        // gargoyle's 2.5 run), so a set that ships a cycle no longer falls back to the human's.
        assert!((of("figure_boss_dragon", ClipKind::Walk) - 1.0).abs() < 1e-6);
        assert!((of("figure_boss_dragon", ClipKind::Run) - 2.0).abs() < 1e-6);
        assert!((of("figure_npc_gargoyle_sitting", ClipKind::Run) - 2.5).abs() < 1e-6);
        assert!((of("figure_npc_sleepingelf", ClipKind::Walk) - 1.3).abs() < 1e-6);
        // A set named nowhere in the table keeps the plain human's lengths.
        assert!((of("figure_scene_rig_unlisted", ClipKind::Walk) - 1.3).abs() < 1e-6);
        // And the clock uses the set's cycle over the ClipKind default: a skeleton that has
        // walked 0.7 cells stands at the start of its clip, not halfway through the human's.
        let mut c = clock();
        c.walk_cycle = walk_cycle("figure_npc_skeleton", ClipKind::Walk);
        c.walked_cells = 0.7;
        assert!(clip_time(ClipKind::Walk, 1.0, &c) < 1e-4);
    }

    #[test]
    fn the_walk_cycle_is_the_authored_ground_speed_not_a_cycle_length() {
        // The shipped human walk clip is 2.0 s long and its stance foot moves at 1.8 m/s =
        // `walkcycle` 1.3 cells/s x 1.4 (measured on `figure_human_walk.bob`, FIG-JOB-T8). Walking
        // 1.3 cells therefore advances the clip by one second, not by a whole 2 s cycle: at the
        // authored speed the clip plays at its authored rate.
        let mut c = clock();
        c.walk_cycle = 1.3;
        c.walked_cells = 1.3;
        assert!((clip_time(ClipKind::Walk, 2.0, &c) - 1.0).abs() < 1e-5);
        c.walked_cells = 2.6;
        assert!(
            clip_time(ClipKind::Walk, 2.0, &c) < 1e-4,
            "2 s of clip = 2.6 cells"
        );
    }

    #[test]
    fn a_scaled_figure_plays_its_walk_cycle_slower_by_its_scale() {
        // The engine's walk clock divides the drawn ground by the model scale (0x007D9BD0
        // returns `base + accumulated / 0x007DA4B0`), so a figure scaled 2x covers twice the
        // ground per animation cycle and stands at half the clip time after the same walk.
        let mut c = clock();
        c.walk_cycle = 1.3;
        c.walked_cells = 1.3;
        assert!(
            clip_time(ClipKind::Walk, 1.0, &c) < 1e-4,
            "unscaled: one full cycle"
        );
        c.walk_scale = 2.0;
        assert!(
            (clip_time(ClipKind::Walk, 1.0, &c) - 0.5).abs() < 1e-5,
            "2x scale: half a cycle"
        );
        c.walk_scale = 0.5;
        assert!(
            clip_time(ClipKind::Walk, 1.0, &c) < 1e-4,
            "half scale: two cycles"
        );
        // A zero or non-finite scale falls back to 1 (no scaling).
        c.walk_scale = 0.0;
        assert!(clip_time(ClipKind::Walk, 1.0, &c) < 1e-4);
        c.walk_scale = f32::NAN;
        assert!(clip_time(ClipKind::Walk, 1.0, &c) < 1e-4);
    }

    #[test]
    fn the_cast_chain_is_one_movie_across_jobs_7_and_138() {
        // The human resolve movie is 1.6 s, exactly the two jobs' 10 + 6 ticks at 10 Hz.
        let duration = 1.6;
        let mut chain = CastChain::default();
        let mut c = clock();
        // Job 7 begins at wall-clock 10.0 s: the movie starts at frame 0.
        c.resolve_seconds = chain.step(ClipKind::Resolve, 10.0);
        assert_eq!(c.resolve_seconds, Some(0.0));
        assert_eq!(clip_time(ClipKind::Resolve, duration, &c), 0.0);
        // The release tick: job 7's code runs after 10 ticks (1.0 s).
        c.resolve_seconds = chain.step(ClipKind::Resolve, 11.0);
        assert_eq!(c.resolve_seconds, Some(1.0));
        assert!((clip_time(ClipKind::Resolve, duration, &c) - 1.0).abs() < 1e-5);
        // Job 138 begins in the same frame: the same movie, not restarted. A per-job clock
        // (countdown 6 of length 6) would read 0 here, the split the owner saw.
        let mut job = clock();
        job.countdown = 6;
        job.anim_length = 6;
        assert_eq!(clip_time(ClipKind::Resolve, duration, &job), 0.0);
        assert!((clip_time(ClipKind::Resolve, duration, &c) - 1.0).abs() < 1e-5);
        // The end of job 138: 1.6 s, the movie's own length, clamped there.
        c.resolve_seconds = chain.step(ClipKind::Resolve, 11.6);
        assert!((clip_time(ClipKind::Resolve, duration, &c) - duration).abs() < 1e-5);
        c.resolve_seconds = chain.step(ClipKind::Resolve, 30.0);
        assert_eq!(clip_time(ClipKind::Resolve, duration, &c), duration);
        // The cast movie itself is stretched over job 43 (kDrwPlayStretched): 9 ticks.
        let mut cast = clock();
        cast.anim_length = 9;
        cast.countdown = 9;
        assert_eq!(clip_time(ClipKind::Cast, 3.0, &cast), 0.0);
        cast.countdown = 0;
        assert!((clip_time(ClipKind::Cast, 3.0, &cast) - 3.0).abs() < 1e-5);
        // Leaving the resolve clears the chain; a new cast starts at 0 again.
        assert_eq!(chain.step(ClipKind::Idle, 12.0), None);
        let mut c2 = clock();
        c2.resolve_seconds = chain.step(ClipKind::Resolve, 20.0);
        assert_eq!(c2.resolve_seconds, Some(0.0));
    }

    /// Item 16: the walk group's movie comes from the library's own row. The goblin's
    /// `kDrwAnimRetreat` is its walk (the walkcycle row's 0.7), not the `retreat` movie it also
    /// ships as its second critical hit - playing that is the hurt goblin's walk glitch.
    #[test]
    fn a_walk_group_movie_follows_the_librarys_own_row() {
        use ClipKind::*;
        assert_eq!(Retreat.candidates_for("figure_npc_goblin")[0], "walk");
        assert_eq!(Retreat.candidates_for("figure_human")[0], "retreat");
        assert_eq!(Walk.candidates_for("figure_npc_skeleton")[0], "walk2");
        assert_eq!(Walk.candidates_for("figure_human")[0], "walk");
        assert_eq!(Run.candidates_for("figure_npc_giant")[0], "walk");
        assert_eq!(CarryFront.candidates_for("figure_elf")[0], "carrymagic");
        assert_eq!(CarryMagic.candidates_for("figure_human")[0], "carryfront");
        // The goblin's retreat movie is still what its critical hit plays.
        assert_eq!(hit_variants("figure_npc_goblin"), &["hitweak1", "retreat"]);
    }

    #[test]
    fn a_wounded_figure_limps_instead_of_walking_or_running() {
        // Below 26 % life the walk job plays `retreat`; at 26 % the walk and run variants play.
        assert_eq!(low_life_walk(ClipKind::Walk, 25, false), ClipKind::Retreat);
        assert_eq!(low_life_walk(ClipKind::Run, 10, false), ClipKind::Retreat);
        assert_eq!(low_life_walk(ClipKind::Walk, 0, false), ClipKind::Retreat);
        assert_eq!(low_life_walk(ClipKind::Walk, 26, false), ClipKind::Walk);
        assert_eq!(low_life_walk(ClipKind::Run, 26, false), ClipKind::Run);
        assert_eq!(low_life_walk(ClipKind::Run, 100, false), ClipKind::Run);
        // Falling back plays it whatever the life is (figure flag RETREAT 0x2000).
        assert_eq!(low_life_walk(ClipKind::Walk, 100, true), ClipKind::Retreat);
        // Only the walk group has the variant: an idle figure does not limp.
        assert_eq!(low_life_walk(ClipKind::Idle, 5, true), ClipKind::Idle);
        assert_eq!(low_life_walk(ClipKind::Attack, 5, false), ClipKind::Attack);
        // The movie and its walk cycle come from the library (`kDrwAnimRetreat`, walkcycle 1.4).
        assert_eq!(ClipKind::Retreat.candidates()[0], "retreat");
        assert_eq!(ClipKind::Retreat.cycle_cells(), 1.4);
        assert!(ClipKind::Retreat.loops());
        // A mixed set falls back to the walk rather than standing still.
        assert_eq!(ClipKind::Retreat.candidates()[1], "walk");
        assert_eq!(blend_seconds(ClipKind::Walk, ClipKind::Retreat), 0.4);
        assert_eq!(blend_seconds(ClipKind::Retreat, ClipKind::Idle), 0.35);
    }

    #[test]
    fn only_the_orc_drummer_and_blower_carry_a_job_loop_sound() {
        let drum = job_loop_sound("figure_orc_drummer").expect("the drummer's melee ability");
        assert_eq!((drum.cue, drum.period), ("battle_orcdrummer", 5.16));
        let horn = job_loop_sound("figure_orc_hornblower+x").expect("the blower's melee ability");
        assert_eq!((horn.cue, horn.period), ("battle_orcblower", 5.0));
        assert_eq!(job_loop_sound("figure_orc"), None);
        assert_eq!(job_loop_sound("figure_npc_manticore"), None);
        // The manticore's idle special carries no voice either (object_figure_init.lua:1872).
        assert_eq!(idle_special_sound("figure_npc_manticore", 1), None);
    }

    /// The economy work cue is each `CreateMovieLib` block's own row (SOUND-01-40):
    /// the food worker's, fisher's and cattle breeder's rows exist only in the human block, the
    /// gatherer's only in the elf block, and the dwarf/dark-elf blocks have no woodcutter row.
    #[test]
    fn the_work_sounds_follow_the_figure_template() {
        let row = |cue, offset, length, looping| WorkJobSound {
            cue,
            offset,
            length,
            looping,
        };
        assert_eq!(
            job_work_sound("figure_human", 26),
            Some(row("work_cut_tree", 0.20, 1.0, false))
        );
        assert_eq!(
            job_work_sound("figure_elf", 26),
            Some(row("work_cut_tree", 0.19, 2.0, false))
        );
        assert_eq!(
            job_work_sound("figure_orc", 26),
            Some(row("work_cut_tree", 0.16, 2.0, false))
        );
        // No woodcutter row in the dwarf, dark-elf or dark-elf worker blocks.
        for model in ["figure_dwarf", "figure_darkelf", "figure_darkelf_worker"] {
            assert_eq!(job_work_sound(model, 26), None, "{model}");
        }
        // The chisel is in every block that has an economy table.
        for model in [
            "figure_human",
            "figure_elf",
            "figure_dwarf_battlepriest",
            "figure_orc",
            "figure_darkelf_worker",
            "figure_troll",
        ] {
            assert_eq!(
                job_work_sound(model, 35),
                Some(row("work_cut_stone", 0.15, 1.4, false)),
                "{model}"
            );
            assert_eq!(
                job_work_sound(model, 113),
                Some(row("work_cut_stone", 0.15, 1.4, false)),
                "{model}"
            );
        }
        // The food store's keeper: the human 1.4 s range only.
        assert_eq!(
            job_work_sound("figure_human", 57),
            Some(row("work_get_food", 0.0, 1.4, false))
        );
        for model in [
            "figure_elf",
            "figure_dwarf",
            "figure_orc",
            "figure_darkelf_worker",
            "figure_troll",
        ] {
            assert_eq!(job_work_sound(model, 57), None, "{model}");
        }
        // The gatherer and the fisher: the elf gatherer, the human fisher (looped).
        assert_eq!(
            job_work_sound("figure_elf", 60),
            Some(row("work_get_food", 0.0, 1.4, false))
        );
        assert_eq!(job_work_sound("figure_human", 60), None);
        assert_eq!(
            job_work_sound("figure_human", 98),
            Some(row("work_johnthefisherman", 1.0, 1.0, true))
        );
        assert_eq!(job_work_sound("figure_orc", 98), None);
        // The cattle breeder: human only.
        assert_eq!(
            job_work_sound("figure_human", 135),
            Some(row("work_cattlebreeding", 2.2, 8.2, false))
        );
        assert_eq!(job_work_sound("figure_dwarf", 135), None);
        // A model name with a variant suffix still resolves its library.
        assert_eq!(
            job_work_sound("figure_human+02", 26),
            job_work_sound("figure_human", 26)
        );
        // The smith's two-variant loop: human and dark-elf worker only.
        assert!(smith_work_sound("figure_human"));
        assert!(smith_work_sound("figure_darkelf_worker"));
        for model in ["figure_elf", "figure_dwarf", "figure_orc", "figure_troll"] {
            assert!(!smith_work_sound(model), "{model}");
        }
    }

    #[test]
    fn only_the_hero_libraries_give_their_ranged_release_a_sound() {
        // object_figure_init.lua: the hero rows carry `sound = "battle_fire_arrow"` on
        // `kGdJobHitTargetRange2`, no other library names a row at all.
        assert_eq!(
            ranged_release_sound("figure_hero_male"),
            Some("battle_fire_arrow")
        );
        assert_eq!(
            ranged_release_sound("figure_hero_female+x"),
            Some("battle_fire_arrow")
        );
        for silent in [
            "figure_human",
            "figure_elf",
            "figure_dwarf",
            "figure_orc",
            "figure_darkelf",
            "figure_troll",
            "figure_npc_skeleton",
        ] {
            assert_eq!(ranged_release_sound(silent), None, "{silent}");
        }
    }

    #[test]
    fn idle_variants_cover_the_six_specials_and_loop() {
        let mut seen = [false; 6];
        for slot in 0..200u16 {
            let ClipKind::Special(n) = idle_variant(slot, 0) else {
                panic!("not a special");
            };
            assert!((1..=6).contains(&n));
            seen[usize::from(n) - 1] = true;
        }
        assert!(seen.iter().all(|s| *s));
        // The seed: the same figure draws different specials as the engine's step it was
        // picked at advances (the hash of `(id + step)`, resolved r44).
        assert!(
            (0..40u32).any(|step| idle_variant(7, step) != idle_variant(7, 0)),
            "the step changes figure 7's pick"
        );
        assert!(ClipKind::Special(2).loops());
        let mut c = clock();
        c.seconds = 2.25;
        assert!((clip_time(ClipKind::Special(1), 2.0, &c) - 0.25).abs() < 1e-5);
        // The hero libraries shift the variants to idlespecial4..7.
        assert_eq!(
            ClipKind::Special(1).candidates_for("figure_hero_male"),
            ["idlespecial4"]
        );
        assert_eq!(
            ClipKind::Special(1).candidates_for("figure_human")[1],
            "idlespecial"
        );
    }

    /// The war walk (`kDrwAnimWar`): the engine's walk branch reads the job's WAR flag (0x40)
    /// **before** the run flag, and the movie is the library's `runwar` where its walk group
    /// registers one, else its `run` (`object/object_figure_init.lua`).
    #[test]
    fn a_war_figure_walks_the_war_movie() {
        use ClipKind::*;
        assert_eq!(clip_for_job(38, WAR_MODE), War);
        // The war flag wins over the run flag (0x007DB5F0's order).
        assert_eq!(clip_for_job(38, WAR_MODE | RUN_MODE), War);
        assert_eq!(clip_for_job(38, RUN_MODE), Run);
        // Job 39 (hunt target) sets WAR + run: the war walk.
        assert_eq!(clip_for_job(39, 0), War);
        // The walk group's movies: `runwar` where the library registers it, the run otherwise.
        assert_eq!(
            ClipKind::War.candidates_for("figure_npc_ghoul")[0],
            "runwar"
        );
        assert_eq!(ClipKind::War.candidates_for("figure_elf")[0], "runwar");
        assert_eq!(ClipKind::War.candidates_for("figure_human")[0], "run");
        assert_eq!(ClipKind::War.candidates_for("figure_hero_male")[0], "run");
        assert_eq!(
            ClipKind::War.candidates_for("figure_orc_drummer")[0],
            "walk_drum_faster"
        );
        assert!(War.loops());
        // A wounded war walker limps like any other walker.
        assert_eq!(low_life_walk(War, 25, false), Retreat);
        assert_eq!(low_life_walk(War, 100, false), War);
        // The war walk is a walk-group movie: it blends like the walk.
        assert_eq!(blend_seconds(Idle, War), 0.25);
        assert_eq!(blend_seconds(War, Idle), 0.35);
        let mut c = clock();
        c.walk_cycle = walk_cycle("figure_human", War);
        c.walked_cells = 2.7;
        assert!(clip_time(War, 1.0, &c) < 1e-4);
    }

    /// The war walk's own walk cycle: the `walkcycle` table's `kDrwAnimWar`, which is the run's
    /// value in every library but seven (`object_figure_init.lua`).
    #[test]
    fn the_war_walk_has_its_own_cycle() {
        use ClipKind::*;
        let of = |set, kind| walk_cycle(set, kind);
        // The human and most rows keep the run's.
        assert!((of("figure_human", War) - 2.7).abs() < 1e-6);
        assert!((of("figure_human", War) - of("figure_human", Run)).abs() < 1e-6);
        // The seven that state their own: the ghoul 1.9 against the run's 1.6 (the round-35
        // open item), the goblin 2.0 against 1.2, the demon 2.4 against 4.0.
        assert!((of("figure_npc_ghoul", War) - 1.9).abs() < 1e-6);
        assert!((of("figure_npc_ghoul", Run) - 1.6).abs() < 1e-6);
        assert!((of("figure_npc_goblin", War) - 2.0).abs() < 1e-6);
        assert!((of("figure_npc_goblin", Run) - 1.2).abs() < 1e-6);
        assert!((of("figure_boss_demon", War) - 2.4).abs() < 1e-6);
        assert!((of("figure_boss_demon", Run) - 4.0).abs() < 1e-6);
        assert!((of("figure_npc_manticore", War) - 4.2).abs() < 1e-6);
        assert!((of("figure_npc_smalldragon", War) - 4.2).abs() < 1e-6);
        assert!((of("figure_npc_zombie", War) - 2.5).abs() < 1e-6);
        assert!((of("figure_npc_gargoyle_normal", War) - 2.5).abs() < 1e-6);
        // A set named nowhere keeps the human's 2.7 (the plain run's).
        assert!((of("figure_scene_rig_unlisted", War) - 2.7).abs() < 1e-6);
    }

    /// 0x007DC050: an idle movie is kept while its job and flags stand and
    /// `now - applied <= its length`, and the pick runs again (0x007DB5F0 hashes the step it is
    /// picked at, so the special can change) once the movie has run out.
    #[test]
    fn an_idle_pick_holds_until_its_movie_runs_out() {
        use sf_game::JobId;
        let pick = IdlePick {
            job: JobId(42),
            job_flags: 0,
            flags: 0,
            kind: idle_variant(7, 0),
            since: 10.0,
            length: 2.5,
        };
        assert!(pick.holds(JobId(42), 0, 0, 10.0));
        assert!(
            pick.holds(JobId(42), 0, 0, 12.5),
            "still the applied movie at its length"
        );
        assert!(
            !pick.holds(JobId(42), 0, 0, 12.51),
            "run out: the pick runs anew"
        );
        assert!(
            !pick.holds(JobId(42), WAR_MODE, 0, 11.0),
            "the job's war flag changed"
        );
        assert!(!pick.holds(JobId(1), 0, 0, 11.0), "the job changed");
        assert!(
            !pick.holds(
                JobId(42),
                0,
                sf_game::figure::figure_flags::IS_TALKING,
                11.0
            ),
            "the figure started talking"
        );
        let unapplied = IdlePick {
            length: 0.0,
            ..pick
        };
        assert!(
            unapplied.holds(JobId(42), 0, 0, 1000.0),
            "no length known yet: kept"
        );
        // A movie 25 ticks (2.5 s) long re-picks at a later step: the hash moves the special.
        let changed = (0..200u16)
            .filter(|&slot| idle_variant(slot, 25) != idle_variant(slot, 0))
            .count();
        assert!(
            changed > 150,
            "only {changed} of 200 figures change at the next pick"
        );
    }

    /// The "nothing" job's movie (`0x007DB5F0`): the engine reads the figure's IS_TALKING and
    /// CUR_ACTIVE_DIALOG flags and the job's WAR flag before the per-figure special.
    #[test]
    fn the_nothing_job_picks_talk_then_war_then_a_special() {
        use ClipKind::*;
        let talking = sf_game::figure::figure_flags::IS_TALKING;
        let dialog = sf_game::figure::figure_flags::CUR_ACTIVE_DIALOG;
        assert_eq!(nothing_clip(0, talking, 7, 0), Talk);
        // A dialog is open but this figure is not speaking: the talking idle.
        assert_eq!(nothing_clip(0, dialog, 7, 0), TalkIdle);
        // The war flag of the job.
        assert_eq!(nothing_clip(WAR_MODE, 0, 7, 0), IdleWar);
        // Nothing set: the per-figure special.
        assert_eq!(nothing_clip(0, 0, 7, 0), idle_variant(7, 0));
        // IS_TALKING wins over the dialog flag and the war flag (the engine's order).
        assert_eq!(nothing_clip(WAR_MODE, talking | dialog, 7, 0), Talk);
        // The movies (`object_figure_init.lua`): the human's talk variants start at `talkidle`,
        // the hero male's at `talk3`, the hero female's at `talkidle` (her row lists eight);
        // a library without a talk row (the gargoyle) has none and plays the idle.
        assert_eq!(Talk.candidates_for("figure_human")[0], "talkidle");
        assert_eq!(Talk.candidates_for("figure_hero_male")[0], "talk3");
        assert_eq!(Talk.variants_for("figure_hero_male").len(), 5);
        assert_eq!(Talk.variants_for("figure_hero_female").len(), 8);
        assert!(Talk.candidates_for("figure_npc_gargoyle_normal").is_empty());
        assert_eq!(IdleWar.candidates()[0], "idlewar");
        // The listener stands in the plain idle (`kDrwAnimTalkIdle = "idle"`); only the
        // gargoyle keys its own `talkidle`.
        assert_eq!(TalkIdle.candidates_for("figure_human"), ["idle"]);
        assert_eq!(TalkIdle.candidates_for("figure_hero_male"), ["idle"]);
        assert_eq!(
            TalkIdle.candidates_for("figure_npc_gargoyle_normal"),
            ["talkidle"]
        );
        for kind in [Talk, TalkIdle, IdleWar] {
            assert!(kind.loops(), "{kind:?}");
        }
        // They are idle-family movies: the wall clock drives them.
        let mut c = clock();
        c.seconds = 2.25;
        assert!((clip_time(Talk, 2.0, &c) - 0.25).abs() < 1e-5);
    }

    /// 0x008AEDD0: the library's seed steps `((s * 0xC1C64E6D + 12345678) >> 16) & 0x7FFF`
    /// from 0 and the variant is `seed % count`; the stream is per library.
    #[test]
    fn the_variant_pick_is_the_librarys_own_stream() {
        let mut seed = MovieSeed::default();
        // s1 = (12345678 >> 16) & 0x7FFF = 188; s2 = ((188 * 0xC1C64E6D + 12345678) >> 16) & 0x7FFF.
        assert_eq!(seed.pick(1_000_000), 188);
        let s2 = ((188u32.wrapping_mul(0xC1C6_4E6D).wrapping_add(12_345_678)) >> 16) & 0x7FFF;
        assert_eq!(seed.pick(1_000_000), s2 as usize);
        // Five talk variants: every one is drawn, none always.
        let mut seed = MovieSeed::default();
        let mut seen = [0u32; 5];
        for _ in 0..500 {
            seen[seed.pick(5)] += 1;
        }
        assert!(seen.iter().all(|&n| (60..=140).contains(&n)), "{seen:?}");
        // Two libraries do not share a stream.
        let mut seeds = MovieSeeds::default();
        let a = seeds.pick("figure_hero_male", 1_000_000);
        let b = seeds.pick("figure_human", 1_000_000);
        assert_eq!(a, b);
    }

    /// 0x007DC050 -> 0x007DBE10: a looped movie draws its next variant when it has played to
    /// its end; a change of movie draws at once; a one-shot draws again when its job restarts.
    #[test]
    fn a_variant_is_drawn_when_the_movie_is_selected() {
        use ClipKind::{Hit, Talk};
        let lengths = [4.0f32, 2.0, 3.0];
        let mut next = 0usize;
        let mut picks = |n: usize| {
            next += 1;
            next % n
        };
        let mut choice = MovieChoice::default();
        let (v, t) = choice.step(
            Talk,
            3,
            10.0,
            0,
            true,
            |v| lengths[usize::from(v)],
            &mut picks,
        );
        assert_eq!((v, t), (1, 0.0));
        // Variant 1 is 2 s long: the same until 12 s, then the next.
        let (v, t) = choice.step(
            Talk,
            3,
            11.5,
            0,
            true,
            |v| lengths[usize::from(v)],
            &mut picks,
        );
        assert_eq!(v, 1);
        assert!((t - 1.5).abs() < 1e-6);
        let (v, t) = choice.step(
            Talk,
            3,
            12.0,
            0,
            true,
            |v| lengths[usize::from(v)],
            &mut picks,
        );
        assert_eq!((v, t), (2, 0.0));
        // Another movie is a new selection.
        let (v, _) = choice.step(
            Hit,
            3,
            12.1,
            5,
            false,
            |v| lengths[usize::from(v)],
            &mut picks,
        );
        assert_eq!(v, 0);
        // A one-shot keeps its variant through the job and draws again when it restarts.
        let (v, _) = choice.step(
            Hit,
            3,
            13.0,
            5,
            false,
            |v| lengths[usize::from(v)],
            &mut picks,
        );
        assert_eq!(v, 0);
        let (v, _) = choice.step(
            Hit,
            3,
            13.5,
            9,
            false,
            |v| lengths[usize::from(v)],
            &mut picks,
        );
        assert_eq!(v, 1);
    }

    #[test]
    fn directions_give_eight_headings() {
        assert_eq!(heading_of_direction(0), 0.0);
        assert!((heading_of_direction(6) - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert!((heading_of_direction(4).abs() - std::f32::consts::PI).abs() < 1e-6);
        assert!((heading_of_direction(7) - std::f32::consts::FRAC_PI_4).abs() < 1e-6);
    }

    /// The carried good picks the walk movie `0x007D9EC0` names (RENDER-01-20): log ->
    /// shoulder, fish -> the fisher's net movie, aria/lenya -> magic, everything else -> front.
    #[test]
    fn a_carried_good_picks_its_walk_movie() {
        use ClipKind::*;
        assert_eq!(carry_walk(0), None);
        assert_eq!(carry_walk(3), Some(CarryShoulder));
        assert_eq!(carry_walk(11), Some(CarryFish));
        assert_eq!(carry_walk(18), Some(CarryMagic));
        assert_eq!(carry_walk(19), Some(CarryMagic));
        for good in [2, 4, 6, 7, 9, 15, 16] {
            assert_eq!(carry_walk(good), Some(CarryFront), "good {good}");
        }
        // The carry movies are walk-group movies: they loop and use the walkcycle 1.4.
        for kind in [CarryFront, CarryShoulder, CarryMagic, CarryFish] {
            assert!(kind.loops(), "{kind:?}");
            assert!((kind.cycle_cells() - 1.4).abs() < 1e-6);
        }
        // The fish carry selects `kDrwAnimFish` (13), which no library registers: the pick falls
        // back to the walk group's default, the plain walk - not the human's `carryfishnet_full`
        // (that is job 99's movie, drawn as a walk job, never as a walk-group variant).
        for lib in [
            "figure_human",
            "figure_orc",
            "figure_troll",
            "figure_dwarf",
            "figure_elf",
            "figure_darkelf_worker",
        ] {
            let names = CarryFish.candidates_for(lib);
            assert!(
                !names.contains(&"carryfishnet_full"),
                "{lib}: the fish carry is not the job movie"
            );
            assert_eq!(names[0], "walk", "{lib}");
        }
        // The library lookup falls back to the plain walk, never to the idle.
        assert!(CarryShoulder.candidates().contains(&"walk"));
    }
}

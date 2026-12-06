// SPDX-License-Identifier: GPL-3.0-or-later
//! The job machine on the world: orders become chains, chains run jobs, jobs walk, strike and die
//! (`SF2-RULES-C-JOBS`, `SF2-WORLD-JOBS`).
//!
//! Where a rule is the original's it cites its address. Where the original's rule is not known
//! and OpenForce chooses (the steering around other figures and buildings, which path
//! the walk asks for, what an order does to the chains queued behind the running one) the item
//! says **OpenForce's own**; the owner's direction is that avoidance is OpenForce's own, not the
//! original's (`BACKLOG`, "Owner direction").

use std::collections::BTreeMap;

use sf2_data::layers::LayerStack;
use sf2_data::UnitBase;
use sf2_map::terrain::CELL_SIZE;

use crate::chain::{Chain, ChainKind, FigureJobs, JobEvent, Motion, Phase};
use crate::combat::{AttackEntry, Difficulty, StrikeOptions, TypeNames};
use crate::grid::{NODE_FREE, NODE_NEAR_BLOCKED};
use crate::job::DEFAULT_WALK_TYPE;
use crate::job::{speed_factor, Cancel, DeathFlags, GameValues, Job, JobKind, JobResult};
use crate::path::{Node, PathOutcome, RequestId};
use crate::ranged::RangedAttack;
use crate::world::{EntityClass, EntityId, UnitRef, World};

/// How far a melee attacker may stand from its target's cylinder surface: 3 world units, 8 for a
/// figure with flag `+0xc4` bit 0 (`src: 0x0082CFC0 [decomp]`, `SF2-RULES-C-JOBS`). The unit of
/// the number and the reach test's exact shape (centre or surface distance) were not read:
/// OpenForce measures the gap between the two cylinders' surfaces in world units. `conf: low`.
pub const MELEE_REACH: f32 = 3.0;
/// The reach of a figure with the long-reach flag.
pub const LONG_REACH: f32 = 8.0;
/// The cylinder radius of a figure whose unit has an unmapped size class (`src: 0x0071E620`).
pub const DEFAULT_RADIUS: f32 = 1.0;
/// The radius OpenForce gives every building as a steering obstacle. The record's radius is
/// **open** (`SF2-PATH-OPEN`: two plausible fields); this is a stand-in, **OpenForce's own**.
pub const BUILDING_RADIUS: f32 = 2.5;
/// One path node in world units: half a cell (`SF2-WORLD-NODES`).
pub const NODE_SIZE: f32 = CELL_SIZE / 2.0;

/// Ticks a figure may wait for a path before it gives up (the scheduler answers within a few).
const MAX_WAIT: u32 = 600;
/// Ticks of no progress after which a walk gives up (steering into a wall of figures).
const MAX_STUCK: u32 = 50;
/// A followed target must move this far before the approach asks for a new path.
const REPATH_DISTANCE: f32 = 1.5;
/// The fewest ticks between two path requests of one approach.
const REPATH_TICKS: u64 = 10;
/// How far, in nodes, a start or goal may be moved to find a node the figure may stand on.
const SNAP_RADIUS: u32 = 6;

/// A figure's own parameters for the job machine.
#[derive(Debug, Clone, PartialEq)]
pub struct FigureParams {
    /// The die and corpse flags.
    pub death: DeathFlags,
    /// The walk type's name (`gdbasevalues.xml`).
    pub walk: String,
    /// Riding: attack durations x 0.8.
    pub riding: bool,
    /// The slow effect, in percent.
    pub slow: f32,
    /// The long-reach flag (`+0xc4` bit 0).
    pub long_reach: bool,
}

impl Default for FigureParams {
    fn default() -> Self {
        Self {
            death: DeathFlags::default(),
            walk: DEFAULT_WALK_TYPE.to_owned(),
            riding: false,
            slow: 0.0,
            long_reach: false,
        }
    }
}

/// All job state of a world.
#[derive(Debug, Clone)]
pub struct JobSystem {
    pub(crate) figures: BTreeMap<u32, FigureJobs>,
    pub(crate) attacks: BTreeMap<u32, AttackEntry>,
    /// The ranged attack of a figure that has one (`SF2-RULES-D-RANGED`).
    pub(crate) ranged: BTreeMap<u32, RangedAttack>,
    radii: BTreeMap<u32, f32>,
    params: BTreeMap<u32, FigureParams>,
    pub(crate) events: Vec<JobEvent>,
    /// Figures whose health reached 0 since the last tick, oldest first.
    deaths: Vec<EntityId>,
    pub(crate) values: GameValues,
    pub(crate) names: TypeNames,
    pub(crate) difficulty: Difficulty,
    single_player: bool,
}

impl JobSystem {
    pub(crate) fn new() -> Self {
        Self {
            figures: BTreeMap::new(),
            attacks: BTreeMap::new(),
            ranged: BTreeMap::new(),
            radii: BTreeMap::new(),
            params: BTreeMap::new(),
            events: Vec::new(),
            deaths: Vec::new(),
            values: GameValues::shipped(),
            names: TypeNames::default(),
            difficulty: Difficulty::default(),
            // The main game object's mode is 1, single player, at construction
            // (`SF2-RULES-C-DIFFSTORE`).
            single_player: true,
        }
    }

    /// Learn what a unit record gives the job machine: the first melee attack and the cylinder
    /// radius of the size class (`src: 0x0071E620 [decomp]`).
    pub(crate) fn register(&mut self, stack: &LayerStack, id: EntityId, unit: UnitRef) {
        let Some(chunk) = unit.chunk() else { return };
        let Some(resolved) = stack.get(chunk, unit.id) else {
            return;
        };
        self.register_record(id, resolved.record);
    }

    /// [`Self::register`] for a unit record the caller already holds (the economy keeps the RTS
    /// unit records it trains from, so a unit can be built while the world runs without the stack).
    pub(crate) fn register_record(&mut self, id: EntityId, record: &sf2_data::Record) {
        let list = AttackEntry::list_of(record);
        if let Some(melee) = AttackEntry::first_melee(&list, true) {
            self.attacks.insert(id.0, melee.clone());
        }
        if let Some(ranged) = RangedAttack::first_of(record) {
            self.ranged.insert(id.0, ranged);
        }
        if let Some(base) = UnitBase::of(record) {
            self.radii.insert(
                id.0,
                base.size_class().map_or(DEFAULT_RADIUS, radius_of_class),
            );
        }
    }

    pub(crate) fn note_death(&mut self, id: EntityId) {
        self.deaths.push(id);
    }

    /// A figure rebuilt from another entity attacks, collides and moves as that one did.
    fn copy_registration(&mut self, from: u32, to: u32) {
        if let Some(attack) = self.attacks.get(&from).cloned() {
            self.attacks.insert(to, attack);
        }
        if let Some(ranged) = self.ranged.get(&from).cloned() {
            self.ranged.insert(to, ranged);
        }
        if let Some(radius) = self.radii.get(&from).copied() {
            self.radii.insert(to, radius);
        }
        if let Some(params) = self.params.get(&from).cloned() {
            self.params.insert(to, params);
        }
    }

    pub(crate) fn digest(&self) -> impl Iterator<Item = (u32, u64)> + '_ {
        self.figures.iter().map(|(id, fj)| (*id, fj.digest()))
    }
}

/// The cylinder radius of a size class: 1 -> 0.6, 2 -> 1.2, 3 -> 1.6, anything else 1.0
/// (`src: 0x0071E620 [decomp]`, `SF2-PATH-COLLIDE-SIZE`).
#[must_use]
pub fn radius_of_class(class: u8) -> f32 {
    match class {
        1 => 0.6,
        2 => 1.2,
        3 => 1.6,
        _ => DEFAULT_RADIUS,
    }
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl World {
    // ---- reading ------------------------------------------------------------------------------

    /// The kinds of the figure's chains, running one first. Empty for a figure the machine has
    /// not touched (it is idle by definition) and for a figure that has left the world.
    #[must_use]
    pub fn chains_of(&self, id: EntityId) -> Vec<crate::chain::ChainTag> {
        self.jobs.figures.get(&id.0).map_or_else(Vec::new, |fj| {
            fj.chains.iter().map(|c| c.kind.tag()).collect()
        })
    }

    /// The kind of the job the figure runs now.
    #[must_use]
    pub fn running_job(&self, id: EntityId) -> Option<JobKind> {
        self.jobs.figures.get(&id.0)?.running_job()
    }

    /// The chain the figure runs now, with its job: what a renderer reads to pick an animation.
    /// `None` for a figure the machine has not touched (it is idle by definition) and for one that
    /// has left the world.
    #[must_use]
    pub fn running_chain(&self, id: EntityId) -> Option<crate::chain::Chain> {
        self.jobs.figures.get(&id.0)?.front().copied()
    }

    /// Is the figure fighting: running an attack on a living figure, walking into reach included
    /// (`SF2-SCRIPT-CMD-FIGUREISFIGHTING`)?
    #[must_use]
    pub fn is_fighting(&self, id: EntityId) -> bool {
        match self.running_chain(id).map(|chain| chain.kind) {
            Some(
                crate::chain::ChainKind::AttackMelee { target }
                | crate::chain::ChainKind::AttackRanged { target },
            ) => self.entity(target).is_some_and(|e| e.alive),
            _ => false,
        }
    }

    /// How far the figure's death has gone: `Alive` for a figure the machine never saw die.
    #[must_use]
    pub fn figure_phase(&self, id: EntityId) -> Phase {
        self.jobs
            .figures
            .get(&id.0)
            .map_or(Phase::Alive, |fj| fj.phase)
    }

    /// Everything the job machine reported since the last call, oldest first.
    pub fn take_job_events(&mut self) -> Vec<JobEvent> {
        std::mem::take(&mut self.jobs.events)
    }

    /// The figure's cylinder radius (`SF2-PATH-COLLIDE-SIZE`); a building answers
    /// [`BUILDING_RADIUS`].
    #[must_use]
    pub fn figure_radius(&self, id: EntityId) -> f32 {
        if let Some(radius) = self.jobs.radii.get(&id.0) {
            return *radius;
        }
        if self
            .entity(id)
            .is_some_and(|e| e.class == EntityClass::Building)
        {
            BUILDING_RADIUS
        } else {
            DEFAULT_RADIUS
        }
    }

    // ---- setting ------------------------------------------------------------------------------

    /// Give a figure its melee attack (a figure built from a unit record has it already).
    pub fn attach_attack(&mut self, id: EntityId, attack: AttackEntry) {
        // An explicit melee attack replaces whatever the figure shot with before.
        self.jobs.ranged.remove(&id.0);
        self.jobs.attacks.insert(id.0, attack);
    }

    /// Set a figure's cylinder radius (a figure built from a unit record has it already).
    pub fn set_figure_radius(&mut self, id: EntityId, radius: f32) {
        self.jobs.radii.insert(id.0, radius);
    }

    /// Set a figure's job parameters (die flags, walk type, riding, slow).
    pub fn set_figure_params(&mut self, id: EntityId, params: FigureParams) {
        self.jobs.params.insert(id.0, params);
    }

    /// Replace the numbers read from `gdbasevalues.xml`.
    pub fn set_game_values(&mut self, values: GameValues) {
        self.jobs.values = values;
    }

    /// The numbers the job machine runs on.
    #[must_use]
    pub fn game_values(&self) -> &GameValues {
        &self.jobs.values
    }

    /// Name the damage types for the hooks of a blow (`SF2-WORLD-COMBAT`).
    pub fn set_type_names(&mut self, names: TypeNames) {
        self.jobs.names = names;
    }

    /// The global difficulty a blow reads (`SF2-RULES-A-DIFF`).
    pub fn set_difficulty(&mut self, difficulty: Difficulty) {
        self.jobs.difficulty = difficulty;
    }

    /// Single player or not: it picks the length of a class 3 corpse (`SF2-RULES-C-JOBS`).
    pub fn set_single_player(&mut self, single_player: bool) {
        self.jobs.single_player = single_player;
    }

    pub(crate) fn params_of(&self, id: EntityId) -> FigureParams {
        self.jobs.params.get(&id.0).cloned().unwrap_or_default()
    }

    /// Single player or not.
    #[must_use]
    pub fn single_player(&self) -> bool {
        self.jobs.single_player
    }

    /// Is the figure's death still waiting for the next tick to start its die chain?
    pub(crate) fn death_pending(&self, id: EntityId) -> bool {
        self.jobs.deaths.contains(&id)
    }

    /// Drop what is left of a dead figure's die chain: it has left the world.
    pub(crate) fn end_death(&mut self, id: EntityId) {
        self.jobs.deaths.retain(|dead| *dead != id);
        let fj = self.jobs.figures.entry(id.0).or_default();
        fj.phase = Phase::Gone;
        fj.chains.clear();
        fj.motion = None;
        let tick = self.tick;
        self.jobs
            .events
            .push(JobEvent::Removed { tick, entity: id });
    }

    pub(crate) fn copy_job_registration(&mut self, from: EntityId, to: EntityId) {
        self.jobs.copy_registration(from.0, to.0);
    }

    /// The die flags of a figure. The class word `+0xdc` is 2 for a hero's figure and 3 for the
    /// avatar's (`SF2-HEROES-C-CORPSE`); a figure given a class keeps it.
    fn death_flags(&self, id: EntityId) -> DeathFlags {
        let mut flags = self.params_of(id).death;
        if flags.class == 0 {
            flags.class = match self.entity(id).and_then(|e| e.unit).map(|u| u.category) {
                Some(crate::xp::HERO_CATEGORY) => 2,
                Some(crate::campaign::AVATAR_CATEGORY) => 3,
                _ => 0,
            };
        }
        flags
    }

    // ---- orders -------------------------------------------------------------------------------

    pub(crate) fn is_live_figure(&self, id: EntityId) -> bool {
        self.entity(id)
            .is_some_and(|e| e.class == EntityClass::Figure && e.alive)
    }

    /// A thing may be hit when it is a living figure with stats or a living building with health,
    /// and not the attacker itself.
    fn attackable(&self, attacker: EntityId, target: EntityId) -> bool {
        attacker != target
            && ((self.is_live_figure(target)
                && self.entity(target).is_some_and(|e| e.stats.is_some()))
                || self.building_health(target).is_some())
    }

    pub(crate) fn order_goto(&mut self, id: EntityId, dest: [f32; 2]) {
        if !self.is_live_figure(id) || self.is_frozen(id) {
            return;
        }
        self.with_jobs(id, |world, fj| {
            world.add_chain(id, fj, ChainKind::Goto { dest }, Cancel::Soft);
        });
    }

    pub(crate) fn order_attack(&mut self, id: EntityId, target: EntityId) {
        if !self.is_live_figure(id) || self.is_frozen(id) || !self.attackable(id, target) {
            return;
        }
        // A figure with a ranged entry shoots (`primary_attack`); one with only a melee entry
        // walks up and strikes; one with neither cannot attack.
        let kind = if self.jobs.ranged.contains_key(&id.0) {
            ChainKind::AttackRanged { target }
        } else if self.jobs.attacks.contains_key(&id.0) {
            ChainKind::AttackMelee { target }
        } else {
            return;
        };
        self.with_jobs(id, |world, fj| {
            world.add_chain(id, fj, kind, Cancel::Soft);
        });
    }

    /// Stop: drop everything queued and cancel the running chain hard. The original's command
    /// set has no such order at this level (a chain is cancelled by the chain that replaces it,
    /// `SF2-RULES-C-JOBS`); this is **OpenForce's own** name for "hard-cancel, back to idle".
    pub(crate) fn order_stop(&mut self, id: EntityId) {
        if !self.is_live_figure(id) || self.is_frozen(id) {
            return;
        }
        // A stop ends the figure's follow order too, as it ends its job (`SF2-WORLD-FOLLOW`).
        self.stop_follow(id);
        self.with_jobs(id, |world, fj| {
            fj.chains.truncate(1);
            world.cancel_front(id, fj, Cancel::Hard);
        });
    }

    // ---- the manager --------------------------------------------------------------------------

    /// Run `f` on the figure's job state, taken out of the world for the call so the state and
    /// the world can both be changed. A figure the machine has not seen starts idle.
    pub(crate) fn with_jobs<R>(
        &mut self,
        id: EntityId,
        f: impl FnOnce(&mut World, &mut FigureJobs) -> R,
    ) -> R {
        let mut fj = self.jobs.figures.remove(&id.0).unwrap_or_default();
        if fj.chains.first().is_some_and(|c| !c.attached) {
            self.start_front(id, &mut fj);
        }
        let result = f(self, &mut fj);
        self.jobs.figures.insert(id.0, fj);
        result
    }

    pub(crate) fn add_chain(
        &mut self,
        id: EntityId,
        fj: &mut FigureJobs,
        kind: ChainKind,
        cancel: Cancel,
    ) {
        if fj.add_chain(kind) {
            self.cancel_front(id, fj, cancel);
        }
    }

    /// Ask the running chain to stop (`src: 0x0082E8A0` [decomp]; chain virtuals 8 and 9). A die
    /// chain is not cancelled: death is final. A melee job that has already struck runs to its end
    /// on a soft cancel; every other job is dropped at once (result 2).
    fn cancel_front(&mut self, id: EntityId, fj: &mut FigureJobs, cancel: Cancel) {
        let Some(front) = fj.chains.first_mut() else {
            return;
        };
        if front.kind == ChainKind::Die {
            return;
        }
        front.cancelled = true;
        let Some(job) = front.job else {
            self.finish_front(id, fj, JobResult::Aborted, 0);
            return;
        };
        let abort_now = !(job.kind == JobKind::HitMelee && cancel == Cancel::Soft && job.blow_done);
        if abort_now {
            if let Some(front) = fj.chains.first_mut() {
                front.job = None;
            }
            fj.motion = None;
            self.job_ended(id, fj, job.kind, JobResult::Aborted);
        }
    }

    /// Start the chain at index 0: attach it, or restart it (`src: 0x0082E990` [decomp]).
    fn start_front(&mut self, id: EntityId, fj: &mut FigureJobs) {
        if fj.chains.is_empty() {
            fj.chains.push(Chain::new(ChainKind::Idle));
        }
        if let Some(front) = fj.chains.first_mut() {
            front.attached = true;
            front.suspended = false;
        }
        self.begin_job(id, fj);
    }

    /// The chain's next job (the chain's `setCurrentJob`).
    fn begin_job(&mut self, id: EntityId, fj: &mut FigureJobs) {
        let now = self.tick;
        let Some(kind) = fj.chains.first().map(|c| c.kind) else {
            return;
        };
        match kind {
            ChainKind::Idle => self.set_job(fj, Job::idle(now)),
            ChainKind::Die => {
                let ticks = self.params_of(id).death.die_ticks();
                self.set_job(fj, Job::timed(JobKind::Die, now, ticks));
            }
            ChainKind::Goto { dest } => match self.new_motion(id, dest, None) {
                Some(motion) => {
                    fj.motion = Some(motion);
                    self.set_job(fj, Job::goto(now));
                }
                None => self.finish_front(id, fj, JobResult::TargetLost, 3),
            },
            ChainKind::AttackMelee { target } => self.next_attack_job(id, fj, target),
            ChainKind::AttackRanged { target } => self.next_ranged_job(id, fj, target),
            ChainKind::RangedSpecial { target, .. } => {
                // The command's start creates the draw job itself; a chain that reaches here
                // without one (a save from the tick between the two) starts it without a walk.
                match self.jobs.ranged.get(&id.0).cloned() {
                    Some(ranged) if self.attackable(id, target) => {
                        self.start_ranged_draw(id, fj, &ranged);
                    }
                    _ => self.finish_front(id, fj, JobResult::TargetLost, 3),
                }
            }
            ChainKind::Cast { spell, target } => self.next_cast_job(id, fj, spell, target),
        }
    }

    /// The ranged chain's first job (`src: 0x0086BA50` [decomp]): the draw when the target is in
    /// range, a walk toward it otherwise, a finish with result 3 when it cannot be attacked.
    fn next_ranged_job(&mut self, id: EntityId, fj: &mut FigureJobs, target: EntityId) {
        let Some(ranged) = self.jobs.ranged.get(&id.0).cloned() else {
            self.finish_front(id, fj, JobResult::TargetLost, 3);
            return;
        };
        if !self.attackable(id, target) {
            self.finish_front(id, fj, JobResult::TargetLost, 3);
            return;
        }
        if self.in_ranged_range(id, target, &ranged) {
            self.start_ranged_draw(id, fj, &ranged);
            return;
        }
        let Some(at) = self.xz(target) else {
            self.finish_front(id, fj, JobResult::TargetLost, 3);
            return;
        };
        match self.new_motion(id, at, Some(target)) {
            Some(mut motion) => {
                motion.range = Some(ranged);
                fj.motion = Some(motion);
                let now = self.tick;
                self.set_job(fj, Job::goto(now));
            }
            None => self.finish_front(id, fj, JobResult::TargetLost, 3),
        }
    }

    /// Create the draw job (`CGdJobHitTargetRanged1`, `src: 0x008900F0` [decomp]).
    pub(crate) fn start_ranged_draw(
        &mut self,
        id: EntityId,
        fj: &mut FigureJobs,
        ranged: &RangedAttack,
    ) {
        let (draw, _) = self.ranged_job_lengths(id, ranged);
        let now = self.tick;
        self.set_job(fj, Job::timed(JobKind::HitRanged1, now, draw));
    }

    /// Create the follow-through job (`CGdJobHitTargetRanged2`, `src: 0x00891B40` [decomp]).
    fn start_ranged_follow(&mut self, id: EntityId, fj: &mut FigureJobs, ranged: &RangedAttack) {
        let (_, follow) = self.ranged_job_lengths(id, ranged);
        let now = self.tick;
        self.set_job(fj, Job::timed(JobKind::HitRanged2, now, follow));
    }

    pub(crate) fn set_job(&mut self, fj: &mut FigureJobs, job: Job) {
        if let Some(front) = fj.chains.first_mut() {
            front.job = Some(job);
        }
    }

    /// The melee chain's next job (`src: 0x0086CB80` [decomp]): the hit job when the target is in
    /// reach, a walk toward it otherwise, and a finish with result 3 when it cannot be attacked.
    fn next_attack_job(&mut self, id: EntityId, fj: &mut FigureJobs, target: EntityId) {
        if !self.attackable(id, target) {
            self.finish_front(id, fj, JobResult::TargetLost, 3);
            return;
        }
        if self.in_reach(id, target) {
            self.start_hit(id, fj);
            return;
        }
        let Some(at) = self.xz(target) else {
            self.finish_front(id, fj, JobResult::TargetLost, 3);
            return;
        };
        match self.new_motion(id, at, Some(target)) {
            Some(motion) => {
                fj.motion = Some(motion);
                let now = self.tick;
                self.set_job(fj, Job::goto(now));
            }
            None => self.finish_front(id, fj, JobResult::TargetLost, 3),
        }
    }

    /// Create the melee hit job from the figure's first melee entry (`src: 0x0088ED20 [decomp]`).
    fn start_hit(&mut self, id: EntityId, fj: &mut FigureJobs) {
        let Some(entry) = self.jobs.attacks.get(&id.0).cloned() else {
            self.finish_front(id, fj, JobResult::TargetLost, 3);
            return;
        };
        let params = self.params_of(id);
        let factor = self
            .entity(id)
            .and_then(|e| e.stats.as_ref())
            .map_or(1.0, |stats| speed_factor(stats, params.riding, params.slow));
        let now = self.tick;
        self.set_job(fj, Job::melee(now, entry.duration_ms, factor));
    }

    /// The chain's `jobEnded(result)`, per chain kind (`SF2-RULES-C-JOBS`).
    fn job_ended(&mut self, id: EntityId, fj: &mut FigureJobs, kind: JobKind, result: JobResult) {
        let Some(chain) = fj.chains.first().copied() else {
            return;
        };
        match chain.kind {
            ChainKind::Idle => {
                if result == JobResult::Done && !chain.cancelled {
                    self.begin_job(id, fj);
                } else {
                    self.finish_front(id, fj, JobResult::Aborted, 0);
                }
            }
            ChainKind::Goto { .. } => {
                let result = if chain.cancelled {
                    JobResult::Aborted
                } else {
                    result
                };
                let code = if result.is_failure() {
                    result.code()
                } else {
                    0
                };
                self.finish_front(id, fj, result, code);
            }
            ChainKind::Die => self.die_job_ended(id, fj, kind),
            ChainKind::Cast { spell, target } => {
                self.cast_job_ended(id, fj, kind, result, spell, target);
            }
            ChainKind::AttackMelee { target } => {
                if chain.cancelled {
                    self.finish_front(id, fj, JobResult::Aborted, 0);
                    return;
                }
                match (kind, result) {
                    (JobKind::Goto, JobResult::Done) => {
                        if self.attackable(id, target) && self.in_reach(id, target) {
                            self.start_hit(id, fj);
                        } else {
                            self.finish_front(id, fj, JobResult::Done, 1);
                        }
                    }
                    (JobKind::HitMelee, JobResult::Done) => {
                        self.finish_front(id, fj, JobResult::Done, 1);
                    }
                    (_, failure) if failure.is_failure() => {
                        self.finish_front(id, fj, JobResult::Aborted, failure.code());
                    }
                    _ => self.finish_front(id, fj, JobResult::Aborted, 0),
                }
            }
            ChainKind::AttackRanged { target } => {
                if chain.cancelled {
                    self.finish_front(id, fj, JobResult::Aborted, 0);
                    return;
                }
                let ranged = self.jobs.ranged.get(&id.0).cloned();
                match (kind, result, ranged) {
                    // The walk ended: shoot if the target is still in range, else the AI is told
                    // (code 1) and decides again (`src: 0x0086BDD0` [decomp]).
                    (JobKind::Goto, JobResult::Done, Some(ranged)) => {
                        if self.attackable(id, target) && self.in_ranged_range(id, target, &ranged)
                        {
                            self.start_ranged_draw(id, fj, &ranged);
                        } else {
                            self.finish_front(id, fj, JobResult::Done, 1);
                        }
                    }
                    // The draw ended and launched: the follow-through, whatever became of the
                    // target (the original asks nothing of it here).
                    (JobKind::HitRanged1, JobResult::Done, Some(ranged)) => {
                        self.start_ranged_follow(id, fj, &ranged);
                    }
                    (JobKind::HitRanged2, JobResult::Done, _) => {
                        self.finish_front(id, fj, JobResult::Done, 1);
                    }
                    (_, failure, _) if failure.is_failure() => {
                        self.finish_front(id, fj, JobResult::Aborted, failure.code());
                    }
                    _ => self.finish_front(id, fj, JobResult::Aborted, 0),
                }
            }
            // A ranged command's chain: the draw and the follow-through, with no walk
            // (`src: 0x0083E800`; its job end is the ordinary ranged chain's).
            ChainKind::RangedSpecial { .. } => {
                if chain.cancelled {
                    self.finish_front(id, fj, JobResult::Aborted, 0);
                    return;
                }
                let ranged = self.jobs.ranged.get(&id.0).cloned();
                match (kind, result, ranged) {
                    (JobKind::HitRanged1, JobResult::Done, Some(ranged)) => {
                        self.start_ranged_follow(id, fj, &ranged);
                    }
                    (JobKind::HitRanged2, JobResult::Done, _) => {
                        self.finish_front(id, fj, JobResult::Done, 1);
                    }
                    (_, failure, _) if failure.is_failure() => {
                        self.finish_front(id, fj, JobResult::Aborted, failure.code());
                    }
                    _ => self.finish_front(id, fj, JobResult::Aborted, 0),
                }
            }
        }
    }

    /// The chain ends: it leaves the queue and the next one starts (`finish`, `src: 0x0082E990`).
    pub(crate) fn finish_front(
        &mut self,
        id: EntityId,
        fj: &mut FigureJobs,
        result: JobResult,
        ai_code: u8,
    ) {
        fj.motion = None;
        let tick = self.tick;
        if let Some(chain) = fj.remove_front() {
            self.jobs.events.push(JobEvent::ChainEnded {
                tick,
                entity: id,
                chain: chain.kind.tag(),
                result,
                ai_code,
            });
        }
        self.start_front(id, fj);
    }

    // ---- death --------------------------------------------------------------------------------

    /// A figure at 0 health begins its die chain: whatever it was doing stops at once
    /// (`SF2-RULES-C-JOBS`: the die chain is added with the interrupt flag).
    fn begin_death(&mut self, id: EntityId) {
        let tick = self.tick;
        let mut fj = self.jobs.figures.remove(&id.0).unwrap_or_default();
        if let Some(front) = fj.chains.first().copied() {
            if front.attached && front.kind != ChainKind::Die && front.kind != ChainKind::Idle {
                self.jobs.events.push(JobEvent::ChainEnded {
                    tick,
                    entity: id,
                    chain: front.kind.tag(),
                    result: JobResult::Aborted,
                    ai_code: 0,
                });
            }
        }
        fj.chains = vec![Chain::new(ChainKind::Die)];
        fj.motion = None;
        fj.phase = Phase::Dying;
        self.jobs.events.push(JobEvent::Died { tick, entity: id });
        self.start_front(id, &mut fj);
        self.jobs.figures.insert(id.0, fj);
    }

    /// The die job or the rot job ended (`src: 0x00877B10`, `0x008C41D0` [decomp]).
    fn die_job_ended(&mut self, id: EntityId, fj: &mut FigureJobs, kind: JobKind) {
        let now = self.tick;
        let flags = self.death_flags(id);
        if kind == JobKind::Die && !flags.leaves_no_corpse() {
            let end = flags
                .rot_delay(self.jobs.single_player, &self.jobs.values)
                .map_or(u64::MAX, |delay| now + delay);
            fj.phase = Phase::Corpse;
            self.set_job(
                fj,
                Job {
                    kind: JobKind::CorpseRot,
                    start: now,
                    end,
                    blow: None,
                    blow_done: false,
                },
            );
            return;
        }
        fj.phase = Phase::Gone;
        fj.chains.clear();
        self.set_tag(id, None);
        self.jobs.events.push(JobEvent::Removed {
            tick: now,
            entity: id,
        });
    }

    // ---- the tick -----------------------------------------------------------------------------

    /// Run every figure's running job one tick (called by [`World::step`] after the commands and
    /// the path scheduler).
    pub(crate) fn step_jobs(&mut self) {
        for id in std::mem::take(&mut self.jobs.deaths) {
            let started = self
                .jobs
                .figures
                .get(&id.0)
                .is_some_and(|fj| fj.phase != Phase::Alive);
            if !started
                && self
                    .entity(id)
                    .is_some_and(|e| e.class == EntityClass::Figure)
            {
                self.begin_death(id);
            }
        }
        let ids: Vec<u32> = self.jobs.figures.keys().copied().collect();
        for raw in ids {
            let id = EntityId(raw);
            let Some(mut fj) = self.jobs.figures.remove(&raw) else {
                continue;
            };
            if fj.phase != Phase::Gone {
                if self.is_frozen(id) {
                    // The chain freeze job (`CGdJobChainFreeze`, `src: 0x008C9120`) holds the
                    // figure's chain: the running job's clock stands still until the freeze ends.
                    Self::pause_job(&mut fj);
                } else {
                    self.run_job(id, &mut fj);
                }
            }
            self.jobs.figures.insert(raw, fj);
        }
    }

    /// The chain freeze holds every step of the running job for one tick
    /// (`src: 0x008C9120`: the freeze job reschedules itself until its end step).
    fn pause_job(fj: &mut FigureJobs) {
        if let Some(job) = fj.chains.first_mut().and_then(|c| c.job.as_mut()) {
            job.start += 1;
            if job.end != u64::MAX {
                job.end = job.end.saturating_add(1);
            }
            if let Some(blow) = job.blow.as_mut() {
                *blow += 1;
            }
        }
    }

    fn run_job(&mut self, id: EntityId, fj: &mut FigureJobs) {
        let now = self.tick;
        let Some(job) = fj.chains.first().and_then(|c| c.job) else {
            return;
        };
        match job.kind {
            JobKind::Goto => {
                if let Some(result) = self.motion_step(id, fj) {
                    self.end_running_job(id, fj, job.kind, result);
                }
            }
            JobKind::HitMelee => {
                if job.blow.is_some_and(|at| !job.blow_done && now >= at) {
                    self.do_blow(id, fj, job);
                }
                if now >= job.end {
                    self.end_running_job(id, fj, job.kind, JobResult::Done);
                }
            }
            JobKind::HitRanged1 => {
                if now >= job.end {
                    self.launch_from_chain(id, fj);
                    self.end_running_job(id, fj, job.kind, JobResult::Done);
                }
            }
            JobKind::Idle
            | JobKind::HitRanged2
            | JobKind::Die
            | JobKind::CorpseRot
            | JobKind::Cast
            | JobKind::CastResolve
            | JobKind::InstantCast
            | JobKind::Evisceration => {
                if now >= job.end {
                    self.end_running_job(id, fj, job.kind, JobResult::Done);
                }
            }
        }
    }

    fn end_running_job(
        &mut self,
        id: EntityId,
        fj: &mut FigureJobs,
        kind: JobKind,
        result: JobResult,
    ) {
        if let Some(front) = fj.chains.first_mut() {
            front.job = None;
        }
        fj.motion = None;
        self.job_ended(id, fj, kind, result);
    }

    /// Step 3 of the hit job: the blow lands through [`World::strike`] (`src: 0x0088F500`,
    /// `SF2-RULES-A-HIT`..`-A-AREA`) and the job is marked as having struck.
    fn do_blow(&mut self, id: EntityId, fj: &mut FigureJobs, job: Job) {
        if let Some(front) = fj.chains.first_mut() {
            if let Some(running) = front.job.as_mut() {
                running.blow_done = true;
            }
        }
        // A melee special's job strikes with its raised entry and without a hit roll
        // (`SF2-RULES-E-SPECIAL`).
        let (target, entry, special) = match fj.chains.first().map(|c| c.kind) {
            Some(ChainKind::AttackMelee { target }) => {
                (target, self.jobs.attacks.get(&id.0).cloned(), None)
            }
            Some(ChainKind::Cast {
                spell,
                target: crate::spells::CastTarget::Figure(target),
            }) => (target, self.take_special(id, spell), Some(spell)),
            _ => return,
        };
        let Some(entry) = entry else {
            return;
        };
        if self.building_health(target).is_some() {
            self.blow_on_building(id, target, &entry, job);
            return;
        }
        let names = self.jobs.names.clone();
        let options = StrikeOptions {
            ignore_hit_chance: special.is_some(),
            difficulty: self.jobs.difficulty,
        };
        let tick = self.tick;
        let strike = self.strike(id, target, &entry, &names, options);
        if let (Some(spell), Some(s)) = (special, &strike) {
            self.spells.events.push(crate::spells::SpellEvent::Damaged {
                tick,
                caster: id,
                spell,
                target,
                amount: -s.health_change,
                killed: s.killed,
            });
            // The melee job's follow-up handler (`src: 0x0088E510`, `SF2-RULES-E-MELEE`) reaches
            // every figure the blow hit: the command's effect class is started on and applied to
            // it (`src: 0x0088F500`, `0x0088E4B0`, `spells::melee_fx`).
            if s.hit {
                if let Some(follow) = crate::melee::follow_up_of(spell) {
                    self.spells
                        .events
                        .push(crate::spells::SpellEvent::FollowUp {
                            tick,
                            caster: id,
                            spell: follow,
                            target,
                        });
                }
                self.apply_melee_fx(id, spell, target);
            }
        }
        let (hit, damage, killed) =
            strike.map_or((false, 0.0, false), |s| (s.hit, -s.health_change, s.killed));
        self.jobs.events.push(JobEvent::Blow {
            tick,
            job_start: job.start,
            attacker: id,
            victim: target,
            hit,
            damage,
            killed,
        });
    }

    /// A melee blow on a building (`src: 0x0088F500 [decomp]`, the building branch): no hit
    /// roll, the whole armour off the physical entries, no pierce.
    fn blow_on_building(&mut self, id: EntityId, target: EntityId, entry: &AttackEntry, job: Job) {
        let damage = self
            .strike_building(Some(id), target, entry, 0.0)
            .unwrap_or(0.0);
        let killed = self.entity(target).is_some_and(|e| !e.alive);
        let tick = self.tick;
        self.jobs.events.push(JobEvent::Blow {
            tick,
            job_start: job.start,
            attacker: id,
            victim: target,
            hit: true,
            damage,
            killed,
        });
    }

    /// Step 1 of the draw job (`src: 0x00890720` -> `0x008903A0` [decomp]): the projectile leaves
    /// the shooter for the chain's target.
    fn launch_from_chain(&mut self, id: EntityId, fj: &FigureJobs) {
        let target = match fj.chains.first().map(|c| c.kind) {
            Some(ChainKind::AttackRanged { target })
            | Some(ChainKind::RangedSpecial { target, .. }) => target,
            _ => return,
        };
        let Some(entry) = self.jobs.ranged.get(&id.0).map(|r| r.entry.clone()) else {
            return;
        };
        self.launch_arrow(id, target, &entry);
    }

    // ---- geometry -----------------------------------------------------------------------------

    pub(crate) fn xz(&self, id: EntityId) -> Option<[f32; 2]> {
        let e = self.entity(id)?;
        Some([e.position[0], e.position[2]])
    }

    /// The gap between two figures' cylinders, surface to surface, in world units.
    #[must_use]
    pub fn gap(&self, a: EntityId, b: EntityId) -> Option<f32> {
        Some(distance(self.xz(a)?, self.xz(b)?) - self.figure_radius(a) - self.figure_radius(b))
    }

    pub(crate) fn in_reach(&self, attacker: EntityId, target: EntityId) -> bool {
        let reach = if self.params_of(attacker).long_reach {
            LONG_REACH
        } else {
            MELEE_REACH
        };
        self.gap(attacker, target).is_some_and(|gap| gap <= reach)
    }

    fn set_xz(&mut self, id: EntityId, at: [f32; 2]) {
        let ground = self.height_at(at[0], at[1]);
        if let Some(e) = self.entity_mut(id) {
            e.position[0] = at[0];
            e.position[2] = at[1];
            if let Some(height) = ground {
                e.ground = Some(height);
                e.position[1] = height + e.offset;
            }
        }
    }

    pub(crate) fn node_at(&self, at: [f32; 2]) -> Option<Node> {
        if at[0] < 0.0 || at[1] < 0.0 {
            return None;
        }
        let node = ((at[0] / NODE_SIZE) as u32, (at[1] / NODE_SIZE) as u32);
        (node.0 < self.nodes.width() && node.1 < self.nodes.height()).then_some(node)
    }

    fn node_centre(node: Node) -> [f32; 2] {
        [
            (node.0 as f32 + 0.5) * NODE_SIZE,
            (node.1 as f32 + 0.5) * NODE_SIZE,
        ]
    }

    /// The least node state a figure of this radius may stand on: a figure wider than a node needs
    /// a node with no blocked neighbour (**OpenForce's own** clearance rule; the engine's is open,
    /// `SF2-WORLD-NODES`).
    fn min_state(radius: f32) -> u8 {
        if radius <= NODE_SIZE {
            NODE_NEAR_BLOCKED
        } else {
            NODE_FREE
        }
    }

    /// The nearest node (square rings, row-major inside a ring) the figure may stand on.
    fn snap(&self, node: Node, min_state: u8) -> Option<Node> {
        for ring in 0..=SNAP_RADIUS {
            let r = i64::from(ring);
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs() != r && dy.abs() != r {
                        continue;
                    }
                    let (Ok(x), Ok(y)) = (
                        u32::try_from(i64::from(node.0) + dx),
                        u32::try_from(i64::from(node.1) + dy),
                    ) else {
                        continue;
                    };
                    if self.nodes.walkable(x, y, min_state) {
                        return Some((x, y));
                    }
                }
            }
        }
        None
    }

    /// Ask the scheduler for a path from the figure's node to `dest`'s. The walk is the original's
    /// search; which path it takes between the two (octile A*, no smoothing) is the adapter's
    /// (`SF2-WORLD-PATH`).
    fn request_path_to(&mut self, id: EntityId, dest: [f32; 2]) -> Option<(RequestId, Node)> {
        let min_state = Self::min_state(self.figure_radius(id));
        let start = self.snap(self.node_at(self.xz(id)?)?, min_state)?;
        let goal = self.snap(self.node_at(dest)?, min_state)?;
        let request = self.scheduler.request(start, goal, min_state);
        Some((request, goal))
    }

    pub(crate) fn new_motion(
        &mut self,
        id: EntityId,
        dest: [f32; 2],
        follow: Option<EntityId>,
    ) -> Option<Motion> {
        let (request, goal) = self.request_path_to(id, dest)?;
        Some(Motion {
            dest,
            follow,
            range: None,
            request: Some(request),
            goal,
            waypoints: Vec::new(),
            next: 0,
            stuck: 0,
            waited: 0,
            repath_at: self.tick + REPATH_TICKS,
        })
    }

    /// The walk's waypoints: the centres of the path's nodes after the first, with the exact
    /// destination as the last point when the path ends on the destination's own node.
    fn waypoints_of(&self, nodes: &[Node], dest: [f32; 2]) -> Vec<[f32; 2]> {
        let mut points: Vec<[f32; 2]> = nodes
            .iter()
            .skip(1)
            .map(|n| Self::node_centre(*n))
            .collect();
        if let (Some(last), Some(want)) = (nodes.last(), self.node_at(dest)) {
            if *last == want {
                match points.last_mut() {
                    Some(end) => *end = dest,
                    None => points.push(dest),
                }
            }
        }
        points
    }

    // ---- steering (OpenForce's own) -------------------------------------------------------------

    /// The cylinders a walker must not enter: every other living figure and every living building.
    /// **OpenForce's own** rule: the original tests no figure against another's collision
    /// aspect that was found (`SF2-PATH-OPEN`), and the owner wants avoidance to be OpenForce's
    /// (`BACKLOG`, "Owner direction"). Corpses and objects are not obstacles.
    fn obstacle_hit(
        &self,
        id: EntityId,
        from: [f32; 2],
        to: [f32; 2],
        radius: f32,
    ) -> Option<[f32; 2]> {
        for e in &self.entities {
            if e.id == id || !e.alive {
                continue;
            }
            let r = match e.class {
                EntityClass::Figure => self.figure_radius(e.id),
                EntityClass::Building => BUILDING_RADIUS,
                _ => continue,
            };
            let centre = [e.position[0], e.position[2]];
            let sum = radius + r;
            let (after, before) = (distance(to, centre), distance(from, centre));
            // A move that leaves an overlap is always allowed; one that enters or deepens it is not.
            if after < sum && after < before {
                return Some(centre);
            }
        }
        None
    }

    pub(crate) fn standable(&self, at: [f32; 2]) -> bool {
        self.node_at(at)
            .is_some_and(|(x, y)| self.nodes.walkable(x, y, 0))
    }

    /// One step of the walk, steered: straight when free, else slid along the obstacle's tangent,
    /// else not at all. `None` when the figure cannot move.
    fn steer(&self, id: EntityId, from: [f32; 2], step: [f32; 2], radius: f32) -> Option<[f32; 2]> {
        let to = [from[0] + step[0], from[1] + step[1]];
        let Some(centre) = self.obstacle_hit(id, from, to, radius) else {
            return self.standable(to).then_some(to);
        };
        let away = distance(from, centre);
        if away <= f32::EPSILON {
            return None;
        }
        let normal = [(centre[0] - from[0]) / away, (centre[1] - from[1]) / away];
        let inward = (step[0] * normal[0] + step[1] * normal[1]).max(0.0);
        let slide = [step[0] - inward * normal[0], step[1] - inward * normal[1]];
        if slide[0].hypot(slide[1]) < 1e-3 {
            return None;
        }
        let to = [from[0] + slide[0], from[1] + slide[1]];
        (self.obstacle_hit(id, from, to, radius).is_none() && self.standable(to)).then_some(to)
    }

    /// The speed of the figure's walk in world units per tick: the `speedrun` of its walk type
    /// (an order makes a figure run; **open**: when the original walks instead), over 10 ticks a
    /// second.
    fn speed_per_tick(&self, id: EntityId) -> f32 {
        let params = self.params_of(id);
        let values = &self.jobs.values;
        let row = values
            .walk_type(&params.walk)
            .or_else(|| values.walk_type(DEFAULT_WALK_TYPE));
        row.map_or(0.0, |row| row.run) * (crate::world::TICK_MS as f32 / 1000.0)
    }

    /// One tick of a Goto job; `Some(result)` when the job ends.
    fn motion_step(&mut self, id: EntityId, fj: &mut FigureJobs) -> Option<JobResult> {
        let mut motion = fj.motion.take()?;
        let result = self.motion_inner(id, &mut motion);
        if result.is_none() {
            fj.motion = Some(motion);
        }
        result
    }

    fn motion_inner(&mut self, id: EntityId, motion: &mut Motion) -> Option<JobResult> {
        let now = self.tick;
        if let Some(target) = motion.follow {
            // A walk may follow a fallen comrade: the Resurrect cast goes to a corpse.
            let comrade = self.is_corpse(target)
                && self.entity(id).and_then(|e| e.team) == self.entity(target).and_then(|e| e.team);
            if !comrade && !self.attackable(id, target) {
                return Some(JobResult::TargetLost);
            }
            let arrived = match &motion.range {
                Some(range) => self.in_ranged_range(id, target, range),
                None => self.in_reach(id, target),
            };
            if arrived {
                return Some(JobResult::Done);
            }
            if let Some(at) = self.xz(target) {
                if distance(at, motion.dest) > REPATH_DISTANCE
                    && now >= motion.repath_at
                    && motion.request.is_none()
                {
                    motion.dest = at;
                    motion.repath_at = now + REPATH_TICKS;
                    if let Some((request, goal)) = self.request_path_to(id, at) {
                        motion.request = Some(request);
                        motion.goal = goal;
                    }
                }
            }
        }
        if let Some(request) = motion.request {
            match self.path_results.remove(&request) {
                Some(PathOutcome::Found(nodes)) => {
                    motion.request = None;
                    motion.waypoints = self.waypoints_of(&nodes, motion.dest);
                    motion.next = 0;
                    motion.waited = 0;
                }
                Some(PathOutcome::NoPath) => {
                    motion.request = None;
                    if motion.waypoints.is_empty() {
                        return Some(JobResult::TargetLost);
                    }
                }
                None => {
                    motion.waited += 1;
                    if motion.waited > MAX_WAIT {
                        return Some(JobResult::Failed4);
                    }
                    if motion.waypoints.is_empty() {
                        return None;
                    }
                }
            }
        }
        if motion.waypoints.is_empty() {
            return Some(JobResult::TargetLost);
        }
        let moved = self.advance(id, motion);
        if moved {
            motion.stuck = 0;
        } else {
            motion.stuck += 1;
            if motion.stuck > MAX_STUCK {
                return Some(JobResult::TargetLost);
            }
        }
        (motion.next >= motion.waypoints.len() && motion.request.is_none())
            .then_some(JobResult::Done)
    }

    /// Walk one tick's distance along the waypoints; whether the figure moved at all.
    fn advance(&mut self, id: EntityId, motion: &mut Motion) -> bool {
        let radius = self.figure_radius(id);
        let mut budget = self.speed_per_tick(id);
        let mut moved = false;
        while budget > 1e-4 {
            let (Some(from), Some(wp)) = (self.xz(id), motion.waypoints.get(motion.next).copied())
            else {
                break;
            };
            let left = distance(from, wp);
            if left <= 1e-4 {
                motion.next += 1;
                continue;
            }
            let length = budget.min(left);
            let arrives = length >= left;
            let aim = if arrives {
                wp
            } else {
                [
                    from[0] + (wp[0] - from[0]) / left * length,
                    from[1] + (wp[1] - from[1]) / left * length,
                ]
            };
            let step = [aim[0] - from[0], aim[1] - from[1]];
            let Some(to) = self.steer(id, from, step, radius) else {
                break;
            };
            let straight = [from[0] + step[0], from[1] + step[1]];
            // A free step ends exactly on the aim point, so a walk arrives exactly.
            let slid = to != straight;
            self.set_xz(id, if slid { to } else { aim });
            moved = true;
            if slid {
                break;
            }
            budget -= length;
            if arrives {
                motion.next += 1;
            }
        }
        moved
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(FigureParams {
    death,
    walk,
    riding,
    slow,
    long_reach
});
crate::codec::codec_struct!(JobSystem {
    figures,
    attacks,
    ranged,
    radii,
    params,
    events,
    deaths,
    values,
    names,
    difficulty,
    single_player,
});

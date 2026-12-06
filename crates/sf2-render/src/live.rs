// SPDX-License-Identifier: GPL-3.0-or-later
//! The live driver from an `sf2-game` world to the scene (`SF2-RENDER-LIVE`).
//!
//! [`LiveFigures::add`] puts a figure of the world into a scene. After every sim step
//! [`LiveFigures::tick`] reads the world (never changes it): each figure's job, position and
//! heading, the clip its state asks for ([`crate::anim`]) and the blend from the clip it leaves.
//! Every render frame [`LiveFigures::frame`] interpolates between the last two ticks, poses the
//! figures, moves their nodes and returns the pose updates for
//! [`sf_render::GpuRenderer::apply_mesh_update`] (the node transforms go to
//! [`sf_render::GpuRenderer::set_node_transforms`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use sf2_assets::ams::{pick_variant, AnimSet, Select};
use sf2_assets::math;
use sf2_assets::ska::Clip;
use sf2_assets::visjob;
use sf2_game::chain::{ChainKind, Phase};
use sf2_game::{Entity, EntityId, JobKind, World};
use sf_render::error::{err, ErrorKind, R};
use sf_render::{Mat4, MeshUpdate, Scene};

use crate::anim::{
    AnimState, ClipRequest, Sf2DrawFigure, Sf2FigurePolicy, Timing, MOVING_SPEED, TICK_SECONDS,
};
use crate::basis::Sf2Basis;
use crate::material::ReadFile;
use crate::model::{FigureLibrary, FigureStage, Look, LookBinding, LookLocals, Motion, Placement};

/// A walk or run is left only after this many ticks in a row ask for something else, so a path
/// request or a short last step does not flicker the animation (**ours**).
const GAIT_PATIENCE: u32 = 3;

/// How a figure of the world is drawn.
#[derive(Debug, Clone)]
pub struct FigureSpec {
    /// Its look.
    pub look: Arc<Look>,
    /// Its player colour slot.
    pub colour: Option<u8>,
    /// The `.ams` weapon class of its main hand.
    pub weapon: Option<u32>,
    /// Whether its set's at-war entries apply. The sim state behind it is open.
    pub at_war: bool,
    /// Uniform scale.
    pub scale: f32,
}

/// The ground direction a placed figure faces from the record's rotation floats
/// (`SF2-RENDER-ROTATION`, `src: 0x00816D90 [decomp]`): the middle float is the yaw in radians, and
/// the skinner's turn is `(sin y, cos y)`, so zero faces the unturned forward `-z` and positive turns
/// toward `+x`. The skinner's single turn cannot show the tilt of the few figures with `x` or `z`.
#[must_use]
pub fn placed_heading(rotation: [f32; 3]) -> (f32, f32) {
    let angle = rotation[1];
    if angle.is_finite() {
        (angle.sin(), -angle.cos())
    } else {
        (0.0, -1.0)
    }
}

/// The state of one figure as [`Sf2DrawFigure`].
struct Observed {
    id: u32,
    state: AnimState,
    weapon: Option<u32>,
    at_war: bool,
}

impl Sf2DrawFigure for Observed {
    fn id(&self) -> u32 {
        self.id
    }
    fn anim(&self) -> AnimState {
        self.state
    }
    fn weapon_class(&self) -> Option<u32> {
        self.weapon
    }
    fn at_war(&self) -> bool {
        self.at_war
    }
}

/// The job machine's state of a figure, moving at `speed`.
fn anim_state(world: &World, entity: &Entity, speed: f32) -> AnimState {
    let chain = world.running_chain(entity.id);
    let job = chain.and_then(|c| c.job);
    AnimState {
        job: job.map(|j| j.kind),
        phase: world.figure_phase(entity.id),
        job_start: job.map_or(0, |j| j.start),
        job_end: job.map_or(u64::MAX, |j| j.end),
        speed,
        spell: chain.and_then(|c| match c.kind {
            ChainKind::Cast { spell, .. } => Some(spell),
            _ => None,
        }),
    }
}

/// Whether a figure is still drawn: alive, dying or lying (`SF2-RENDER-LIVE`). A killing blow
/// takes `alive` a tick before the die chain starts; a unit with no health pool at all (some NPC
/// records) was never killed by one.
pub(crate) fn still_drawn(world: &World, entity: &Entity) -> bool {
    let phase = world.figure_phase(entity.id);
    let killed = entity
        .stats
        .as_ref()
        .is_some_and(|s| s.health <= 0.0 && s.max_health() > 0.0);
    phase != Phase::Gone && (entity.alive || killed || phase != Phase::Alive)
}

/// The direction from a figure to the target of its attack chain.
fn attack_direction(world: &World, entity: &Entity) -> Option<(f32, f32)> {
    let target = match world.running_chain(entity.id)?.kind {
        ChainKind::AttackMelee { target } | ChainKind::AttackRanged { target } => target,
        _ => return None,
    };
    let at = world.entity(target)?.position;
    unit(at[0] - entity.position[0], at[2] - entity.position[2])
}

fn unit(x: f32, z: f32) -> Option<(f32, f32)> {
    let length = x.hypot(z);
    (length > 1e-4 && length.is_finite()).then(|| (x / length, z / length))
}

/// One running animation: a clip, how its time runs and where it was last rebased.
#[derive(Debug, Clone)]
struct Play {
    vis_job: u32,
    timing: Timing,
    path: Option<String>,
    clip: Option<Arc<Clip>>,
    binding: Option<Arc<LookBinding>>,
    /// Clip seconds at render second `base_at` (looping plays).
    base_time: f64,
    base_at: f64,
    /// Loops completed when the variant was last picked.
    loops: u64,
}

impl Play {
    fn duration(&self) -> f64 {
        self.clip
            .as_ref()
            .map(|c| f64::from(c.duration))
            .filter(|d| *d > 1e-6)
            .unwrap_or(1.0)
    }

    /// Clip seconds at render second `now`, not wrapped.
    fn seconds(&self, now: f64) -> f64 {
        let duration = self.duration();
        match self.timing {
            Timing::Loop { rate } => {
                self.base_time + (now - self.base_at).max(0.0) * f64::from(rate)
            }
            Timing::Stretch { start, end } if end != u64::MAX && end > start => {
                let began = start as f64 * TICK_SECONDS;
                let length = (end - start) as f64 * TICK_SECONDS;
                ((now - began) / length).clamp(0.0, 1.0) * duration
            }
            Timing::Stretch { start, .. } | Timing::Once { start } => {
                (now - start as f64 * TICK_SECONDS).clamp(0.0, duration)
            }
            Timing::Hold => duration,
        }
    }

    /// The fraction of the duration at `now`, wrapped for a loop.
    fn fraction(&self, now: f64) -> f32 {
        let t = self.seconds(now) / self.duration();
        let t = match self.timing {
            Timing::Loop { .. } => t.rem_euclid(1.0),
            _ => t.clamp(0.0, 1.0),
        };
        t as f32
    }

    fn locals(&self, look: &Look, now: f64) -> Option<LookLocals> {
        Some(look.locals(Motion {
            clip: self.clip.as_ref()?,
            binding: self.binding.as_ref()?,
            t: self.fraction(now),
            looping: matches!(self.timing, Timing::Loop { .. }),
        }))
    }
}

#[derive(Debug, Clone)]
struct Fade {
    from: Play,
    start: f64,
    duration: f64,
}

impl Fade {
    /// The weight of the new play at `now`; the old one has the rest.
    fn weight(&self, now: f64) -> f32 {
        ((now - self.start) / self.duration).clamp(0.0, 1.0) as f32
    }
}

#[derive(Debug)]
struct Figure {
    spec: FigureSpec,
    node: usize,
    mesh: usize,
    previous: [f32; 3],
    position: [f32; 3],
    previous_heading: (f32, f32),
    heading: (f32, f32),
    play: Play,
    fade: Option<Fade>,
    /// Ticks in a row that asked to leave the gait.
    restless: u32,
    removed: bool,
}

/// What a figure showed at the last [`LiveFigures::frame`].
#[derive(Debug, Clone, PartialEq)]
pub struct FigureStatus {
    /// The visual job of the clip.
    pub vis_job: u32,
    /// The clip, as the animation set names it.
    pub clip: Option<String>,
    /// Clip seconds, not wrapped.
    pub clip_seconds: f64,
    /// The fraction of the clip's duration shown.
    pub t: f32,
    /// `(visual job, weight)` of every clip in the blend; the weights add to 1.
    pub weights: Vec<(u32, f32)>,
    /// Where the figure was drawn.
    pub position: [f32; 3],
    /// The ground direction it faced.
    pub heading: (f32, f32),
    /// Whether it has left the world and is no longer drawn.
    pub removed: bool,
}

/// The figures of one scene that follow one world.
pub struct LiveFigures {
    policy: Box<dyn Sf2FigurePolicy>,
    figures: BTreeMap<u32, Figure>,
    clips: BTreeMap<String, Option<Arc<Clip>>>,
    status: BTreeMap<u32, FigureStatus>,
    /// The last world tick seen.
    tick: u64,
    notes: Vec<String>,
}

impl LiveFigures {
    /// A driver choosing clips by `policy`.
    #[must_use]
    pub fn new(policy: impl Sf2FigurePolicy + 'static) -> Self {
        Self {
            policy: Box::new(policy),
            figures: BTreeMap::new(),
            clips: BTreeMap::new(),
            status: BTreeMap::new(),
            tick: 0,
            notes: Vec::new(),
        }
    }

    /// Missing clips and fallbacks, each said once.
    #[must_use]
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// What figure `id` showed at the last frame.
    #[must_use]
    pub fn status(&self, id: EntityId) -> Option<&FigureStatus> {
        self.status.get(&id.0)
    }

    /// The scene node of figure `id`.
    #[must_use]
    pub fn node(&self, id: EntityId) -> Option<usize> {
        self.figures.get(&id.0).map(|f| f.node)
    }

    /// The body's bone matrices (model space, SF2 axes) at render second `now`, blend included.
    #[must_use]
    pub fn body_pose(&self, id: EntityId, alpha: f32) -> Option<sf2_assets::figure::Pose> {
        let figure = self.figures.get(&id.0)?;
        let locals = blended(figure, self.now(alpha));
        figure.spec.look.body_pose(locals.as_ref())
    }

    /// A point of figure `id`'s model space in the world, as it was drawn at the last frame.
    #[must_use]
    pub fn model_to_world(&self, id: EntityId, point: [f32; 3]) -> Option<[f32; 3]> {
        let status = self.status.get(&id.0)?;
        let scale = self.figures.get(&id.0)?.spec.scale;
        let (sin, cos) = Sf2Basis::turn_for_heading(status.heading.0, status.heading.1);
        let [x, y, z] = point.map(|v| v * scale);
        Some([
            status.position[0] + x * cos - z * sin,
            status.position[1] + y,
            status.position[2] + x * sin + z * cos,
        ])
    }

    /// Put figure `id` of `world` into `scene`, posed in its current state. A renderer built
    /// before this must be rebuilt for the scene.
    ///
    /// # Errors
    ///
    /// An entity that is not there, or what [`FigureLibrary::spawn`] refuses.
    #[allow(clippy::too_many_arguments)]
    pub fn add(
        &mut self,
        read: &ReadFile<'_>,
        library: &mut FigureLibrary,
        scene: &mut Scene,
        stage: &mut FigureStage,
        world: &World,
        id: EntityId,
        spec: FigureSpec,
    ) -> R<()> {
        let entity = world
            .entity(id)
            .ok_or_else(|| err(ErrorKind::Schema, format!("there is no entity {}", id.0)))?;
        self.tick = world.tick();
        let now = self.now(0.0);
        let state = anim_state(world, entity, 0.0);
        let request = self.policy.clip(
            &Observed {
                id: id.0,
                state,
                weapon: spec.weapon,
                at_war: spec.at_war,
            },
            spec.look.animation_set(),
        );
        let play = self.start(read, &spec.look, id.0, request, now, 0);
        let heading = attack_direction(world, entity).unwrap_or(placed_heading(entity.rotation));
        let locals = play.locals(&spec.look, now);
        let pose = spec.look.pose_locals(locals.as_ref(), heading, spec.scale);
        let position = entity.position;
        let spawned = library.spawn(
            read,
            scene,
            stage,
            &spec.look,
            spec.colour,
            Placement { position },
            pose,
        )?;
        self.figures.insert(
            id.0,
            Figure {
                spec,
                node: spawned.node,
                mesh: spawned.mesh,
                previous: position,
                position,
                previous_heading: heading,
                heading,
                play,
                fade: None,
                restless: 0,
                removed: false,
            },
        );
        Ok(())
    }

    /// Read the world after a sim step. Call once for every step.
    pub fn tick(&mut self, read: &ReadFile<'_>, world: &World) {
        self.tick = world.tick();
        let start = self.now(0.0);
        let ids: Vec<u32> = self.figures.keys().copied().collect();
        for id in ids {
            let Some(mut figure) = self.figures.remove(&id) else {
                continue;
            };
            self.observe(read, world, id, &mut figure, start);
            self.figures.insert(id, figure);
        }
    }

    fn observe(
        &mut self,
        read: &ReadFile<'_>,
        world: &World,
        id: u32,
        figure: &mut Figure,
        start: f64,
    ) {
        // A dead figure stops being `alive` and is still drawn while it dies and lies; one a
        // script took out, or whose corpse is gone, is not.
        let entity = world.entity(EntityId(id)).filter(|e| still_drawn(world, e));
        let Some(entity) = entity else {
            figure.removed = true;
            return;
        };
        figure.removed = false;
        figure.previous = figure.position;
        figure.position = entity.position;
        let step = (
            figure.position[0] - figure.previous[0],
            figure.position[2] - figure.previous[2],
        );
        let speed = step.0.hypot(step.1) / TICK_SECONDS as f32;
        figure.previous_heading = figure.heading;
        if speed >= MOVING_SPEED {
            figure.heading = unit(step.0, step.1).unwrap_or(figure.heading);
        } else if let Some(facing) = attack_direction(world, entity) {
            figure.heading = facing;
        }

        let state = anim_state(world, entity, speed);
        let observed = Observed {
            id,
            state,
            weapon: figure.spec.weapon,
            at_war: figure.spec.at_war,
        };
        let request = self
            .policy
            .clip(&observed, figure.spec.look.animation_set());
        if figure.fade.as_ref().is_some_and(|f| f.weight(start) >= 1.0) {
            figure.fade = None;
        }

        let gait = |job| job == visjob::WALK || job == visjob::RUN;
        if state.job == Some(JobKind::Goto)
            && gait(figure.play.vis_job)
            && request.vis_job != figure.play.vis_job
        {
            figure.restless += 1;
            if figure.restless < GAIT_PATIENCE {
                return;
            }
        }
        figure.restless = 0;

        let continues = match (figure.play.timing, request.timing) {
            _ if request.vis_job != figure.play.vis_job => false,
            // A corpse goes on from its death.
            (_, Timing::Hold) => true,
            (Timing::Loop { .. }, Timing::Loop { .. }) => true,
            (Timing::Stretch { start: a, .. }, Timing::Stretch { start: b, .. })
            | (Timing::Once { start: a }, Timing::Once { start: b }) => a == b,
            _ => false,
        };
        if continues {
            if let Timing::Loop { rate } = request.timing {
                figure.play.base_time = figure.play.seconds(start);
                figure.play.base_at = start;
                figure.play.timing = Timing::Loop { rate };
                self.next_idle_loop(read, id, figure, request, start);
            }
            return;
        }
        let next = self.start(read, &figure.spec.look, id, request, start, 0);
        self.change(figure, next, start);
    }

    /// An idle picks its variant again every time round (**ours**: the set weights an idle against
    /// its special, and one pick for as long as a figure stands would loop either for ever).
    fn next_idle_loop(
        &mut self,
        read: &ReadFile<'_>,
        id: u32,
        figure: &mut Figure,
        request: ClipRequest,
        now: f64,
    ) {
        if figure.play.vis_job != visjob::IDLE || figure.play.clip.is_none() {
            return;
        }
        let loops = (figure.play.seconds(now) / figure.play.duration()).max(0.0) as u64;
        if loops <= figure.play.loops {
            return;
        }
        let next = self.start(read, &figure.spec.look, id, request, now, loops);
        if next.path == figure.play.path {
            figure.play.loops = loops;
        } else {
            self.change(figure, Play { loops: 0, ..next }, now);
        }
    }

    fn change(&self, figure: &mut Figure, next: Play, now: f64) {
        let seconds = f64::from(self.policy.crossfade(figure.play.vis_job, next.vis_job));
        let from = std::mem::replace(&mut figure.play, next);
        figure.fade = (seconds > 0.0).then_some(Fade {
            from,
            start: now,
            duration: seconds,
        });
    }

    /// A play of the clip `request` selects from the look's set. The variant comes from the
    /// entity, the tick and the loop, never from the sim's random numbers.
    fn start(
        &mut self,
        read: &ReadFile<'_>,
        look: &Look,
        id: u32,
        request: ClipRequest,
        now: f64,
        loops: u64,
    ) -> Play {
        let key = match request.timing {
            Timing::Stretch { start, .. } | Timing::Once { start } => start,
            Timing::Loop { .. } | Timing::Hold => self.tick,
        };
        let hash = (u64::from(id) << 40) ^ (key << 8) ^ loops;
        let path = look.animation_set().and_then(|set| {
            let path = clip_path(set, &request.select, hash);
            if path.is_some() {
                return path;
            }
            self.note(format!(
                "{}: no entry for visual job {}, idling",
                look.key().body,
                request.vis_job
            ));
            let idle = Select {
                job: visjob::IDLE,
                speed: None,
                spell: None,
                ..request.select
            };
            clip_path(set, &idle, hash)
                .or_else(|| set.default_variant(visjob::IDLE).map(|v| tidy(&v.path)))
        });
        let clip = path.as_deref().and_then(|p| self.clip(read, p));
        let binding = clip.as_ref().map(|c| Arc::new(look.bind(c)));
        Play {
            vis_job: request.vis_job,
            timing: request.timing,
            path,
            clip,
            binding,
            base_time: 0.0,
            base_at: now,
            loops,
        }
    }

    fn clip(&mut self, read: &ReadFile<'_>, path: &str) -> Option<Arc<Clip>> {
        if let Some(found) = self.clips.get(path) {
            return found.clone();
        }
        let loaded = read(path).and_then(|bytes| Clip::read(&bytes).ok().map(Arc::new));
        if loaded.is_none() {
            self.note(format!("{path}: no readable clip"));
        }
        self.clips.insert(path.to_string(), loaded.clone());
        loaded
    }

    fn note(&mut self, note: String) {
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    /// Render seconds `alpha` of the way from the tick before the last one to the last one.
    #[must_use]
    pub fn now(&self, alpha: f32) -> f64 {
        (self.tick.saturating_sub(1) as f64 + f64::from(alpha.clamp(0.0, 1.0))) * TICK_SECONDS
    }

    /// Pose every figure `alpha` (`0..=1`) of the way into the last tick: the node transforms of
    /// `scene` are moved and the pose updates returned.
    pub fn frame(&mut self, scene: &mut Scene, alpha: f32) -> Vec<MeshUpdate> {
        let alpha = alpha.clamp(0.0, 1.0);
        let now = self.now(alpha);
        let mut updates = Vec::with_capacity(self.figures.len());
        for (id, figure) in &self.figures {
            let mix = |a: f32, b: f32| a + (b - a) * alpha;
            let position: [f32; 3] =
                std::array::from_fn(|i| match (figure.previous.get(i), figure.position.get(i)) {
                    (Some(a), Some(b)) => mix(*a, *b),
                    _ => 0.0,
                });
            let heading = unit(
                mix(figure.previous_heading.0, figure.heading.0),
                mix(figure.previous_heading.1, figure.heading.1),
            )
            .unwrap_or(figure.heading);
            let weight = figure.fade.as_ref().map_or(1.0, |f| f.weight(now));
            let mut weights = vec![(figure.play.vis_job, weight)];
            if let Some(fade) = figure.fade.as_ref().filter(|_| weight < 1.0) {
                weights.insert(0, (fade.from.vis_job, 1.0 - weight));
            }
            self.status.insert(
                *id,
                FigureStatus {
                    vis_job: figure.play.vis_job,
                    clip: figure.play.path.clone(),
                    clip_seconds: figure.play.seconds(now),
                    t: figure.play.fraction(now),
                    weights,
                    position,
                    heading,
                    removed: figure.removed,
                },
            );
            let transform = if figure.removed {
                Mat4::from_scale(0.0)
            } else {
                Mat4::from_translation(Sf2Basis::world_vec(position))
            };
            if let Some(node) = scene.nodes.get_mut(figure.node) {
                node.transform = transform;
            }
            if figure.removed {
                continue;
            }
            let locals = blended(figure, now);
            let pose = figure
                .spec
                .look
                .pose_locals(locals.as_ref(), heading, figure.spec.scale);
            updates.push(MeshUpdate::skinned(figure.mesh, pose));
        }
        updates
    }
}

/// The local poses a figure shows at `now`: its clip, blended with the one it leaves.
fn blended(figure: &Figure, now: f64) -> Option<LookLocals> {
    let look = &figure.spec.look;
    let next = figure.play.locals(look, now);
    let Some(fade) = figure.fade.as_ref() else {
        return next;
    };
    let weight = fade.weight(now);
    match (fade.from.locals(look, now), next) {
        (Some(from), Some(next)) if weight < 1.0 => Some(LookLocals::blend(&from, &next, weight)),
        (_, next @ Some(_)) => next,
        (from, None) => from.filter(|_| weight < 1.0),
    }
}

/// The clip the set's entry for `select` and the variant `hash` names.
fn clip_path(set: &AnimSet, select: &Select, hash: u64) -> Option<String> {
    let chosen = set.select(select)?;
    let variant = chosen.variants.get(pick_variant(chosen.variants, hash))?;
    Some(tidy(&variant.path))
}

/// A set's clip path as the mount names it.
fn tidy(path: &str) -> String {
    let mut path = path.replace('\\', "/");
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.to_string();
    }
    path
}

/// Where a body's bone is under a pose, in model space.
#[must_use]
pub fn bone_position(pose: &sf2_assets::figure::Pose, bone: usize) -> Option<[f32; 3]> {
    Some(math::transform_point(pose.bone(bone)?, [0.0; 3]))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    fn play(timing: Timing) -> Play {
        Play {
            vis_job: 0,
            timing,
            path: None,
            clip: None,
            binding: None,
            base_time: 0.0,
            base_at: 1.0,
            loops: 0,
        }
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} vs {b}");
    }

    #[test]
    fn clip_time_loops_stretches_runs_once_and_holds() {
        // Without a clip the duration is one second.
        let looping = play(Timing::Loop { rate: 2.0 });
        near(looping.seconds(1.75), 1.5);
        near(f64::from(looping.fraction(1.75)), 0.5);
        near(looping.seconds(0.0), 0.0);
        // Ticks 10 to 20 are seconds 1 to 2.
        let stretched = play(Timing::Stretch { start: 10, end: 20 });
        near(stretched.seconds(1.55), 0.55);
        near(f64::from(stretched.fraction(9.0)), 1.0);
        let once = play(Timing::Once { start: 10 });
        near(once.seconds(0.5), 0.0);
        near(once.seconds(1.25), 0.25);
        near(f64::from(once.fraction(8.0)), 1.0);
        near(f64::from(play(Timing::Hold).fraction(0.0)), 1.0);
    }

    #[test]
    fn a_fade_hands_the_weight_over() {
        let fade = Fade {
            from: play(Timing::Hold),
            start: 2.0,
            duration: 0.1,
        };
        assert!(fade.weight(2.0).abs() < 1e-6);
        assert!((fade.weight(2.05) - 0.5).abs() < 1e-4);
        assert!((fade.weight(3.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_placed_figure_faces_by_its_middle_rotation() {
        let (x, z) = placed_heading([9.0, 0.0, 9.0]);
        assert!(x.abs() < 1e-6 && (z + 1.0).abs() < 1e-6);
        let (x, z) = placed_heading([0.0, std::f32::consts::FRAC_PI_2, 0.0]);
        assert!((x - 1.0).abs() < 1e-6 && z.abs() < 1e-6);
        assert_eq!(placed_heading([0.0, f32::NAN, 0.0]), (0.0, -1.0));
    }

    #[test]
    fn set_paths_are_made_mount_paths() {
        assert_eq!(tidy(".\\./a\\b.ska"), "a/b.ska");
    }
}

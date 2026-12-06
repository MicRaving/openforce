// SPDX-License-Identifier: GPL-3.0-or-later
//! The M2 walking smoke (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-LIVE-SMOKE`): a Realm Soldier of
//! `p301` is ordered to walk; the live driver follows the world tick by tick. Numbers: idle,
//! run, idle with the table's crossfade; clip time continuous; the planted foot stays put; the
//! poses of 0 s, 1.5 s and 3 s differ; two runs agree bit for bit. Pictures:
//! `target/sf2-render/m2-walk-{0,1500,3000}.png`. A melee fight to the death and a shot cover the
//! other jobs. Skips without `SPELLFORCE2_INSTALL`; the pictures skip without a graphics adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    dead_code
)]

#[path = "common/mod.rs"]
mod common;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

use sf2_assets::crossfade::Crossfade;
use sf2_game::combat::{AttackEntry, DamageRange};
use sf2_game::stats::{FigureClass, FigureStats};
use sf2_game::{
    Command, EntityId, FigureParams, GameValues, JobEvent, JobKind, Product, RangedAttack, Rng,
    World,
};
use sf2_render::anim::{JobPolicy, TICK_SECONDS};
use sf2_render::live::{bone_position, FigureSpec, FigureStatus, LiveFigures};
use sf2_render::model::{FigureLibrary, FigureStage, Look};
use sf2_render::team::Palette;
use sf2_render::{build_scene, MapArt, Sf2Basis};
use sf_render::{
    write_png, Camera, CameraSpec, GpuContext, GpuFrame, GpuRenderer, Mat4, MeshUpdate, Scene, Vec3,
};

const RTS: u16 = 9006;
/// Realm Soldier and Realm Ranger of the base database, with the weapon class their sets ask.
const GUARD: (u32, u32) = (81, 0);
const ARCHER: (u32, u32) = (75, 2);
const WIDTH: u32 = 960;
const HEIGHT: u32 = 540;
/// Frames sampled in every tick.
const SUB: u32 = 10;
/// Ticks of the walk run: 5 s.
const TICKS: u64 = 50;

struct Fixture {
    mount: sf2_pak::Mount,
    art: MapArt,
    world: World,
    units: Vec<common::Unit>,
}

fn fixture() -> Option<Fixture> {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return None;
    };
    let mount = common::mount(&install);
    let key = common::map_keys(&mount)
        .into_iter()
        .find(|k| k.to_ascii_lowercase().replace('\\', "/").contains("/p301_"))
        .expect("the p301 map");
    let map = sf2_map::Map::parse(&mount.read(&key).unwrap()).unwrap();
    let art = MapArt::from_map(&map).unwrap();
    let mut world = World::load_bare(&map, Product::Gold).unwrap();
    world.seed_rng(Rng::from_words(0x1234, 0x5678, 0x9abc));
    world.set_aggro_enabled(false);
    let units = common::units(&mount);
    Some(Fixture {
        mount,
        art,
        world,
        units,
    })
}

fn policy(mount: &sf2_pak::Mount) -> JobPolicy {
    let table = Crossfade::parse(
        &mount
            .read("base/data/crossfadeDurationTable.xml")
            .expect("the crossfade table"),
    );
    let values = GameValues::shipped();
    let normal = values.walk_type("normal").expect("the normal walk type");
    JobPolicy::new(table, normal.walk, normal.run)
}

fn placed(world: &World, unit: u32) -> Vec<EntityId> {
    world
        .entities()
        .iter()
        .filter(|e| {
            e.unit
                .is_some_and(|u| u.id == unit && u.chunk() == Some(RTS))
        })
        .map(|e| e.id)
        .collect()
}

struct Stage {
    live: LiveFigures,
    library: FigureLibrary,
    stage: FigureStage,
    scene: Scene,
    looks: BTreeMap<u32, Arc<Look>>,
}

impl Stage {
    fn new(f: &Fixture) -> Self {
        Self {
            live: LiveFigures::new(policy(&f.mount)),
            library: FigureLibrary::new(common::team_colours(&f.mount), Palette::Rts),
            stage: FigureStage::default(),
            scene: build_scene(&f.art, &f.world).unwrap(),
            looks: BTreeMap::new(),
        }
    }

    fn add(&mut self, f: &Fixture, world: &World, id: EntityId, unit: (u32, u32), colour: u8) {
        let read = |path: &str| f.mount.read(path).ok();
        let record = f
            .units
            .iter()
            .find(|u| u.chunk == RTS && u.parts.id == unit.0)
            .expect("the unit record");
        let look = self
            .library
            .look(&read, &record.parts, &record.figure)
            .unwrap();
        self.looks.insert(id.0, Arc::clone(&look));
        let spec = FigureSpec {
            look,
            colour: Some(colour),
            weapon: Some(unit.1),
            at_war: false,
            scale: 1.0,
        };
        self.live
            .add(
                &read,
                &mut self.library,
                &mut self.scene,
                &mut self.stage,
                world,
                id,
                spec,
            )
            .unwrap();
    }

    fn step(&mut self, f: &Fixture, world: &mut World) {
        world.step();
        let read = |path: &str| f.mount.read(path).ok();
        self.live.tick(&read, world);
    }

    fn frame(&mut self, alpha: f32) -> Vec<MeshUpdate> {
        self.live.frame(&mut self.scene, alpha)
    }
}

/// Take every figure but `keep` out of the world: placed groups stand shoulder to shoulder.
fn clear_around(world: &mut World, keep: &[EntityId]) {
    let others: Vec<EntityId> = world
        .entities()
        .iter()
        .filter(|e| !keep.contains(&e.id) && e.class == sf2_game::EntityClass::Figure)
        .map(|e| e.id)
        .collect();
    for other in others {
        world.remove_entity(other);
    }
}

/// A guard, alone, and the first of sixteen directions in which it runs for more than three
/// seconds and has arrived before five.
fn walker(world: &World) -> (World, EntityId, [f32; 2]) {
    for id in placed(world, GUARD.0) {
        let mut alone = world.clone();
        clear_around(&mut alone, &[id]);
        let world = &alone;
        let from = world.entity(id).unwrap().position;
        for k in 0..16 {
            let angle = k as f32 * std::f32::consts::TAU / 16.0;
            let goal = [from[0] + 16.0 * angle.cos(), from[2] + 16.0 * angle.sin()];
            let mut trial = world.clone();
            trial.push_command(Command::Goto {
                entity: id,
                target: goal,
            });
            for _ in 0..31 {
                trial.step();
            }
            let at = trial.entity(id).unwrap().position;
            let went = (at[0] - from[0]).hypot(at[2] - from[2]);
            if went < 11.0 || trial.running_job(id) != Some(JobKind::Goto) {
                continue;
            }
            for _ in 31..TICKS - 4 {
                trial.step();
            }
            if trial.running_job(id) != Some(JobKind::Goto) {
                return (alone.clone(), id, goal);
            }
        }
    }
    panic!("no guard has room to walk");
}

/// One sampled frame.
#[derive(Debug, Clone)]
struct Sample {
    tick: u64,
    status: FigureStatus,
    job: Option<JobKind>,
    /// World positions of the two balls of the feet.
    feet: Vec<[f32; 3]>,
    ground: f32,
}

struct Shot {
    scene: Scene,
    updates: Vec<MeshUpdate>,
    vertices: Vec<[f32; 3]>,
}

struct Walk {
    samples: Vec<Sample>,
    shots: Vec<Shot>,
    log: String,
    base: Scene,
}

fn feet_bones(look: &Look) -> Vec<usize> {
    let skeleton = &look.body().expect("a body").skeleton;
    let mut out = Vec::new();
    for side in ["fig_ball_l", "fig_ball_r"] {
        let bone = skeleton
            .bones
            .iter()
            .find(|b| b.name.to_ascii_lowercase().starts_with(side))
            .unwrap_or_else(|| panic!("no {side} bone"));
        let pose = (0..skeleton.len())
            .find(|p| skeleton.hash_of_pose(*p) == Some(bone.hash))
            .expect("its pose");
        out.push(pose);
    }
    out
}

/// Pose one frame and read the figure.
fn sample(stage: &mut Stage, world: &World, id: EntityId, bones: &[usize], alpha: f32) -> Sample {
    stage.frame(alpha);
    let status = stage.live.status(id).unwrap().clone();
    let pose = stage.live.body_pose(id, alpha).unwrap();
    let feet = bones
        .iter()
        .map(|b| {
            let p = bone_position(&pose, *b).unwrap();
            stage.live.model_to_world(id, p).unwrap()
        })
        .collect();
    let ground = world
        .height_at(status.position[0], status.position[2])
        .unwrap();
    Sample {
        tick: world.tick(),
        status,
        job: world.running_job(id),
        feet,
        ground,
    }
}

fn walk(f: &Fixture) -> Walk {
    let (mut world, guard, goal) = walker(&f.world);
    let mut stage = Stage::new(f);
    stage.add(f, &world, guard, GUARD, 0);
    let bones = feet_bones(&stage.looks[&guard.0]);
    let base = stage.scene.clone();
    world.push_command(Command::Goto {
        entity: guard,
        target: goal,
    });

    let mut samples = Vec::new();
    let mut shots = Vec::new();
    let mut log = String::new();
    let mut shoot = |stage: &mut Stage, updates: Vec<MeshUpdate>| {
        let vertices = updates[0]
            .cpu_vertices()
            .iter()
            .map(|v| v.position)
            .collect();
        shots.push(Shot {
            scene: stage.scene.clone(),
            updates,
            vertices,
        });
    };
    // Standing, before the first step.
    samples.push(sample(&mut stage, &world, guard, &bones, 1.0));
    let updates = stage.frame(1.0);
    shoot(&mut stage, updates);
    for _ in 0..TICKS {
        stage.step(f, &mut world);
        for k in 1..=SUB {
            let alpha = k as f32 / SUB as f32;
            let frame = sample(&mut stage, &world, guard, &bones, alpha);
            let status = &frame.status;
            if k == SUB {
                writeln!(
                    log,
                    "{} {} {:?} {:08x} {:?}",
                    world.tick(),
                    status.vis_job,
                    status.clip,
                    (status.clip_seconds as f32).to_bits(),
                    status
                        .weights
                        .iter()
                        .map(|(j, w)| (*j, w.to_bits()))
                        .collect::<Vec<_>>()
                )
                .unwrap();
                if world.tick() == 15 || world.tick() == 30 {
                    let updates = stage.frame(alpha);
                    shoot(&mut stage, updates);
                }
            }
            samples.push(frame);
        }
    }
    assert!(stage.live.notes().is_empty(), "{:?}", stage.live.notes());
    Walk {
        samples,
        shots,
        log,
        base,
    }
}

fn median(mut values: Vec<f32>) -> f32 {
    assert!(!values.is_empty());
    values.sort_by(f32::total_cmp);
    values[values.len() / 2]
}

/// The planted foot's world speed over the figure's speed, over the samples of a steady gait:
/// a foot is planted while it is within 6 cm of the lowest it comes.
fn foot_slip(samples: &[Sample], job: u32) -> (f32, usize) {
    let steady: Vec<&Sample> = samples
        .iter()
        .filter(|s| s.status.vis_job == job && s.status.weights.len() == 1)
        .collect();
    let dt = (TICK_SECONDS / f64::from(SUB)) as f32;
    let mut slips = Vec::new();
    for foot in 0..2 {
        let lowest = steady
            .iter()
            .map(|s| s.feet[foot][1] - s.ground)
            .fold(f32::MAX, f32::min);
        for pair in steady.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let planted = |s: &Sample| s.feet[foot][1] - s.ground < lowest + 0.06;
            if b.tick - a.tick > 1 || !planted(a) || !planted(b) {
                continue;
            }
            let moved = |p: [f32; 3], q: [f32; 3]| (q[0] - p[0]).hypot(q[2] - p[2]) / dt;
            let figure = moved(a.status.position, b.status.position);
            if figure > 1.0 {
                slips.push(moved(a.feet[foot], b.feet[foot]) / figure);
            }
        }
    }
    let count = slips.len();
    (median(slips), count)
}

fn render(context: &GpuContext, scene: &Scene, updates: &[MeshUpdate]) -> GpuFrame {
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(context, scene, format).unwrap();
    renderer.set_clock(Some(0.0));
    renderer.set_weather_clock(0);
    let transforms: Vec<Mat4> = scene.nodes.iter().map(|n| n.transform).collect();
    renderer.set_node_transforms(&transforms);
    for update in updates {
        renderer.apply_mesh_update(&context.queue, update);
    }
    renderer
        .render_offscreen(
            &context.device,
            &context.queue,
            scene,
            WIDTH,
            HEIGHT,
            format,
        )
        .unwrap()
}

fn differing(a: &GpuFrame, b: &GpuFrame, by: u32) -> usize {
    a.rgba8
        .chunks(4)
        .zip(b.rgba8.chunks(4))
        .filter(|(a, b)| (0..3).map(|i| u32::from(a[i].abs_diff(b[i]))).sum::<u32>() > by)
        .count()
}

#[test]
fn m2_smoke_a_guard_ordered_to_walk_idles_runs_and_idles_again() {
    let Some(f) = fixture() else { return };
    let first = walk(&f);
    let jobs: Vec<u32> =
        first
            .samples
            .iter()
            .map(|s| s.status.vis_job)
            .fold(Vec::new(), |mut runs, job| {
                if runs.last() != Some(&job) {
                    runs.push(job);
                }
                runs
            });
    eprintln!("visual jobs in order: {jobs:?}");
    for line in first.log.lines().step_by(3) {
        eprintln!("{line}");
    }
    assert_eq!(jobs, [0, 2, 0], "idle, run, idle");

    // The weights always add to 1, and each of the two changes blends.
    let mut blends = BTreeMap::new();
    for s in &first.samples {
        let sum: f32 = s.status.weights.iter().map(|(_, w)| *w).sum();
        assert!((sum - 1.0).abs() < 1e-5, "{:?}", s.status.weights);
        if s.status.weights.len() == 2 && s.status.weights.iter().all(|(_, w)| *w > 0.0) {
            *blends
                .entry((s.status.weights[0].0, s.status.weights[1].0))
                .or_insert(0) += 1;
        }
    }
    eprintln!("blended frames by change: {blends:?}");
    assert!(blends.contains_key(&(0, 2)) && blends.contains_key(&(2, 0)));
    // 0.1 s is one tick: the blend is over within it.
    assert!(blends.values().all(|n| *n <= SUB));

    // Clip time only runs forward inside a play, and never faster than twice real time.
    let step = TICK_SECONDS / f64::from(SUB);
    for pair in first.samples.windows(2) {
        let (a, b) = (&pair[0].status, &pair[1].status);
        if a.clip == b.clip && a.vis_job == b.vis_job {
            let moved = b.clip_seconds - a.clip_seconds;
            assert!(
                (-1e-6..2.0 * step + 1e-6).contains(&moved),
                "{a:?} -> {b:?}"
            );
        }
    }
    // While it runs, the figure faces where it goes.
    for pair in first.samples.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let step = (
            b.status.position[0] - a.status.position[0],
            b.status.position[2] - a.status.position[2],
        );
        if b.job == Some(JobKind::Goto) && step.0.hypot(step.1) > 0.04 && b.tick == a.tick {
            let along =
                (step.0 * b.status.heading.0 + step.1 * b.status.heading.1) / step.0.hypot(step.1);
            assert!(along > 0.7, "walks sideways: {along}");
        }
    }

    let (slip, planted) = foot_slip(&first.samples, 2);
    eprintln!("planted foot speed over figure speed: median {slip:.3} over {planted} pairs");
    assert!(planted > 20);
    assert!(slip < 0.35, "the planted foot slides: {slip}");

    // The three pictured moments are three poses at three places.
    assert_eq!(first.shots.len(), 3);
    for (a, b) in [(0, 1), (1, 2), (0, 2)] {
        let moved = first.shots[a]
            .vertices
            .iter()
            .zip(&first.shots[b].vertices)
            .map(|(p, q)| (0..3).map(|i| (p[i] - q[i]).abs()).fold(0.0, f32::max))
            .fold(0.0, f32::max);
        assert!(moved > 0.1, "shots {a} and {b} look alike: {moved}");
    }

    let second = walk(&f);
    assert_eq!(first.log, second.log, "two runs agree");
    for (a, b) in first.shots.iter().zip(&second.shots) {
        assert_eq!(a.vertices, b.vertices);
    }

    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("skipped the pictures: no graphics adapter");
        return;
    };
    let places: Vec<Vec3> = first
        .shots
        .iter()
        .map(|s| {
            let t = s.scene.nodes.last().unwrap().transform;
            t.transform_point(Vec3::ZERO)
        })
        .collect();
    let centre = Sf2Basis::world_vec([
        (places[0].x + places[2].x) * 0.5,
        places[1].y + 1.0,
        (places[0].z + places[2].z) * 0.5,
    ]);
    let along = places[2] - places[0];
    let side = Vec3::new(-along.z, 0.0, along.x).normalize_or(Vec3::new(0.0, 0.0, 1.0));
    // Look from the side that stands toward `-z`.
    let side = if side.z > 0.0 { side.scale(-1.0) } else { side };
    let reach = along.length().max(8.0);
    let eye = centre + side.scale(reach * 0.85) + Vec3::new(0.0, reach * 0.35, 0.0);
    let camera = CameraSpec::named(
        "walk",
        Camera::look_at(eye, centre, Vec3::Y).with_clip(0.2, 2000.0),
    );
    let mut empty = first.base.clone();
    empty.camera = camera.clone();
    empty.nodes.last_mut().unwrap().transform = Mat4::from_scale(0.0);
    let bare = render(&context, &empty, &[]);
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/sf2-render");
    let mut pictures = Vec::new();
    for (shot, ms) in first.shots.iter().zip([0, 1500, 3000]) {
        let mut scene = shot.scene.clone();
        scene.camera = camera.clone();
        let picture = render(&context, &scene, &shot.updates);
        write_png(&out.join(format!("m2-walk-{ms}.png")), &picture).unwrap();
        let covered = differing(&picture, &bare, 24);
        eprintln!("m2-walk-{ms}: {covered} figure pixels");
        assert!(covered > 200, "the guard is on screen");
        pictures.push(picture);
    }
    assert!(differing(&pictures[0], &pictures[1], 24) > 200);
    assert!(differing(&pictures[1], &pictures[2], 24) > 200);
}

/// A guard of the `slow` walk type moves at 2.3, the walk entry's `distance`: the walk clip plays
/// at its own rate and the planted foot stands. (This is the reading of `distance` as the ground
/// speed the clip was made for; read as the length of a loop, the run clip would play at two
/// thirds of its rate at 4.8 and its planted foot slides worse.)
#[test]
fn m2_smoke_a_walking_guard_keeps_its_planted_foot_still() {
    let Some(f) = fixture() else { return };
    let (mut world, guard, goal) = walker(&f.world);
    world.set_figure_params(
        guard,
        FigureParams {
            walk: "slow".to_string(),
            ..FigureParams::default()
        },
    );
    let mut stage = Stage::new(&f);
    stage.add(&f, &world, guard, GUARD, 0);
    let bones = feet_bones(&stage.looks[&guard.0]);
    world.push_command(Command::Goto {
        entity: guard,
        target: goal,
    });
    let mut samples = Vec::new();
    for _ in 0..40 {
        stage.step(&f, &mut world);
        for k in 1..=SUB {
            samples.push(sample(
                &mut stage,
                &world,
                guard,
                &bones,
                k as f32 / SUB as f32,
            ));
        }
    }
    let (slip, planted) = foot_slip(&samples, 1);
    eprintln!("walking: planted foot speed over figure speed: median {slip:.3} over {planted}");
    assert!(planted > 100);
    assert!(slip < 0.25, "the planted foot slides: {slip}");
}

/// The guard and the archer `gap` units apart, with attacks of their own and nobody else about.
fn pair(f: &Fixture, gap: f32) -> (World, EntityId, EntityId) {
    let mut world = f.world.clone();
    let guard = placed(&world, GUARD.0)[0];
    let archer = placed(&world, ARCHER.0)[0];
    for id in [guard, archer] {
        let stats = FigureStats::from_values(60, 0, 0, 1, FigureClass::Other);
        assert!(world.attach_stats(id, stats));
    }
    let from = world.entity(guard).unwrap().position;
    {
        let e = world.entity_mut(archer).unwrap();
        e.position[0] = from[0] + gap;
        e.position[2] = from[2];
    }
    clear_around(&mut world, &[guard, archer]);
    (world, guard, archer)
}

fn entry(kind: u8, duration_ms: u32, damage: f32) -> AttackEntry {
    AttackEntry {
        duration_ms,
        kind,
        damage: vec![DamageRange {
            kind: 0,
            min: damage,
            max: damage,
        }],
    }
}

#[test]
fn m2_smoke_a_blow_lands_in_the_swing_and_the_victim_dies_and_lies() {
    let Some(f) = fixture() else { return };
    let (mut world, guard, archer) = pair(&f, 2.0);
    world.attach_attack(guard, entry(1, 1500, 25.0));
    let mut stage = Stage::new(&f);
    stage.add(&f, &world, guard, GUARD, 0);
    stage.add(&f, &world, archer, ARCHER, 2);
    let mut blows = 0;
    let mut died = None;
    let mut swings = 0;
    let mut dying = Vec::new();
    for _ in 0..600 {
        if world.running_job(guard) != Some(JobKind::HitMelee) && died.is_none() {
            world.push_command(Command::Attack {
                entity: guard,
                target: archer,
            });
        }
        let job = world.running_chain(guard).and_then(|c| c.job);
        stage.step(&f, &mut world);
        stage.frame(0.0);
        let status = stage.live.status(guard).unwrap().clone();
        for event in world.take_job_events() {
            match event {
                JobEvent::Blow {
                    tick,
                    job_start,
                    attacker,
                    ..
                } if attacker == guard => {
                    blows += 1;
                    let end = job
                        .or_else(|| world.running_chain(guard).and_then(|c| c.job))
                        .filter(|j| j.start == job_start)
                        .map(|j| j.end);
                    assert_eq!(status.vis_job, 8, "the swing is on");
                    if let Some(end) = end {
                        let share = (tick - job_start) as f32 / (end - job_start) as f32;
                        assert!(
                            (status.t - share).abs() < 1e-3,
                            "the clip stands at {} when the blow lands at {share}",
                            status.t
                        );
                        assert!((0.45..0.65).contains(&share));
                        swings += 1;
                    }
                }
                JobEvent::Died { entity, .. } if entity == archer => died = Some(world.tick()),
                _ => {}
            }
        }
        if died.is_some() {
            stage.frame(1.0);
            let s = stage.live.status(archer).unwrap().clone();
            dying.push(s);
            if dying.len() > 60 {
                break;
            }
        }
    }
    assert!(blows >= 2 && swings >= 1, "{blows} blows, {swings} checked");
    assert!(died.is_some(), "the archer dies");
    let last = dying.last().unwrap();
    eprintln!(
        "{blows} blows; death clip {:?}, t {:.3} .. {:.3} over {} ticks",
        last.clip,
        dying[0].t,
        last.t,
        dying.len()
    );
    assert!(dying.iter().all(|s| s.vis_job == 12 && !s.removed));
    assert!(dying.windows(2).all(|w| w[1].t >= w[0].t), "plays once");
    assert!((last.t - 1.0).abs() < 1e-6, "and the corpse holds the end");
    assert_eq!(dying[0].clip, last.clip);
    assert!(stage.live.notes().is_empty(), "{:?}", stage.live.notes());
}

#[test]
fn m2_smoke_an_archer_aims_then_shoots() {
    let Some(f) = fixture() else { return };
    let (mut world, guard, archer) = pair(&f, 9.0);
    world.attach_ranged(
        archer,
        RangedAttack {
            entry: entry(3, 2400, 1.0),
            min_range: 0.0,
            max_range: 14.0,
        },
    );
    let mut stage = Stage::new(&f);
    stage.add(&f, &world, guard, GUARD, 0);
    stage.add(&f, &world, archer, ARCHER, 2);
    world.push_command(Command::Attack {
        entity: archer,
        target: guard,
    });
    let mut jobs = Vec::new();
    for _ in 0..40 {
        stage.step(&f, &mut world);
        stage.frame(1.0);
        let s = stage.live.status(archer).unwrap();
        if jobs.last() != Some(&s.vis_job) {
            jobs.push(s.vis_job);
        }
        if s.vis_job == 15 || s.vis_job == 10 {
            // It faces its target, which stands along `x` from it.
            let to = world.entity(guard).unwrap().position[0]
                - world.entity(archer).unwrap().position[0];
            assert!(s.heading.0 * to > 0.0, "{:?} vs {to}", s.heading);
        }
    }
    eprintln!("the archer: {jobs:?}");
    assert_eq!(jobs, [15, 10, 0]);
    assert!(stage.live.notes().is_empty(), "{:?}", stage.live.notes());
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The cloth stays outside its wearer's body (RENDER-10-I, r68 cloth-r68; the owner's 11-17
//! review: "still clips through characters (e.g. Rohen's cape)").
//!
//! Each figure plays a cycle frame by frame through the real compute passes (the skinning, then
//! the cloth at a fixed 60 Hz step): standing, walking, running with two fast turns about, a stop
//! and a fight with a quarter turn. Every frame the free cloth particles (pin below
//! `FIRM_PIN`) are read back and measured against the body measured from the skinned mesh
//! (`ClothSource::posed_body`): how many are inside its surface and how deep. None may be deeper
//! than `SKIN_OFFSET` in any frame. The same is printed for the skinned cloth (cloth off: what the
//! original draws) as a reference. Shipped and HD meshes; its own binary (the HD switch is
//! process-wide).
//!
//! Skips without `SPELLFORCE_INSTALL` or a GPU adapter. The HD half runs when the curated game
//! folder has the refined meshes - `OPENFORCE_GAMEDATA`, else the shard's own conversion
//! (`GamedataDir::resolve_shard`), never the player's per-user cache (owner row 2026-11-25); with
//! no such folder the HD half is skipped and said so, instead of drawing the shipped mesh under
//! the HD name.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::cloth::{self, Penetration, SKIN_OFFSET};
use sf_render::figure_anim::ClipKind;
use sf_render::figure_motion::turn_toward;
use sf_render::gpu::GpuContext;
use sf_render::scene::{Vertex, VERTEX_BYTES};
use sf_render::skinning::{GpuSkinner, PosedRange};
use sf_render::{hd_models, Art, FigureModel, HeroLook, RestPose};
use std::f32::consts::PI;
use std::path::PathBuf;

const HZ: f32 = 60.0;
const CELL: f32 = 1.4;

/// The tests of this binary share two process-wide switches - the cloth's fixed step
/// (`cloth::set_fixed_step`) and the HD-model flag (`hd_models::set_hd_models`) - and each one
/// sets them and puts them back. Run side by side (the default test threads) the first to finish
/// reset the step to the real clock under the others and flipped the model set mid-cycle, so the
/// drawn-body count changed from run to run (shipped Rohen 573 / 741 / 1593 / 1818 px against the
/// bound of 1500 on the same code, the gate's failure). One test at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.join("data").join("GameData.cff").is_file())?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

/// Rohen (unit 1377, a cape over tunic and robe), the avatar in the two male robes and Tahira's
/// slit robe (female).
fn figures() -> Vec<(&'static str, sf_game::Figure, HeroLook)> {
    let avatar = |item: u16| {
        let mut equipment = [0u16; 16];
        equipment[2] = item;
        sf_game::Figure {
            owner: 1,
            unit_id: 0,
            equipment,
            ..sf_game::Figure::default()
        }
    };
    let rohen = sf_game::Figure {
        owner: 0,
        unit_id: 1377,
        ..sf_game::Figure::default()
    };
    vec![
        ("rohen 1377", rohen, HeroLook::default()),
        ("robe 578", avatar(578), HeroLook::default()),
        ("robe 573", avatar(573), HeroLook::default()),
        (
            "tahira 3264",
            avatar(3264),
            HeroLook {
                head: 1,
                female: true,
            },
        ),
    ]
}

/// One frame of the cycle: the clip and its time, the heading, the node's place.
struct Frame {
    clip: ClipKind,
    time: f32,
    yaw: f32,
    position: [f32; 3],
}

/// The cycle at 60 Hz: idle 0.5 s; walk 2 s; run 3 s, turning about at 1 s and back at 2 s (the
/// engine's turn rate, `turn_toward`); stop, idle 0.8 s; fight 1.5 s turning a quarter.
fn cycle(model: &FigureModel) -> Vec<Frame> {
    let speed = |kind: ClipKind, fallback: f32| {
        let d = model.clip_duration(kind).unwrap_or(0.0);
        let cells = model.walk_cycle(kind);
        if d > 0.05 && cells > 0.0 {
            cells * CELL / d
        } else {
            fallback
        }
    };
    let (walk, run) = (speed(ClipKind::Walk, 1.5), speed(ClipKind::Run, 4.0));
    let mut out = Vec::new();
    let (mut yaw, mut at) = (0.0f32, [0.0f32; 3]);
    let mut phase = |clip: ClipKind, seconds: f32, speed: f32, turns: &[(f32, f32)]| {
        let frames = (seconds * HZ).round() as usize;
        for k in 0..frames {
            let t = k as f32 / HZ;
            let want = turns
                .iter()
                .rev()
                .find(|(from, _)| t >= *from)
                .map(|(_, to)| *to);
            if let Some(to) = want {
                yaw = turn_toward(yaw, to, 1.0 / HZ);
            }
            at[0] += yaw.cos() * speed / HZ;
            at[2] += yaw.sin() * speed / HZ;
            out.push(Frame {
                clip,
                time: t,
                yaw,
                position: at,
            });
        }
    };
    phase(ClipKind::Idle, 0.5, 0.0, &[]);
    phase(ClipKind::Walk, 2.0, walk, &[]);
    phase(ClipKind::Run, 3.0, run, &[(1.0, PI), (2.0, 0.0)]);
    phase(ClipKind::Idle, 0.8, 0.0, &[]);
    phase(ClipKind::Attack, 1.5, 0.0, &[(0.3, PI * 0.5)]);
    out
}

/// The run's worst frame and how many frames had a particle deeper than the skin offset.
#[derive(Debug)]
struct Tally {
    frames: usize,
    deep_frames: usize,
    most_inside: usize,
    most_deep: usize,
    worst: f32,
    checked: usize,
}

impl Default for Tally {
    fn default() -> Self {
        Tally {
            frames: 0,
            deep_frames: 0,
            most_inside: 0,
            most_deep: 0,
            worst: f32::MIN,
            checked: 0,
        }
    }
}

impl Tally {
    fn add(&mut self, p: Penetration) {
        self.frames += 1;
        self.checked = p.checked;
        self.deep_frames += usize::from(p.deep > 0);
        self.most_inside = self.most_inside.max(p.inside);
        self.most_deep = self.most_deep.max(p.deep);
        self.worst = self.worst.max(p.worst);
    }
}

fn read_back(context: &GpuContext, vertex: &wgpu::Buffer, read: &wgpu::Buffer) -> Vec<Vertex> {
    let slice = read.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    context
        .device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .unwrap();
    let out: Vec<Vertex> = bytemuck::pod_collect_to_vec(&slice.get_mapped_range().unwrap());
    read.unmap();
    let _ = vertex;
    out
}

/// Play the cycle with the cloth on: the free cloth against the body, and the skinned cloth.
fn run(context: &GpuContext, model: &FigureModel) -> Option<(Tally, Tally)> {
    cloth::set_enabled(true);
    let source = model.cloth_source()?;
    let device = &context.device;
    let queue = &context.queue;
    let bind = model.pose_blended_carry_rest(None, None, 0.0, None, RestPose::default());
    let size = (bind.len() * VERTEX_BYTES) as u64;
    let vertex = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test vertices"),
        size,
        usage: wgpu::BufferUsages::VERTEX
            | wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    queue.write_buffer(&vertex, 0, bytemuck::cast_slice(&bind));
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut skinner = GpuSkinner::new(device);
    let (mut sim, mut skinned) = (Tally::default(), Tally::default());
    for frame in cycle(model) {
        let duration = model.clip_duration(frame.clip).unwrap_or(1.0).max(0.05);
        let to = Some((frame.clip, frame.time % duration));
        let pose = model.skin_pose(to, None, frame.yaw, None, RestPose::default())?;
        skinned.add(source.penetration(&pose, &pose.cpu_vertices()));
        skinner.queue(0, pose.clone());
        let mut encoder = device.create_command_encoder(&Default::default());
        skinner.encode(
            device,
            queue,
            &mut encoder,
            |_| {
                Some(PosedRange {
                    buffer: vertex.clone(),
                    offset: 0,
                    size,
                })
            },
            |_| Some(frame.position),
        );
        encoder.copy_buffer_to_buffer(&vertex, 0, &read, 0, size);
        queue.submit(Some(encoder.finish()));
        let drawn = read_back(context, &vertex, &read);
        let measured = source.penetration(&pose, &drawn);
        if measured.deep > 0 && std::env::var_os("CLOTH_COLLISION_DEBUG").is_some() {
            let body = source.posed_body(&pose);
            for p in source.particles.iter().filter(|p| p.pin < cloth::FIRM_PIN) {
                let at = drawn[p.vertex as usize].position;
                let depths = body.depths(at);
                if depths.iter().any(|d| *d > SKIN_OFFSET) {
                    let skinned = pose.cpu_vertices()[p.vertex as usize].position;
                    println!(
                        "  frame {} {:?} t {:.2} yaw {:.2}: vertex {} pin {:.2} at {at:?} \
                         skinned {skinned:?} depths {:?} skinned depths {:?}",
                        sim.frames,
                        frame.clip,
                        frame.time,
                        frame.yaw,
                        p.vertex,
                        p.pin,
                        depths
                            .iter()
                            .map(|d| (d * 1000.0).round())
                            .collect::<Vec<_>>(),
                        body.depths(skinned)
                            .iter()
                            .map(|d| (d * 1000.0).round())
                            .collect::<Vec<_>>()
                    );
                }
            }
        }
        sim.add(measured);
    }
    Some((sim, skinned))
}

/// The cloth's cost with nine cloth figures (eight Rohens out of step and the avatar in robe
/// 578), 300 frames each with the cloth off and on: the CPU time of the skinning pass's encode
/// (the cloth's job headers and dispatches ride in it) and the time from submit to the GPU's
/// finish. Prints the means; a measurement, not a gate (RENDER-10-C, r68).
#[test]
#[ignore = "heavy: cloth cost bench, about a minute with a GPU"]
fn cloth_cost_bench() {
    let _one_at_a_time = serial();
    let Some(art) = art() else {
        println!("skip: SPELLFORCE_INSTALL absent");
        return;
    };
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skip: no GPU adapter");
        return;
    };
    hd_models::set_hd_models(std::env::var_os("CLOTH_BENCH_HD").is_some());
    if std::env::var_os("CLOTH_BENCH_HD").is_some() && !curated(&art) {
        return;
    }
    cloth::set_fixed_step(Some(1.0 / HZ));
    let (device, queue) = (&context.device, &context.queue);
    let mut models = Vec::new();
    if std::env::var_os("BENCH_BODIES").is_some() {
        for _ in 0..3 {
            models.push(bare_hero(&art).unwrap());
        }
    }
    for (label, figure, look) in figures().into_iter().take(2) {
        let recipe = art.dress(&figure, look).unwrap();
        let copies = if label.starts_with("rohen") { 8 } else { 1 };
        for _ in 0..copies {
            models.push(FigureModel::load(&art, &recipe).unwrap());
        }
    }
    let buffers: Vec<(wgpu::Buffer, u64)> = models
        .iter()
        .map(|m| {
            let bind = m.pose_blended_carry_rest(None, None, 0.0, None, RestPose::default());
            let size = (bind.len() * VERTEX_BYTES) as u64;
            let b = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("bench vertices"),
                size,
                usage: wgpu::BufferUsages::VERTEX
                    | wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&b, 0, bytemuck::cast_slice(&bind));
            (b, size)
        })
        .collect();
    let mut skinner = GpuSkinner::new(device);
    // `BENCH_NEAR=1`: the figures stand 1.2 m apart (each meets its neighbours), else 3 m;
    // `BENCH_BODIES=1` adds three bare heroes, the plain bodies a cape may meet.
    let bodies = if std::env::var_os("BENCH_BODIES").is_some() {
        3
    } else {
        0
    };
    let still = std::env::var_os("BENCH_STILL").is_some();
    let spacing = if std::env::var_os("BENCH_NEAR").is_some() {
        1.2
    } else {
        3.0
    };
    for (on, extras) in [
        (false, true),
        (true, false),
        (true, true),
        (false, true),
        (true, false),
        (true, true),
    ] {
        cloth::set_enabled(on);
        cloth::set_extra_collision(extras);
        let (mut cpu, mut gpu) = (Vec::new(), Vec::new());
        let frames = 600;
        for f in 0..frames {
            for (k, m) in models.iter().enumerate() {
                // `BENCH_STILL=1`: the bare heroes are posed once, as idle figures are in the game.
                if still && f > 0 && k < bodies {
                    continue;
                }
                let d = m.clip_duration(ClipKind::Run).unwrap_or(1.0).max(0.05);
                let t = (f as f32 / HZ + k as f32 * 0.13) % d;
                let yaw = (f as f32 / HZ * 2.0 + k as f32).sin() * 2.0;
                let pose = m
                    .skin_pose(
                        Some((ClipKind::Run, t)),
                        None,
                        yaw,
                        None,
                        RestPose::default(),
                    )
                    .unwrap();
                skinner.queue(k, pose);
            }
            let mut encoder = device.create_command_encoder(&Default::default());
            let start = std::time::Instant::now();
            skinner.encode(
                device,
                queue,
                &mut encoder,
                |k| {
                    buffers.get(k).map(|(b, size)| PosedRange {
                        buffer: b.clone(),
                        offset: 0,
                        size: *size,
                    })
                },
                |k| Some([k as f32 * spacing, 0.0, f as f32 * 0.05]),
            );
            let encoded = start.elapsed().as_secs_f64();
            queue.submit(Some(encoder.finish()));
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: None,
                })
                .unwrap();
            let done = start.elapsed().as_secs_f64();
            if f >= 30 {
                cpu.push(encoded * 1000.0);
                gpu.push((done - encoded) * 1000.0);
            }
        }
        // Medians: the machine is shared, the means carry its spikes.
        let median = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        println!(
            "{} figures, cloth {}, extras {}: encode (CPU) median {:.3} ms/frame, submit to finish median \
             {:.3} ms/frame",
            models.len(),
            if on { "on " } else { "off" },
            if extras { "on" } else { "off" },
            median(&mut cpu),
            median(&mut gpu)
        );
    }
    cloth::set_enabled(false);
    cloth::set_fixed_step(None);
    hd_models::set_hd_models(false);
}

/// Point the model loader and the art at the curated game folder a test may read:
/// `OPENFORCE_GAMEDATA`, else the shard's own conversion - never the player's per-user cache
/// (owner row 2026-11-25: a test routine works in its shard). `false` when there is none, and the
/// HD half of a cycle is then skipped with a printed reason instead of drawing the shipped mesh
/// under the HD name (which passed the HD bounds on shipped geometry).
fn curated(art: &Art) -> bool {
    let Some(gamedata) = sf_assets::GamedataDir::resolve_shard() else {
        println!("skip: no curated game folder ({})", sf_assets::SHARD_HINT);
        return false;
    };
    art.set_curated_textures(Some(gamedata.clone()));
    hd_models::set_gamedata_dir(gamedata);
    true
}

#[test]
fn the_cloth_stays_outside_its_wearers_body() {
    let _one_at_a_time = serial();
    let Some(art) = art() else {
        println!("skip: SPELLFORCE_INSTALL absent");
        return;
    };
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skip: no GPU adapter");
        return;
    };
    let hd_available = curated(&art);
    cloth::set_fixed_step(Some(1.0 / HZ));
    let mut failures = Vec::new();
    let mut ran = 0;
    for hd in [false, true] {
        if hd && !hd_available {
            continue;
        }
        hd_models::set_hd_models(hd);
        for (label, figure, look) in figures() {
            let Some(recipe) = art.dress(&figure, look) else {
                failures.push(format!("{label}: not dressed"));
                continue;
            };
            let model = FigureModel::load(&art, &recipe).unwrap();
            let Some((sim, skinned)) = run(&context, &model) else {
                failures.push(format!("{label} hd {hd}: no cloth"));
                continue;
            };
            ran += 1;
            println!(
                "{label:<12} hd {hd:<5} {} free particles, {} frames | cloth: most inside {:3}, \
                 most deeper than skin {:3}, frames with one {:3}, worst {:6.1} mm | skinned: \
                 most inside {:3}, worst {:6.1} mm",
                sim.checked,
                sim.frames,
                sim.most_inside,
                sim.most_deep,
                sim.deep_frames,
                sim.worst * 1000.0,
                skinned.most_inside,
                skinned.worst * 1000.0
            );
            if sim.worst > SKIN_OFFSET {
                failures.push(format!(
                    "{label} hd {hd}: {} of {} frames had cloth deeper than the skin offset \
                     (up to {} particles, worst {:.1} mm)",
                    sim.deep_frames,
                    sim.frames,
                    sim.most_deep,
                    sim.worst * 1000.0
                ));
            }
        }
    }
    hd_models::set_hd_models(false);
    cloth::set_fixed_step(None);
    // Four figures on the shipped meshes, and four more when the curated folder gave the HD ones.
    assert!(
        ran >= 4 * (1 + usize::from(hd_available)),
        "too few figures ran (HD folder: {hd_available}): {failures:?}"
    );
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Rohen in the two-handed sword (item 2341) and the Lemurian shield (item 701) on his hands: a
/// rigid weapon and shield hung on the hand and forearm bones (RENDER-10-J).
fn rohen_with_gear(art: &Art) -> Option<FigureModel> {
    let rohen = sf_game::Figure {
        owner: 0,
        unit_id: 1377,
        ..sf_game::Figure::default()
    };
    let mut recipe = art.dress(&rohen, HeroLook::default())?;
    let mut equipment = [0u16; 16];
    equipment[1] = 2341;
    equipment[3] = 701;
    let gear = sf_game::Figure {
        owner: 1,
        equipment,
        ..sf_game::Figure::default()
    };
    recipe
        .attachments
        .extend(art.dress(&gear, HeroLook::default())?.attachments);
    FigureModel::load(art, &recipe).ok()
}

/// A bare hero body (no cloth): another figure for a cape to meet.
fn bare_hero(art: &Art) -> Option<FigureModel> {
    let bare = sf_game::Figure {
        owner: 1,
        unit_id: 0,
        ..sf_game::Figure::default()
    };
    FigureModel::load(art, &art.dress(&bare, HeroLook::default())?).ok()
}

/// What a frame of [`play`] hands the measurement: the cloth figure's pose and the vertices the
/// cloth pass drew, the other figure's pose.
struct Seen<'a> {
    pose: &'a sf_render::skinning::SkinPose,
    drawn: &'a [Vertex],
    other: Option<&'a sf_render::skinning::SkinPose>,
}

/// Play `frames` of `a` (mesh 0, at each frame's place) beside an optional still figure `b`
/// (mesh 1, idle, at its place) through the real passes, calling `measure` each frame.
fn play(
    context: &GpuContext,
    a: &FigureModel,
    b: Option<(&FigureModel, [f32; 3])>,
    frames: &[Frame],
    mut measure: impl FnMut(&Seen<'_>),
) -> Option<()> {
    cloth::set_enabled(true);
    let device = &context.device;
    let queue = &context.queue;
    let make = |model: &FigureModel| {
        let bind = model.pose_blended_carry_rest(None, None, 0.0, None, RestPose::default());
        let size = (bind.len() * VERTEX_BYTES) as u64;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test vertices"),
            size,
            usage: wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buffer, 0, bytemuck::cast_slice(&bind));
        (buffer, size)
    };
    let (buffer_a, size_a) = make(a);
    let buffer_b = b.map(|(m, _)| make(m));
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test readback"),
        size: size_a,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut skinner = GpuSkinner::new(device);
    for frame in frames {
        let duration = a.clip_duration(frame.clip).unwrap_or(1.0).max(0.05);
        let to = Some((frame.clip, frame.time % duration));
        let pose = a.skin_pose(to, None, frame.yaw, None, RestPose::default())?;
        skinner.queue(0, pose.clone());
        let other = match b {
            Some((m, _)) => {
                let p = m.skin_pose(
                    Some((ClipKind::Idle, 0.0)),
                    None,
                    0.0,
                    None,
                    RestPose::default(),
                )?;
                skinner.queue(1, p.clone());
                Some(p)
            }
            None => None,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        skinner.encode(
            device,
            queue,
            &mut encoder,
            |mesh| {
                let (buffer, size) = if mesh == 0 {
                    (&buffer_a, size_a)
                } else {
                    let (x, s) = buffer_b.as_ref()?;
                    (x, *s)
                };
                Some(PosedRange {
                    buffer: buffer.clone(),
                    offset: 0,
                    size,
                })
            },
            |mesh| match (mesh, b) {
                (0, _) => Some(frame.position),
                (1, Some((_, at))) => Some(at),
                _ => None,
            },
        );
        encoder.copy_buffer_to_buffer(&buffer_a, 0, &read, 0, size_a);
        queue.submit(Some(encoder.finish()));
        let drawn = read_back(context, &buffer_a, &read);
        measure(&Seen {
            pose: &pose,
            drawn: &drawn,
            other: other.as_ref(),
        });
    }
    Some(())
}

/// The pixel of [`Views`], metres.
const PIXEL: f32 = 0.005;
/// How much nearer than the cloth a body fragment must be to show through it, metres.
const SHOW_THROUGH: f32 = 0.004;
/// How far behind the body's front the cloth may be to count: deeper, it is a panel behind a
/// limb (the back of a skirt), not cloth inside the body's skin.
const SHOW_DEPTH: f32 = 0.03;

/// The figure drawn from four sides (orthographic, along +x, -x, +z, -z of figure space) into
/// two depth buffers each: the nearest cloth fragment and the nearest body fragment.
struct Views {
    w: usize,
    h: usize,
    cloth: Vec<f32>,
    body: Vec<f32>,
}

impl Views {
    const SIDES: usize = 4;

    fn draw(vertices: &[Vertex], indices: &[u32], is_cloth: &[bool]) -> Views {
        let (w, h) = ((3.0 / PIXEL) as usize, (2.8 / PIXEL) as usize);
        let n = Self::SIDES * w * h;
        let mut views = Views {
            w,
            h,
            cloth: vec![f32::MAX; n],
            body: vec![f32::MAX; n],
        };
        // (view direction, right) in figure space (y up).
        let sides: [([f32; 3], [f32; 3]); Self::SIDES] = [
            ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
            ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
            ([0.0, 0.0, -1.0], [-1.0, 0.0, 0.0]),
        ];
        let dot3 = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        for tri in indices.as_chunks::<3>().0 {
            let [a, b, c] = tri.map(|v| v as usize);
            if a >= vertices.len() || b >= vertices.len() || c >= vertices.len() {
                continue;
            }
            let cloth = is_cloth[a] || is_cloth[b] || is_cloth[c];
            for (s, (dir, right)) in sides.iter().enumerate() {
                let pt = |k: usize| {
                    let p = vertices[k].position;
                    (
                        (dot3(p, *right) + 1.5) / PIXEL,
                        (2.6 - p[1]) / PIXEL,
                        dot3(p, *dir),
                    )
                };
                let (p0, p1, p2) = (pt(a), pt(b), pt(c));
                let area = (p1.0 - p0.0) * (p2.1 - p0.1) - (p2.0 - p0.0) * (p1.1 - p0.1);
                if area.abs() < 1e-6 {
                    continue;
                }
                let x0 = p0.0.min(p1.0).min(p2.0).floor().max(0.0) as usize;
                let x1 = (p0.0.max(p1.0).max(p2.0).ceil() as usize).min(w - 1);
                let y0 = p0.1.min(p1.1).min(p2.1).floor().max(0.0) as usize;
                let y1 = (p0.1.max(p1.1).max(p2.1).ceil() as usize).min(h - 1);
                for y in y0..=y1 {
                    for x in x0..=x1 {
                        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                        let w0 = ((p1.0 - px) * (p2.1 - py) - (p2.0 - px) * (p1.1 - py)) / area;
                        let w1 = ((p2.0 - px) * (p0.1 - py) - (p0.0 - px) * (p2.1 - py)) / area;
                        let w2 = 1.0 - w0 - w1;
                        if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                            continue;
                        }
                        let z = w0 * p0.2 + w1 * p1.2 + w2 * p2.2;
                        let i = (s * h + y) * w + x;
                        let buffer = if cloth {
                            &mut views.cloth
                        } else {
                            &mut views.body
                        };
                        if z < buffer[i] {
                            buffer[i] = z;
                        }
                    }
                }
            }
        }
        views
    }

    /// The pixels where `self` shows the body in front of cloth that lies at that pixel while
    /// `reference` showed the cloth there: the body through the cloth.
    fn through(&self, reference: &Views) -> usize {
        (0..self.cloth.len())
            .filter(|&i| {
                self.cloth[i] < f32::MAX
                    && self.body[i] < self.cloth[i] - SHOW_THROUGH
                    && self.cloth[i] - self.body[i] < SHOW_DEPTH
                    && reference.cloth[i] < reference.body[i]
            })
            .count()
    }

    /// The four sides side by side as a PPM (blue cloth in front, grey body, red the body
    /// through the cloth), for looking at.
    fn write_ppm(&self, reference: &Views, file: &std::path::Path) {
        let (w, h) = (self.w, self.h);
        let mut out = format!("P6\n{} {}\n255\n", w * Self::SIDES, h).into_bytes();
        for y in 0..h {
            for s in 0..Self::SIDES {
                for x in 0..w {
                    let i = (s * h + y) * w + x;
                    let (c, b) = (self.cloth[i], self.body[i]);
                    let through = c < f32::MAX
                        && b < c - SHOW_THROUGH
                        && c - b < SHOW_DEPTH
                        && reference.cloth[i] < reference.body[i];
                    let rgb = if through {
                        [255, 0, 0]
                    } else if c < b {
                        [60, 60, 200]
                    } else if b < f32::MAX {
                        [150, 150, 150]
                    } else {
                        [255, 255, 255]
                    };
                    out.extend_from_slice(&rgb);
                }
            }
        }
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, out).unwrap();
    }
}

/// The cycle seen from four sides: per frame, the pixels where the body shows through the
/// simulated cloth that covered it in the skinned pose. Returns (frames with any, the most in
/// one frame, the sum) and the worst frame.
fn seen_through_run(
    context: &GpuContext,
    model: &FigureModel,
) -> Option<(usize, usize, usize, usize)> {
    let source = model.cloth_source()?;
    let count = model.mesh.vertices.len();
    let mut is_cloth = vec![false; count];
    for v in &source.verts {
        if let Some(c) = is_cloth.get_mut(v[0] as usize) {
            *c = true;
        }
    }
    let indices = &model.mesh.indices;
    let (mut frames, mut most, mut sum, mut worst, mut k) = (0, 0, 0, 0, 0);
    play(context, model, None, &cycle(model), |seen| {
        let posed = seen.pose.cpu_vertices();
        let skinned = Views::draw(&posed, indices, &is_cloth);
        let drawn = Views::draw(seen.drawn, indices, &is_cloth);
        let n = drawn.through(&skinned);
        let chosen = std::env::var("CLOTH_SEEN_FRAME")
            .ok()
            .and_then(|f| f.parse::<usize>().ok());
        if n > most || chosen == Some(k) {
            if chosen.is_none() || chosen == Some(k) {
                most = most.max(n);
                worst = k;
            }
            if let Some(dir) =
                std::env::var_os("CLOTH_SEEN_DUMP").filter(|_| chosen.is_none_or(|f| f == k))
            {
                let dir = std::path::Path::new(&dir);
                drawn.write_ppm(
                    &skinned,
                    &dir.join(format!("{}_{}_sim.ppm", model.name, count)),
                );
                skinned.write_ppm(
                    &skinned,
                    &dir.join(format!("{}_{}_skinned.ppm", model.name, count)),
                );
            }
        }
        frames += usize::from(n > 0);
        sum += n;
        k += 1;
    })?;
    Some((frames, most, sum, worst))
}

/// The owner's 11-18 review: "Not fixed". The capsule test above passed while in the window
/// Rohen's robe showed through his cape in a turn and a striding shin came out through a robe's
/// skirt: it measured only the particles against the capsules, and the particles were outside.
/// What the player sees is the drawn triangles against the drawn body. This draws the figure
/// from four sides each frame (`Views`) and counts the 5 mm pixels where the body is in front of
/// cloth lying inside its skin (within `SHOW_DEPTH`) where the skinned cloth covered the body.
///
/// Base (r70 main) against the clearance and contact rules (RENDER-10-K), pixels over the
/// 468-frame cycle: HD Rohen 3699 -> 355, robe 578 223923 -> 658, robe 573 355320 -> 13829,
/// Tahira 209041 -> 26673; shipped Rohen 5296 -> 573.
#[test]
fn the_cloth_stays_outside_the_drawn_body() {
    let _one_at_a_time = serial();
    let Some(art) = art() else {
        println!("skip: SPELLFORCE_INSTALL absent");
        return;
    };
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skip: no GPU adapter");
        return;
    };
    let hd_available = curated(&art);
    cloth::set_fixed_step(Some(1.0 / HZ));
    let (mut ran, mut failures) = (0, Vec::new());
    for hd in [false, true] {
        if hd && !hd_available {
            continue;
        }
        hd_models::set_hd_models(hd);
        for (label, figure, look) in figures() {
            if std::env::var("CLOTH_ONLY").is_ok_and(|only| !label.starts_with(&only)) {
                continue;
            }
            let Some(recipe) = art.dress(&figure, look) else {
                continue;
            };
            let model = FigureModel::load(&art, &recipe).unwrap();
            let Some((frames, most, sum, worst)) = seen_through_run(&context, &model) else {
                continue;
            };
            ran += 1;
            println!(
                "{label:<12} hd {hd:<5} seen: body through the cloth in {frames:3} frames, \
                 most {most:5} px (5 mm) in frame {worst}, {sum} px in all"
            );
            // Rohen's cape (the owner's case) in both meshes; the robes on the HD mesh, the
            // owner's default (the shipped robes' 36..43 particles are too coarse; Tahira's
            // shipped slit opens wider than skinned, RENDER-10-K limits).
            let bound = if label.starts_with("rohen") {
                Some(1_500)
            } else if hd {
                Some(40_000)
            } else {
                None
            };
            if let Some(b) = bound.filter(|b| sum > *b) {
                failures.push(format!(
                    "{label} hd {hd}: {sum} px through the cloth (at most {b})"
                ));
            }
        }
    }
    hd_models::set_hd_models(false);
    cloth::set_fixed_step(None);
    if std::env::var_os("CLOTH_ONLY").is_none() {
        // Four figures on the shipped meshes (Rohen twice: the cape), and four more with the
        // curated folder's HD meshes.
        assert!(
            ran >= 4 * (1 + usize::from(hd_available)),
            "too few figures ran (HD folder: {hd_available})"
        );
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// RENDER-10-L: a figure whose refined mesh has too many points for one cloth keeps its cloth. Its
/// particles are the shipped mesh's, outside the body as theirs, and the refined points between
/// them let no more of the body through than the flat polygons they stand for.
#[test]
fn a_figure_too_fine_for_one_cloth_hangs_it_on_the_files_polygons() {
    let _one_at_a_time = serial();
    let Some(art) = art() else {
        println!("skip: SPELLFORCE_INSTALL absent");
        return;
    };
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skip: no GPU adapter");
        return;
    };
    if !curated(&art) {
        return;
    }
    cloth::set_fixed_step(Some(1.0 / HZ));
    let mut failures = Vec::new();
    // Three robes of a cape and a skirt, a deathknight, the dryad boss, Bonecrusher.
    for unit in [1308u16, 1005, 920, 564, 2838, 592] {
        let recipe = art.recipe(unit).unwrap();
        if hd_models::file_polygons(&recipe.meshes[0]).is_none() {
            println!("skip: {} was converted without the table", recipe.meshes[0]);
            continue;
        }
        let [flat, fine] = [false, true].map(|hd| {
            hd_models::set_hd_models(hd);
            let model = FigureModel::load(&art, &recipe).unwrap();
            let counts = model.cloth_source().map(|c| c.counts());
            let seen = seen_through_run(&context, &model).map(|(_, _, sum, _)| sum);
            let worst = run(&context, &model).map(|(sim, _)| sim.worst);
            println!("unit {unit} hd {hd}: {counts:?}, {seen:?} px in all, worst {worst:?} m");
            if hd {
                let parted = parted_copies(&context, &model);
                println!("unit {unit}: copies of a place that part: {parted:?}");
                if parted != Some((0, 0)) {
                    failures.push(format!("unit {unit}: copies part: {parted:?}"));
                }
            }
            (counts.unwrap_or_default(), seen, worst)
        });
        if fine.0 .0 != flat.0 .0 || fine.0 .2 <= flat.0 .2 {
            failures.push(format!("unit {unit}: {:?} against {:?}", fine.0, flat.0));
        }
        if fine.1 > flat.1 || fine.1.is_none() {
            failures.push(format!(
                "unit {unit}: more body through than flat: {fine:?} {flat:?}"
            ));
        }
        if fine.2.is_none_or(|worst| worst > SKIN_OFFSET) {
            failures.push(format!("unit {unit}: cloth in the body: {fine:?}"));
        }
    }
    hd_models::set_hd_models(false);
    cloth::set_fixed_step(None);
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The places of a coarse cloth whose copies (a uv seam, a fold, two submeshes) hang on it by
/// different entries, and the most copies drawn off their place in one frame of the cycle.
fn parted_copies(context: &GpuContext, model: &FigureModel) -> Option<(usize, usize)> {
    use std::collections::BTreeMap;
    let source = model.cloth_source()?;
    let entry: BTreeMap<u32, [u32; 2]> =
        source.verts.iter().map(|v| (v[0], [v[1], v[2]])).collect();
    let mut places: BTreeMap<(usize, [u32; 3]), Vec<u32>> = BTreeMap::new();
    for (part, range) in model.part_vertex_ranges().iter().enumerate() {
        for v in range.clone() {
            let at = model.mesh.vertices[v].position.map(f32::to_bits);
            places.entry((part, at)).or_default().push(v as u32);
        }
    }
    places.retain(|_, all| all.len() > 1 && all.iter().any(|v| entry.contains_key(v)));
    let other = |all: &&Vec<u32>| all.iter().any(|v| entry.get(v) != entry.get(&all[0]));
    let mixed = places.values().filter(other).count();
    let mut off = 0;
    play(context, model, None, &cycle(model), |seen| {
        let at = |v: u32| seen.drawn[v as usize].position;
        let parted = places
            .values()
            .flat_map(|all| all.iter().map(move |&v| (v, all[0])))
            .filter(|&(v, first)| at(v) != at(first));
        off = off.max(parted.count());
    })?;
    Some((mixed, off))
}

/// How deep the free cloth went into the figure's sword and shield over the cycle: the deepest
/// particle (metres, negative = all outside) and the frames with one deeper than the skin.
fn item_depths(
    context: &GpuContext,
    model: &FigureModel,
    extras: bool,
) -> Option<(f32, usize, usize)> {
    item_depths_dumped(context, model, extras, None).map(|r| (r.0, r.1, r.2))
}

/// [item_depths], and the frame of the cycle where the cape was deepest in the gear; with
/// `dump` (a frame and a file) that frame's vertices are written out for a picture: lines of
/// `kind x y z` (c cloth, i gear, b body), figure space.
fn item_depths_dumped(
    context: &GpuContext,
    model: &FigureModel,
    extras: bool,
    dump: Option<(usize, &std::path::Path)>,
) -> Option<(f32, usize, usize, usize)> {
    cloth::set_extra_collision(extras);
    let source = model.cloth_source()?;
    let items = source.body_capsules..source.capsules.len();
    let (mut worst, mut deep_frames, mut frames, mut worst_frame) = (f32::MIN, 0usize, 0usize, 0);
    let all = cycle(model);
    let ranges = model.part_vertex_ranges();
    play(context, model, None, &all, |seen| {
        let body = source.posed_body(seen.pose);
        let mut deep = false;
        let before = worst;
        for p in source.particles.iter().filter(|p| p.pin < cloth::FIRM_PIN) {
            let at = seen.drawn[p.vertex as usize].position;
            let d = body
                .depths(at)
                .into_iter()
                .enumerate()
                .filter(|(i, _)| items.contains(i))
                .map(|(_, d)| d)
                .fold(f32::MIN, f32::max);
            worst = worst.max(d);
            deep |= d > SKIN_OFFSET;
        }
        if worst > before {
            worst_frame = frames;
        }
        if let Some((at, file)) = dump.filter(|d| d.0 == frames) {
            let mut text = String::new();
            let cloth: std::collections::BTreeSet<u32> =
                source.verts.iter().map(|v| v[0]).collect();
            let items: Vec<std::ops::Range<usize>> = ranges.iter().rev().take(2).cloned().collect();
            let _ = at;
            for (k, v) in seen.drawn.iter().enumerate() {
                let kind = if cloth.contains(&(k as u32)) {
                    'c'
                } else if items.iter().any(|r| r.contains(&k)) {
                    'i'
                } else {
                    'b'
                };
                let q = v.position;
                text.push_str(&format!("{kind} {} {} {}\n", q[0], q[1], q[2]));
            }
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        frames += 1;
        deep_frames += usize::from(deep);
    })?;
    cloth::set_extra_collision(true);
    Some((worst, deep_frames, frames, worst_frame))
}

/// A cape hanging on Rohen with a bare hero standing in it (his node at the cape's hem): how
/// deep the free cloth went into the other body, with the extra collision off and on.
fn neighbour_depths(
    context: &GpuContext,
    cloth_model: &FigureModel,
    other: &FigureModel,
    extras: bool,
) -> Option<(f32, usize)> {
    cloth::set_extra_collision(extras);
    let source = cloth_model.cloth_source()?;
    let still = Frame {
        clip: ClipKind::Idle,
        time: 0.0,
        yaw: 0.0,
        position: [0.0; 3],
    };
    let pose0 = cloth_model.skin_pose(
        Some((ClipKind::Idle, 0.0)),
        None,
        0.0,
        None,
        RestPose::default(),
    )?;
    let skinned = pose0.cpu_vertices();
    let free: Vec<[f32; 3]> = source
        .particles
        .iter()
        .filter(|p| p.pin < 0.05)
        .map(|p| skinned[p.vertex as usize].position)
        .collect();
    let n = free.len().max(1) as f32;
    // Figure space is x, up, z: the hero stands where the free hem hangs.
    let at = [
        free.iter().map(|p| p[0]).sum::<f32>() / n,
        0.0,
        free.iter().map(|p| p[2]).sum::<f32>() / n,
    ];
    let other_source = other.cloth_source()?;
    eprintln!(
        "other: {} capsules, {} body",
        other_source.capsules.len(),
        other_source.body_capsules
    );
    let frames: Vec<Frame> = (0..180)
        .map(|k| Frame {
            clip: still.clip,
            time: k as f32 / HZ,
            yaw: 0.0,
            position: [0.0; 3],
        })
        .collect();
    let (mut worst, mut deep) = (f32::MIN, 0usize);
    play(context, cloth_model, Some((other, at)), &frames, |seen| {
        let Some(other_pose) = seen.other else { return };
        let body = other_source.posed_body(other_pose);
        eprintln!(
            "posed {} palette {} parts {:?}",
            body.len(),
            other_pose.palette.len(),
            other_pose.parts
        );
        for p in source.particles.iter().filter(|p| p.pin < cloth::FIRM_PIN) {
            let v = seen.drawn[p.vertex as usize].position;
            let d = body.depth([v[0] - at[0], v[1] - at[1], v[2] - at[2]]);
            worst = worst.max(d);
            deep += usize::from(d > SKIN_OFFSET);
        }
    })?;
    cloth::set_extra_collision(true);
    Some((worst, deep))
}

#[test]
fn the_cape_stays_out_of_the_sword_and_shield() {
    let _one_at_a_time = serial();
    let Some(art) = art() else {
        println!("skip: SPELLFORCE_INSTALL absent");
        return;
    };
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skip: no GPU adapter");
        return;
    };
    cloth::set_fixed_step(Some(1.0 / HZ));
    hd_models::set_hd_models(false);
    let model = rohen_with_gear(&art).expect("Rohen in his gear");
    let source = model.cloth_source().expect("Rohen's cape");
    assert!(
        source.capsules.len() > source.body_capsules,
        "the sword and shield have capsules ({} of {})",
        source.capsules.len() - source.body_capsules,
        source.capsules.len()
    );
    let off = item_depths(&context, &model, false).unwrap();
    let on = item_depths(&context, &model, true).unwrap();
    if let Some(dir) = std::env::var_os("CLOTH_R70_DUMP") {
        let frame = item_depths_dumped(&context, &model, false, None).unwrap().3;
        for (name, extras) in [("before", false), ("after", true)] {
            let file = std::path::Path::new(&dir).join(format!("items_{name}.txt"));
            item_depths_dumped(&context, &model, extras, Some((frame, &file))).unwrap();
        }
        println!("dumped frame {frame}");
    }
    println!(
        "items: off worst {:.1} mm, {} of {} frames deep | on worst {:.1} mm, {} frames deep",
        off.0 * 1000.0,
        off.1,
        off.2,
        on.0 * 1000.0,
        on.1
    );
    cloth::set_fixed_step(None);
    assert!(off.1 > 0, "the base lets the cape through the gear");
    assert!(on.0 <= SKIN_OFFSET, "worst {:.1} mm", on.0 * 1000.0);
}

#[test]
fn the_cape_stays_out_of_a_figure_standing_in_it() {
    let _one_at_a_time = serial();
    let Some(art) = art() else {
        println!("skip: SPELLFORCE_INSTALL absent");
        return;
    };
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skip: no GPU adapter");
        return;
    };
    cloth::set_fixed_step(Some(1.0 / HZ));
    hd_models::set_hd_models(false);
    let cape = rohen_with_gear(&art).expect("Rohen");
    let other = bare_hero(&art).expect("a bare hero");
    let off = neighbour_depths(&context, &cape, &other, false).unwrap();
    let on = neighbour_depths(&context, &cape, &other, true).unwrap();
    println!(
        "neighbour: off worst {:.1} mm, {} deep | on worst {:.1} mm, {} deep",
        off.0 * 1000.0,
        off.1,
        on.0 * 1000.0,
        on.1
    );
    cloth::set_fixed_step(None);
    // One particle may stay: it is squeezed between the other body and the wearer's own, which
    // the cloth pass resolves in the wearer's favour (RENDER-10-J).
    assert!(off.1 >= 10, "the base lets the cape through the figure");
    assert!(on.1 * 5 <= off.1, "{} deep against {}", on.1, off.1);
    assert!(on.0 <= 0.025, "worst {:.1} mm", on.0 * 1000.0);
}

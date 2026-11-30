// SPDX-License-Identifier: GPL-3.0-or-later
//! The GPU skinning (perf4-r40, `sf_render::skinning`) against the CPU skinning it replaces, on
//! the install's figures: the rule written out on the CPU ([`SkinPose::cpu_vertices`]) is the
//! CPU path bit for bit, and the compute pass agrees with it to float rounding. Skips without
//! `SPELLFORCE_INSTALL` or a GPU adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::Figure;
use sf_render::figure_anim::ClipKind;
use sf_render::gpu::GpuContext;
use sf_render::scene::{Vertex, VERTEX_BYTES};
use sf_render::skinning::{GpuSkinner, SkinPose};
use sf_render::{Art, FigureModel, HeroLook, RestPose};
use std::path::PathBuf;

fn install() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.join("data").join("GameData.cff").is_file())
}

/// The stress fight's two casters (perf3-r40), a worker carrying a good and an armed soldier.
fn figures() -> Vec<(&'static str, Figure)> {
    let mut worker = Figure {
        owner: 1,
        unit_id: 0,
        race: 1,
        ..Figure::default()
    };
    worker.equipment[2] = 81;
    worker.job.task = sf_game::rts::task::WORKER;
    worker.good = 3;
    let unit = |id: u16| Figure {
        owner: 1,
        unit_id: id,
        ..Figure::default()
    };
    vec![
        ("caster 497", unit(497)),
        ("caster 638", unit(638)),
        ("worker", worker),
        ("unit 1", unit(1)),
        ("unit 120", unit(120)),
    ]
}

fn models(art: &Art) -> Vec<(&'static str, FigureModel)> {
    figures()
        .into_iter()
        .filter_map(|(label, f)| {
            let recipe = art.dress(&f, HeroLook::default())?;
            Some((label, FigureModel::load(art, &recipe).ok()?))
        })
        .collect()
}

/// The poses each model is checked in: every clip at three times, two headings, a crossfade
/// from the idle, and the worker's good carried and not.
/// A pose's inputs: the clip, the outgoing crossfade, the heading and the carried good.
type PoseArgs = (
    Option<(ClipKind, f32)>,
    Option<(ClipKind, f32, f32)>,
    f32,
    Option<u8>,
);

fn poses(model: &FigureModel) -> Vec<PoseArgs> {
    let mut out = vec![(None, None, 0.3, None)];
    for kind in model.clip_kinds() {
        let duration = model.clip_duration(kind).unwrap_or(0.0);
        for t in [0.0, duration * 0.37, duration] {
            out.push((Some((kind, t)), None, -1.2, None));
            out.push((
                Some((kind, t)),
                Some((ClipKind::Idle, 0.3, 0.4)),
                2.5,
                Some(3),
            ));
        }
    }
    out
}

fn bits(v: &[Vertex]) -> Vec<u32> {
    v.iter()
        .flat_map(|v| {
            v.position
                .iter()
                .chain(&v.normal)
                .chain(&v.uv)
                .map(|f| f.to_bits())
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn the_written_out_rule_is_the_cpu_skinning_bit_for_bit() {
    let Some(install) = install() else {
        println!("skip: SPELLFORCE_INSTALL absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let models = models(&art);
    assert!(!models.is_empty(), "no figure dressed");
    let mut checked = 0;
    for (label, model) in &models {
        for (to, from, yaw, carry) in poses(model) {
            let cpu = model.pose_blended_carry_rest(to, from, yaw, carry, RestPose::default());
            let pose = model
                .skin_pose(to, from, yaw, carry, RestPose::default())
                .expect("a plain pose goes to the GPU");
            let written = pose.cpu_vertices();
            assert_eq!(
                bits(&written),
                bits(&cpu),
                "{label} {to:?} {from:?} {carry:?}"
            );
            checked += 1;
        }
    }
    // A corpse's rest transform stays on the CPU.
    let rest = RestPose {
        roll: 0.5,
        ..RestPose::default()
    };
    assert!(models[0].1.skin_pose(None, None, 0.0, None, rest).is_none());
    println!("{} models, {checked} poses bit-identical", models.len());
}

/// Run the compute pass over one pose and read the vertex buffer back.
fn gpu_vertices(
    context: &GpuContext,
    skinner: &mut GpuSkinner,
    pose: &SkinPose,
    bind: &[Vertex],
) -> Vec<Vertex> {
    gpu_vertices_with_face(context, skinner, pose, bind, None)
}

/// [`gpu_vertices`] with a face's shapes set on the mesh (faceF1-r41).
fn gpu_vertices_with_face(
    context: &GpuContext,
    skinner: &mut GpuSkinner,
    pose: &SkinPose,
    bind: &[Vertex],
    face: Option<&sf_render::face_morph::FaceDraw>,
) -> Vec<Vertex> {
    let device = &context.device;
    let queue = &context.queue;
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
    queue.write_buffer(&vertex, 0, bytemuck::cast_slice(bind));
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    match face {
        Some(f) => skinner.set_face(0, &f.morph, &f.weights),
        None => skinner.clear_face(0),
    }
    skinner.queue(0, pose.clone());
    let mut encoder = device.create_command_encoder(&Default::default());
    let skinned = skinner.encode(
        device,
        queue,
        &mut encoder,
        |_| {
            Some(sf_render::skinning::PosedRange {
                buffer: vertex.clone(),
                offset: 0,
                size: vertex.size(),
            })
        },
        |_| None,
    );
    assert_eq!(skinned, 1);
    encoder.copy_buffer_to_buffer(&vertex, 0, &read, 0, size);
    queue.submit(Some(encoder.finish()));
    let slice = read.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .unwrap();
    let bytes: Vec<u8> = slice.get_mapped_range().unwrap().to_vec();
    bytemuck::pod_collect_to_vec(&bytes)
}

#[test]
fn the_compute_pass_skins_as_the_cpu_does() {
    let Some(install) = install() else {
        println!("skip: SPELLFORCE_INSTALL absent");
        return;
    };
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skip: no GPU adapter");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let mut skinner = GpuSkinner::new(&context.device);
    let mut worst = (0.0f32, 0.0f32);
    let mut vertices = 0usize;
    for (label, model) in &models(&art) {
        // The renderer's buffer starts as some other pose: the pass must write every vertex.
        let start = model.pose_blended_carry_rest(None, None, 1.0, None, RestPose::default());
        for (to, from, yaw, carry) in poses(model) {
            let cpu = model.pose_blended_carry_rest(to, from, yaw, carry, RestPose::default());
            let pose = model
                .skin_pose(to, from, yaw, carry, RestPose::default())
                .unwrap();
            let gpu = gpu_vertices(&context, &mut skinner, &pose, &start);
            assert_eq!(gpu.len(), cpu.len());
            for (g, c) in gpu.iter().zip(&cpu) {
                let dp = (0..3)
                    .map(|k| (g.position[k] - c.position[k]).abs())
                    .fold(0.0, f32::max);
                let dn = (0..3)
                    .map(|k| (g.normal[k] - c.normal[k]).abs())
                    .fold(0.0, f32::max);
                worst = (worst.0.max(dp), worst.1.max(dn));
                assert_eq!(g.uv, c.uv, "{label}: the uv is left as it was");
                assert!(dp < 1e-4 && dn < 1e-4, "{label} {to:?}: {g:?} vs {c:?}");
            }
            vertices += cpu.len();
        }
    }
    println!(
        "{vertices} vertices; worst position {:.2e} m, normal {:.2e}",
        worst.0, worst.1
    );
}

/// A head of eight vertices, bound to one bone that is moved, and a face morph over four of them
/// (faceF1-r41): the compute pass adds the shapes before the palette, as the CPU rule does.
#[test]
fn the_compute_pass_morphs_the_head_before_the_palette() {
    use sf_render::face_morph::{FaceDraw, FaceMorph};
    use sf_render::math::{Mat4, Vec3};
    use sf_render::scene::SkinVertex;
    use sf_render::skinning::{PartPose, SkinSource, PART_SKINNED};
    use std::sync::Arc;
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skip: no GPU adapter");
        return;
    };
    let bind: Vec<Vertex> = (0..8)
        .map(|i| Vertex {
            position: [i as f32 * 0.1, 0.0, 1.0 + i as f32 * 0.01],
            normal: [0.0, 1.0, 0.0],
            uv: [0.1 * i as f32, 0.5],
        })
        .collect();
    let skin = SkinVertex {
        bone: [0, 0, 0, 0],
        weight: [1.0, 0.0, 0.0, 0.0],
    };
    let source = Arc::new(SkinSource::new(&bind, |_| (0, Some(skin)), &[1]));
    let pose = SkinPose {
        source,
        palette: vec![Mat4::from_translation(Vec3::new(0.0, 0.5, 2.0))],
        parts: vec![PartPose {
            palette: 0,
            bones: 1,
            mode: PART_SKINNED,
        }],
        turn: (0.6f32.sin(), 0.6f32.cos()),
        scale: 1.5,
        cloth: None,
    };
    let jaw = vec![(0u32, [0.0, 0.0, -0.1]), (3, [0.0, 0.0, -0.1])];
    let wide = vec![(1u32, [0.05, 0.0, 0.0]), (2, [-0.05, 0.0, 0.01])];
    let brow = vec![(2u32, [0.0, 0.02, 0.0])];
    let morph = Arc::new(FaceMorph::from_sparse(
        2,
        4,
        &[jaw, wide, vec![], vec![], vec![], brow],
        (2, 6),
        None,
    ));
    let face = FaceDraw {
        morph,
        weights: vec![0.8, 0.5, 0.0, 0.0, 0.0, 1.0],
        mouth_open: 0.0,
        blink: [0.0; 2],
    };
    let cpu = pose.cpu_vertices_with_face(Some(&face));
    let plain = pose.cpu_vertices();
    assert_ne!(
        cpu[3].position, plain[3].position,
        "the morph moves vertex 3"
    );
    assert_eq!(cpu[0].position, plain[0].position, "and not vertex 0");
    let mut skinner = GpuSkinner::new(&context.device);
    let gpu = gpu_vertices_with_face(&context, &mut skinner, &pose, &bind, Some(&face));
    for (i, (g, c)) in gpu.iter().zip(&cpu).enumerate() {
        for k in 0..3 {
            assert!(
                (g.position[k] - c.position[k]).abs() < 1e-5,
                "vertex {i}: {g:?} vs {c:?}"
            );
        }
    }
    // The shipped head comes back when the face is cleared.
    let back = gpu_vertices_with_face(&context, &mut skinner, &pose, &bind, None);
    for (g, c) in back.iter().zip(&plain) {
        for k in 0..3 {
            assert!((g.position[k] - c.position[k]).abs() < 1e-5);
        }
    }
}

/// A head asset appended after a model's own vertices (face2-ingame, FACE-02-20): 64 targets,
/// sparse and vertex-major, with normal deltas, two bones. Part 1 holds the hidden host copies,
/// part 2 the head (collapsed in the model's own pose); with the head's morph set, the compute
/// pass shows the head, collapses the copies and morphs, as the CPU rule does.
#[test]
fn the_compute_pass_morphs_64_sparse_targets_and_swaps_the_head() {
    use sf_render::face_morph::{FaceDraw, FaceMorph, MorphEntry, MAX_TARGETS};
    use sf_render::math::{Mat4, Vec3};
    use sf_render::scene::SkinVertex;
    use sf_render::skinning::{PartPose, SkinSource, PART_COLLAPSED, PART_SKINNED};
    use std::sync::Arc;
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skip: no GPU adapter");
        return;
    };
    let (n, hidden, head) = (200usize, 100usize, 120usize);
    let bind: Vec<Vertex> = (0..n)
        .map(|i| Vertex {
            position: [
                (i % 13) as f32 * 0.07,
                (i % 7) as f32 * 0.03,
                1.5 + (i % 5) as f32 * 0.02,
            ],
            normal: [0.0, -1.0, 0.0],
            uv: [0.0, 0.0],
        })
        .collect();
    let part_of = |i: usize| -> u16 {
        if i >= head {
            2
        } else if i >= hidden {
            1
        } else {
            0
        }
    };
    let source = Arc::new(SkinSource::new(
        &bind,
        |i| {
            (
                part_of(i),
                Some(SkinVertex {
                    bone: [0, 1, 0, 0],
                    weight: [1.0 - (i % 3) as f32 * 0.25, (i % 3) as f32 * 0.25, 0.0, 0.0],
                }),
            )
        },
        &[2, 2, 2],
    ));
    let entry = |mode| PartPose {
        palette: 0,
        bones: 2,
        mode,
    };
    let pose = SkinPose {
        source,
        palette: vec![
            Mat4::from_translation(Vec3::new(0.0, 0.2, 0.1)),
            Mat4::from_translation(Vec3::new(0.05, -0.1, 0.3)),
        ],
        parts: vec![
            entry(PART_SKINNED),
            entry(PART_SKINNED),
            entry(PART_SKINNED | PART_COLLAPSED),
        ],
        turn: (0.3f32.sin(), 0.3f32.cos()),
        scale: 1.2,
        cloth: None,
    };
    let per_vertex: Vec<Vec<MorphEntry>> = (head..n)
        .map(|i| {
            (0..(i % 5))
                .map(|k| MorphEntry {
                    shape: ((i * 7 + k * 13) % MAX_TARGETS) as u32,
                    position: [0.01 * k as f32, -0.002 * i as f32 % 0.05, 0.003],
                    normal: [0.1, 0.05 * k as f32, 0.0],
                })
                .collect()
        })
        .collect();
    let morph = Arc::new(
        FaceMorph::from_vertices(head as u32, &per_vertex, MAX_TARGETS as u32)
            .with_head_parts(2, 1),
    );
    assert!(morph.entry_count() > 100);
    let weights: Vec<f32> = (0..MAX_TARGETS)
        .map(|k| (k as f32 * 0.37).sin().abs())
        .collect();
    let face = FaceDraw {
        morph,
        weights,
        mouth_open: 0.4,
        blink: [0.0; 2],
    };
    // Without the face: the head collapsed, the host copies drawn.
    let plain = pose.cpu_vertices();
    assert!(plain[head..].iter().all(|v| v.position == [0.0; 3]));
    assert!(plain[hidden..head].iter().all(|v| v.position != [0.0; 3]));
    let cpu = pose.cpu_vertices_with_face(Some(&face));
    assert!(
        cpu[hidden..head].iter().all(|v| v.position == [0.0; 3]),
        "the copies collapse"
    );
    assert!(
        cpu[head..].iter().all(|v| v.position != [0.0; 3]),
        "the head shows"
    );
    let mut skinner = GpuSkinner::new(&context.device);
    let gpu = gpu_vertices_with_face(&context, &mut skinner, &pose, &bind, Some(&face));
    let mut worst = (0.0f32, 0.0f32);
    for (i, (g, c)) in gpu.iter().zip(&cpu).enumerate() {
        for k in 0..3 {
            let dp = (g.position[k] - c.position[k]).abs();
            let dn = (g.normal[k] - c.normal[k]).abs();
            worst = (worst.0.max(dp), worst.1.max(dn));
            assert!(dp < 1e-5 && dn < 1e-5, "vertex {i}: {g:?} vs {c:?}");
        }
    }
    println!(
        "GPU == CPU over {n} vertices: worst position {:.1e}, normal {:.1e}",
        worst.0, worst.1
    );
    let back = gpu_vertices_with_face(&context, &mut skinner, &pose, &bind, None);
    for (g, c) in back.iter().zip(&plain) {
        for k in 0..3 {
            assert!((g.position[k] - c.position[k]).abs() < 1e-5);
        }
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The world renderer's measuring rig (RENDER-01-10/11): frame times at fixed spots of a map, and
//! captures of one spot over the day.
//!
//! `world_bench <out_dir> [map]` with `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS` set (map
//! default: Greyfell). It builds the live scene once, then
//!
//! * `HOURS=7,9.17,12,18.5,21` (the default): one capture per hour at the hero monument, the
//!   standard camera's default zoom (`<out_dir>/day_<hour>.png`);
//! * `BENCH=1`: for each spot (the monument, the town, a look across the map, the third-person
//!   view) and each size (`SIZES=1920x1080,3840x2160`), 20 warm-up frames, then `FRAMES` (100)
//!   frames each waited for on the GPU: the mean frame time and what was drawn. `AB=1` repeats the
//!   measurement with the water's planar reflection pass off (`RENDER-01-23`) and prints the
//!   mirror's cost; `OPENFORCE_REFLECTION=0` starts with it off. `OPENFORCE_METAL=0` is the A/B of
//!   the metal and glass reflections (RENDER-01-25).
//!
//! A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::footprint::FootprintCatalog;
use sf_game::{Cell, JobTable, MapGrid, World};
use sf_render::gpu::{GpuContext, GpuRenderer};
use sf_render::math::Vec3;
use sf_render::objects::{map_placements, PlacedKind};
use sf_render::{
    build_live_scene_with, ground_transform, interpolated_position, write_png, Art, Camera,
    LiveArt, StdCamera,
};
use std::path::PathBuf;
use std::time::Instant;

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).expect(name))
}

/// A spot to measure: its name and the camera at a viewport size.
struct Spot {
    name: &'static str,
    camera: Box<dyn Fn(u32, u32) -> Camera>,
    /// The standard camera's distance to its focus (the fog's shift).
    focus: f32,
}

/// Draw `n` frames synchronously (each waited for) and return the mean milliseconds per frame.
#[allow(clippy::too_many_arguments)]
fn run_frames(
    renderer: &mut GpuRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &sf_render::Scene,
    view: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    width: u32,
    height: u32,
    transforms: &[sf_render::Mat4],
    n: u32,
    moving: bool,
) -> f64 {
    let t = Instant::now();
    for _ in 0..n {
        if moving {
            // A figure moves every frame, as in play.
            renderer.set_node_transforms(transforms);
        }
        renderer.render_to(device, queue, scene, view, depth, width, height);
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }
    t.elapsed().as_secs_f64() * 1000.0 / f64::from(n.max(1))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().expect("out_dir"));
    std::fs::create_dir_all(&out).unwrap();
    let install = env_path("SPELLFORCE_INSTALL");
    let corpus = env_path("SPELLFORCE_CORPUS");
    let map_path = args
        .get(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| corpus.join("map/campaign/000_Greyfell.map"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    // The curated game folder (`OPENFORCE_GAMEDATA`) when a run wants the HD tier, and the
    // normal-map look (`OPENFORCE_NORMALMAPS=off|shipped|generated`, ours
    // RENDER-01-R26-visnorm31-2) whose frame cost this rig measures with `HD=on`.
    if let Some(gd) = std::env::var_os("OPENFORCE_GAMEDATA") {
        art.set_curated_textures(Some(sf_assets::GamedataDir::at(PathBuf::from(gd))));
        art.set_hd_textures(std::env::var("OPENFORCE_HD").is_ok_and(|v| v == "on" || v == "1"));
    }
    if let Some(mode) = std::env::var_os("OPENFORCE_NORMALMAPS") {
        if let Some(mode) = sf_render::devtweak::NormalMaps::from_name(&mode.to_string_lossy()) {
            sf_render::devtweak::set_normal_maps(mode);
        }
    }
    let doc = sf_map::MapDocument::load(&map_path).unwrap();
    let footprints = FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    world.tick = 1296;
    let units = sf_game::units::UnitCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    let monument = map_placements(&doc)
        .iter()
        .find(|p| matches!(p.kind, PlacedKind::Object(777 | 2435)))
        .map_or(Cell::new(69, 267), |p| p.cell);
    // The largest lake (RENDER-01-04): its middle cell, for the lake spot.
    let lakes = sf_render::water::lakes(&world, &doc.views.region_seeds);
    let lake = lakes.iter().max_by_key(|l| l.cells.len()).map(|l| {
        let n = l.cells.len().max(1) as u32;
        let sx: u32 = l.cells.iter().map(|c| u32::from(c.x)).sum();
        let sy: u32 = l.cells.iter().map(|c| u32::from(c.y)).sum();
        println!("lakes: {}, largest {} cells", lakes.len(), l.cells.len());
        Cell::new((sx / n) as u16, (sy / n) as u16)
    });
    let started = Instant::now();
    let live_art = LiveArt::from_map(&art, &doc);
    let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    let normal_mapped = live
        .scene
        .materials
        .iter()
        .filter(|m| m.normal_map.is_some())
        .count();
    println!(
        "normal-mapped materials: {normal_mapped} of {} (mode {})",
        live.scene.materials.len(),
        sf_render::devtweak::normal_maps().name()
    );
    println!(
        "scene built in {:.1} s: {} nodes, {} meshes",
        started.elapsed().as_secs_f32(),
        live.scene.nodes.len(),
        live.scene.meshes.len()
    );
    // The materials the reflection rule picks (RENDER-01-14).
    let mut shiny: Vec<String> = live
        .scene
        .materials
        .iter()
        .filter_map(|m| {
            let name = live.scene.textures.get(m.texture?)?.name.clone();
            (m.shading.reflectivity() > 0.0).then_some(name)
        })
        .collect();
    shiny.sort();
    shiny.dedup();
    println!("reflective textures: {} {:?}", shiny.len(), shiny);
    let mut transforms = live.base_transforms.clone();
    let mut updates = Vec::new();
    for fig in &live.figures {
        if let Some(f) = world.figure(fig.index) {
            let (x, y, z) = interpolated_position(&live.heights, f.cell, f.cell, 1.0);
            if fig.model.is_some() {
                transforms[fig.node] = ground_transform(x, y, z);
            }
            if let Some(u) = live.pose_update(
                fig,
                Some(sf_render::ClipKind::Idle),
                0.3,
                sf_render::heading_of_direction(f.direction.index()),
            ) {
                updates.push(u);
            }
        }
    }

    let Some(context) = GpuContext::create().unwrap() else {
        println!("no adapter");
        return;
    };
    println!("adapter: {}", context.description());
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let built = Instant::now();
    let mut renderer = GpuRenderer::new(&context, &live.scene, format).unwrap();
    println!("renderer built in {:.2} s", built.elapsed().as_secs_f32());
    renderer.set_node_transforms(&transforms);
    for u in &updates {
        renderer.apply_mesh_update(&context.queue, u);
    }

    let heights = live.heights.clone();
    let std_view = move |cell: Cell, step: usize| {
        let heights = heights.clone();
        move |w: u32, h: u32| {
            let mut camera = StdCamera::at_cell(cell.x, cell.y);
            camera.step = step;
            camera.update(10.0);
            camera.view(&heights).render_camera(w, h)
        }
    };
    let ground = |x: f32, y: f32| live.heights.world_height(x * 1.4, y * 1.4);
    let (mx, my) = (f32::from(monument.x), f32::from(monument.y));
    // Over the town, looking west across the map towards the monument's island.
    let far_eye = Vec3::new(400.0 * 1.4, ground(400.0, 270.0) + 30.0, 270.0 * 1.4);
    let far_target = Vec3::new(150.0 * 1.4, ground(150.0, 280.0), 280.0 * 1.4);
    let third_eye = Vec3::new(mx * 1.4, ground(mx, my - 6.0) + 2.6, (my - 6.0) * 1.4);
    let third_target = Vec3::new(mx * 1.4, ground(mx, my) + 2.0, my * 1.4 + 10.0);
    // Over the sea west of the monument's island, looking out across it towards the sun side.
    let sea_eye = Vec3::new((mx - 8.0) * 1.4, ground(mx, my) + 22.0, (my + 18.0) * 1.4);
    let sea_target = Vec3::new((mx - 60.0) * 1.4, 0.0, (my - 10.0) * 1.4);
    let mut spots = vec![
        Spot {
            name: "monument",
            camera: Box::new(std_view(monument, 2)),
            focus: 45.0,
        },
        Spot {
            name: "sea",
            camera: Box::new(move |_, _| {
                let mut c = Camera::look_at(sea_eye, sea_target, Vec3::Y).with_clip(0.5, 30_000.0);
                c.fov_y_degrees = 50.0;
                c
            }),
            focus: 45.0,
        },
        Spot {
            name: "town",
            camera: Box::new(std_view(Cell::new(405, 270), 3)),
            focus: 45.0,
        },
        Spot {
            name: "far",
            camera: Box::new(move |_, _| {
                let mut c = Camera::look_at(far_eye, far_target, Vec3::Y).with_clip(0.5, 30_000.0);
                c.fov_y_degrees = 50.0;
                c
            }),
            focus: 8.0,
        },
        Spot {
            name: "third_person",
            camera: Box::new(move |_, _| {
                let mut c =
                    Camera::look_at(third_eye, third_target, Vec3::Y).with_clip(0.5, 30_000.0);
                c.fov_y_degrees = 45.0;
                c
            }),
            focus: 8.0,
        },
    ];
    // Low over the town square, looking across it (the reflective materials up close).
    let square_eye = Vec3::new(398.0 * 1.4, ground(398.0, 262.0) + 6.0, 262.0 * 1.4);
    let square_target = Vec3::new(408.0 * 1.4, ground(408.0, 274.0) + 1.0, 274.0 * 1.4);
    spots.push(Spot {
        name: "square",
        camera: Box::new(move |_, _| {
            let mut c =
                Camera::look_at(square_eye, square_target, Vec3::Y).with_clip(0.3, 30_000.0);
            c.fov_y_degrees = 45.0;
            c
        }),
        focus: 8.0,
    });
    // Looking east into the low morning sun: the godrays (ours).
    let sun_eye = Vec3::new(
        (mx - 26.0) * 1.4,
        ground(mx - 26.0, my + 6.0) + 7.0,
        (my + 6.0) * 1.4,
    );
    let sun_target = Vec3::new(sun_eye.x + 112.0, sun_eye.y + 52.0, sun_eye.z - 8.0);
    spots.push(Spot {
        name: "sun",
        camera: Box::new(move |_, _| {
            let mut c = Camera::look_at(sun_eye, sun_target, Vec3::Y).with_clip(0.4, 30_000.0);
            c.fov_y_degrees = 55.0;
            c
        }),
        focus: 30.0,
    });
    // Up close to the first figure that wears a reflective texture (armour, a weapon).
    let shiny_figure = live.figures.iter().find_map(|f| {
        let mesh = live.scene.meshes.get(f.mesh)?;
        let shiny = mesh.submeshes.iter().any(|s| {
            live.scene
                .materials
                .get(s.material)
                .is_some_and(|m| m.shading.reflectivity() > 0.0)
        });
        let fig = world.figure(f.index)?;
        shiny.then_some(fig.cell)
    });
    if let Some(cell) = shiny_figure {
        let (fx, fy) = (f32::from(cell.x), f32::from(cell.y));
        let eye = Vec3::new((fx + 2.2) * 1.4, ground(fx, fy) + 2.4, (fy + 2.2) * 1.4);
        let target = Vec3::new(fx * 1.4, ground(fx, fy) + 1.0, fy * 1.4);
        println!("figure spot at {cell:?}");
        spots.push(Spot {
            name: "figure",
            camera: Box::new(move |_, _| {
                let mut c = Camera::look_at(eye, target, Vec3::Y).with_clip(0.2, 30_000.0);
                c.fov_y_degrees = 40.0;
                c
            }),
            focus: 4.0,
        });
    }
    if let Some(cell) = lake {
        spots.push(Spot {
            name: "lake",
            camera: Box::new(std_view(cell, 2)),
            focus: 45.0,
        });
    }
    // Looking up at the sky over the monument: the cloud deck, the sun and the horizon haze.
    let sky_eye = Vec3::new(mx * 1.4, ground(mx, my) + 2.6, my * 1.4);
    let sky_target = Vec3::new(sky_eye.x + 140.0, sky_eye.y + 90.0, sky_eye.z + 30.0);
    spots.push(Spot {
        name: "sky",
        camera: Box::new(move |_, _| {
            let mut c = Camera::look_at(sky_eye, sky_target, Vec3::Y).with_clip(0.4, 30_000.0);
            c.fov_y_degrees = 55.0;
            c
        }),
        focus: 30.0,
    });
    // `SPOTS=monument,sea` limits the captures and the bench to those spots.
    if let Ok(only) = std::env::var("SPOTS") {
        let wanted: Vec<&str> = only.split(',').map(str::trim).collect();
        spots.retain(|s| wanted.contains(&s.name));
    }

    let hours: Vec<f32> = std::env::var("HOURS")
        .unwrap_or_else(|_| "7,9.17,12,18.5,21".to_string())
        .split(',')
        .filter_map(|h| h.trim().parse().ok())
        .collect();
    let (cw, ch) = (1920, 1080);
    // The water and the clouds at a fixed moment, so captures compare.
    renderer.set_clock(Some(30.0));
    for hour in &hours {
        renderer.set_day_fraction(hour / 24.0);
        let light = renderer.light();
        println!(
            "sun at {hour}: dir {:?} angle {:?}",
            light.sun_dir, light.angle
        );
        renderer.finish_sweep(&context.device, &context.queue);
        for spot in spots.iter().take(
            if std::env::var_os("ALLSPOTS").is_some() || std::env::var_os("SPOTS").is_some() {
                usize::MAX
            } else {
                1
            },
        ) {
            let camera = (spot.camera)(cw, ch);
            println!(
                "{}: OPENFORCE_VIEW={:.1},{:.1},{:.1},{:.1},{:.1},{:.1}",
                spot.name,
                camera.eye.x,
                camera.eye.y,
                camera.eye.z,
                camera.target.x,
                camera.target.y,
                camera.target.z
            );
            renderer.set_camera(camera);
            renderer.set_fog_shift(Some(spot.focus));
            let frame = renderer
                .render_offscreen(&context.device, &context.queue, &live.scene, cw, ch, format)
                .unwrap();
            let path = out.join(format!("{}_{hour:05.2}h.png", spot.name));
            write_png(&path, &frame).unwrap();
            println!("wrote {}", path.display());
        }
    }

    // `SEQUENCE=n`: n frames of the first spot, half a second apart, at the first hour (the
    // ripples' movement, `<out_dir>/seq_<k>.png`).
    let sequence: u32 = std::env::var("SEQUENCE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if let (Some(spot), Some(hour)) = (spots.first(), hours.first()) {
        renderer.set_day_fraction(hour / 24.0);
        renderer.finish_sweep(&context.device, &context.queue);
        renderer.set_camera((spot.camera)(cw, ch));
        renderer.set_fog_shift(Some(spot.focus));
        for k in 0..sequence {
            renderer.set_clock(Some(30.0 + k as f32 * 0.5));
            let frame = renderer
                .render_offscreen(&context.device, &context.queue, &live.scene, cw, ch, format)
                .unwrap();
            let path = out.join(format!("seq_{k:02}.png"));
            write_png(&path, &frame).unwrap();
        }
    }
    renderer.set_clock(None);

    if std::env::var_os("BENCH").is_none() {
        return;
    }
    renderer.set_day_fraction(9.17 / 24.0);
    renderer.finish_sweep(&context.device, &context.queue);
    let frames: u32 = std::env::var("FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100);
    let sizes: Vec<(u32, u32)> = std::env::var("SIZES")
        .unwrap_or_else(|_| "1920x1080,3840x2160".to_string())
        .split(',')
        .filter_map(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .collect();
    for &(w, h) in &sizes {
        let target = context.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bench target"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth = context.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bench depth"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        for spot in &spots {
            renderer.set_camera((spot.camera)(w, h));
            renderer.set_fog_shift(Some(spot.focus));
            let ms;
            {
                let mut run = |n: u32, moving: bool| {
                    run_frames(
                        &mut renderer,
                        &context.device,
                        &context.queue,
                        &live.scene,
                        &view,
                        &depth_view,
                        w,
                        h,
                        &transforms,
                        n,
                        moving,
                    )
                };
                run(20, true);
                ms = run(frames, true);
            }
            let s = renderer.last_stats();
            println!(
                "bench {w}x{h} {:<13} {:7.2} ms/frame ({:6.1} fps): {} draws, {} triangles, {} nodes, {} casters, {} shadow draws, {} terrain chunks, kept map redrawn {}, reflection {} ({} draws, {} triangles)",
                spot.name,
                ms,
                1000.0 / ms,
                s.draws,
                s.triangles,
                s.nodes,
                s.casters,
                s.shadow_draws,
                s.terrain_chunks,
                s.static_shadow_redrawn,
                s.reflection_used,
                s.reflection_draws,
                s.reflection_triangles,
            );
            // `OPENFORCE_GPU_PROFILE=1`: the shadow passes' mean GPU time and the frame's wall time,
            // with the sun standing and running at the game's pace (shadow26).
            if sf_render::perf::gpu_profile_requested() {
                for redraw in [false, true] {
                    let mut sums: std::collections::BTreeMap<&str, f64> = Default::default();
                    let samples = 30;
                    // The frame's wall time (CPU and GPU, waited for), without the readback.
                    let mut wall = 0.0;
                    for k in 0..samples {
                        let began = Instant::now();
                        if redraw {
                            // One 90 fps frame of the game's own pace (a day is 1440 s): a new sun box
                            // every frame; the light map is re-swept as seldom as in play.
                            renderer
                                .set_day_fraction(9.17 / 24.0 + (k + 1) as f32 / (90.0 * 1440.0));
                        }
                        renderer.set_node_transforms(&transforms);
                        renderer.render_to(
                            &context.device,
                            &context.queue,
                            &live.scene,
                            &view,
                            &depth_view,
                            w,
                            h,
                        );
                        let _ = context.device.poll(wgpu::PollType::Wait {
                            submission_index: None,
                            timeout: None,
                        });
                        wall += began.elapsed().as_secs_f64() * 1000.0 / f64::from(samples);
                        for (name, ms) in renderer.read_gpu_timings(&context.device) {
                            *sums.entry(name).or_default() += ms / f64::from(samples);
                        }
                    }
                    let total: f64 = sums.values().sum();
                    let shadow: Vec<String> = sums
                        .iter()
                        .filter(|(n, _)| n.starts_with("shadow"))
                        .map(|(n, ms)| format!("{n} {ms:.3}"))
                        .collect();
                    println!(
                        "gpu {w}x{h} {:<13} {}: {} | all passes {total:.2} ms | wall {wall:.2} ms",
                        spot.name,
                        if redraw {
                            "sun running at 90 fps"
                        } else {
                            "sun standing         "
                        },
                        shadow.join(", ")
                    );
                }
                renderer.set_day_fraction(9.17 / 24.0);
            }
            // `AB=1`: the same spot and process, the mirror pass off, for its cost alone.
            if std::env::var_os("AB").is_some() {
                renderer.set_reflection_enabled(false);
                run_frames(
                    &mut renderer,
                    &context.device,
                    &context.queue,
                    &live.scene,
                    &view,
                    &depth_view,
                    w,
                    h,
                    &transforms,
                    20,
                    true,
                );
                let off = run_frames(
                    &mut renderer,
                    &context.device,
                    &context.queue,
                    &live.scene,
                    &view,
                    &depth_view,
                    w,
                    h,
                    &transforms,
                    frames,
                    true,
                );
                renderer.set_reflection_enabled(true);
                println!(
                    "bench {w}x{h} {:<13} {:7.2} ms/frame ({:6.1} fps): reflection off (mirror cost {:+.2} ms)",
                    spot.name,
                    off,
                    1000.0 / off,
                    ms - off,
                );
            }
        }
    }
}

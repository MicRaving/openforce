// SPDX-License-Identifier: GPL-3.0-or-later
//! How steady the cast shadows stand (RENDER-01-100): a tree group of a real map drawn in real
//! time, frame after frame, and every pixel's luminance followed over them.
//!
//! `shadow_steady <out_dir> [map]` with `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS` set (map
//! default: Greyfell). Environment:
//!
//! * `CASES=sun,wind,both,pan,still`: what moves (`pan` moves the sun, the trees and the camera);
//! * `CAMS=play,close`: the standard camera's widest play zoom (45 m) and its closest (15 m);
//! * `HOURS=12,17.5`; `SECONDS_EACH=10`; `FPS=60`; `SIZE=3840x2160`; `SPOT=x,y` (a cell);
//! * `WIND=3` (the played game's own strength);
//! * `CLOCK=wall` (default: the wall clock, frames paced to `FPS`) or `sim` (each frame a
//!   `1 / FPS` step of a pinned clock, so two builds draw the same moments);
//! * `LEVEL=high|extreme`, `POSTAA=fxaa|off`, `SHARP=high|low|off`, `AO=1|0` (defaults: High,
//!   FXAA, high, on);
//! * `OPENFORCE_SHADOW_ONLY=1`: the casters are not drawn, only their shadows on the ground;
//! * `COST=n`: instead, the GPU time of the passes, medians of `n` frames per case (with
//!   `OPENFORCE_GPU_PROFILE=1`).
//!
//! A line per run: of the pixels that vary by 12 levels or more, how often each reverses its
//! direction (`swings/s`: all the reversals of 5 levels or more, per second), the share of frame steps over 8 levels, and how unevenly the change is spread over
//! the frames (`still` = the share of frames with under a fifth of the mean change; `uneven` =
//! the standard deviation over the mean). `<case>.csv` holds the change of every frame.
//!
//! A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::footprint::FootprintCatalog;
use sf_game::{JobTable, MapGrid, World};
use sf_render::gpu::{GpuContext, GpuRenderer};
use sf_render::math::Vec3;
use sf_render::{build_live_scene_with, write_png, Art, Camera, LiveArt, StdCamera};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const CELL: f32 = 1.4;
/// The game's own pace: a day is 1440 seconds.
const DAY_SECONDS: f64 = 1440.0;

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).expect(name))
}

fn text(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

/// The least swing back that counts as a visible reversal, levels of 255.
const VISIBLE: f32 = 5.0;

/// What the followed points did over a run.
struct Follow {
    last: Vec<f32>,
    low: Vec<f32>,
    high: Vec<f32>,
    sign: Vec<i8>,
    reversals: Vec<u16>,
    /// The turning point a visible reversal is measured from, the way the point goes, and how
    /// often it came back by [`VISIBLE`] levels or more.
    turn: Vec<f32>,
    way: Vec<i8>,
    visible: Vec<u16>,
    big: Vec<u16>,
    /// The summed change of every frame, and its steps over 8 levels.
    frames: Vec<(f64, f64, u32)>,
}

impl Follow {
    fn new(first: Vec<f32>) -> Self {
        let n = first.len();
        Follow {
            low: first.clone(),
            high: first.clone(),
            last: first.clone(),
            sign: vec![0; n],
            reversals: vec![0; n],
            turn: first.clone(),
            way: vec![0; n],
            visible: vec![0; n],
            big: vec![0; n],
            frames: Vec::new(),
        }
    }

    fn add(&mut self, at: f64, now: &[f32]) {
        let (mut sum, mut big) = (0.0_f64, 0);
        for (i, &v) in now.iter().enumerate() {
            let back = v - self.turn[i];
            let toward: i8 = if back > 0.0 { 1 } else { -1 };
            if self.way[i] == 0 {
                if back.abs() >= VISIBLE {
                    (self.way[i], self.turn[i]) = (toward, v);
                }
            } else if self.way[i] == toward {
                self.turn[i] = v;
            } else if back.abs() >= VISIBLE {
                self.visible[i] += 1;
                (self.way[i], self.turn[i]) = (toward, v);
            }
            let d = v - self.last[i];
            if d.abs() < 1.5 {
                // Too small to see: the point keeps its last value, so a slow drift still adds up.
                continue;
            }
            sum += f64::from(d.abs());
            let sign = if d > 0.0 { 1 } else { -1 };
            if self.sign[i] == -sign {
                self.reversals[i] += 1;
            }
            self.sign[i] = sign;
            if d.abs() > 8.0 {
                self.big[i] += 1;
                big += 1;
            }
            self.last[i] = v;
            self.low[i] = self.low[i].min(v);
            self.high[i] = self.high[i].max(v);
        }
        self.frames.push((at, sum, big));
    }

    fn report(&self, seconds: f64) -> String {
        let edge: Vec<usize> = (0..self.last.len())
            .filter(|&i| self.high[i] - self.low[i] >= 12.0)
            .collect();
        let n = edge.len().max(1) as f64;
        let reversals: f64 = edge.iter().map(|&i| f64::from(self.reversals[i])).sum();
        let visible: f64 = edge.iter().map(|&i| f64::from(self.visible[i])).sum();
        let big: f64 = edge.iter().map(|&i| f64::from(self.big[i])).sum();
        let count = self.frames.len().max(1) as f64;
        let mean = self.frames.iter().map(|f| f.1).sum::<f64>() / count;
        let spread = (self
            .frames
            .iter()
            .map(|f| (f.1 - mean).powi(2))
            .sum::<f64>()
            / count)
            .sqrt();
        let still = self.frames.iter().filter(|f| f.1 < mean * 0.2).count() as f64 / count;
        format!(
            "edge px {:7}  swings/s {:7.0}  reversals/px/s {:6.3} visible {:6.3}  steps>8 per px/s {:6.3}  share of steps>8 {:6.3} %  uneven {:5.2}  still {:4.0} %  fps {:4.0}",
            edge.len(),
            visible / seconds,
            reversals / n / seconds,
            visible / n / seconds,
            big / n / seconds,
            100.0 * big / n / count,
            spread / mean.max(1e-6),
            100.0 * still,
            count / seconds
        )
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().expect("out_dir"));
    std::fs::create_dir_all(&out).unwrap();
    let install = env_path("SPELLFORCE_INSTALL");
    let corpus = env_path("SPELLFORCE_CORPUS");
    let map_path = args.get(1).map_or_else(
        || corpus.join("map/campaign/000_Greyfell.map"),
        PathBuf::from,
    );
    let extreme = text("LEVEL", "high") == "extreme";
    sf_render::quality::set_light_override(Some(true));
    sf_render::quality::set_modern_point_lights(true);
    sf_render::quality::set_extreme_lights(extreme);
    sf_render::quality::set_shadows(sf_render::quality::Shadows::High);
    sf_render::quality::set_ao(text("AO", "1") == "1");
    sf_render::quality::set_post_aa(
        sf_render::post_aa::Preset::parse(&text("POSTAA", "fxaa")).unwrap(),
    );
    sf_render::quality::set_sharpness(
        sf_render::post_aa::Sharpness::parse(&text("SHARP", "high")).unwrap(),
    );

    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let doc = sf_map::MapDocument::load(&map_path).unwrap();
    let footprints = FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    world.tick = 1296;
    let units = sf_game::units::UnitCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    let live_art = LiveArt::from_map(&art, &doc);
    let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    let ground = |x: f32, z: f32| live.heights.world_height(x, z);

    // The tree group: the tall swaying plants with the most of their kind near them, on level
    // ground.
    let mut trees: Vec<Vec3> = Vec::new();
    for (i, node) in live.scene.nodes.iter().enumerate() {
        let Some(mesh) = live.scene.meshes.get(node.mesh) else {
            continue;
        };
        let sways = mesh.submeshes.iter().any(|s| {
            live.scene
                .materials
                .get(s.material)
                .is_some_and(|m| m.sway > 0.0)
        });
        let tall = mesh
            .vertices
            .iter()
            .map(|v| v.position[1])
            .fold(0.0, f32::max);
        if sways && tall > 4.0 {
            trees.push(live.base_transforms[i].transform_point(Vec3::new(0.0, 0.0, 0.0)));
        }
    }
    let spot = std::env::var("SPOT")
        .ok()
        .and_then(|s| {
            let (x, y) = s.split_once(',')?;
            Some((
                x.trim().parse::<f32>().ok()? * CELL,
                y.trim().parse::<f32>().ok()? * CELL,
            ))
        })
        .unwrap_or_else(|| {
            let mut best = (f32::MIN, (0.0, 0.0));
            // Dry ground only: the sea floor carries plants too.
            for t in trees.iter().filter(|t| t.y > 4.0) {
                let near = trees
                    .iter()
                    .filter(|o| (o.x - t.x).hypot(o.z - t.z) < 9.0)
                    .count()
                    .min(5) as f32;
                let mut rough = 0.0_f32;
                for k in 0..12 {
                    let a = k as f32 * std::f32::consts::TAU / 12.0;
                    rough =
                        rough.max((ground(t.x + 10.0 * a.cos(), t.z + 10.0 * a.sin()) - t.y).abs());
                }
                let score = near - rough * 2.0;
                if std::env::var_os("SPOTS_LIST").is_some() && score > 3.0 {
                    println!("group {score:.1} at {:.0},{:.0}", t.x / CELL, t.z / CELL);
                }
                if score > best.0 {
                    best = (score, (t.x, t.z));
                }
            }
            best.1
        });
    println!(
        "{} tall swaying plants; the group at cell {:.1},{:.1}",
        trees.len(),
        spot.0 / CELL,
        spot.1 / CELL
    );

    let context = GpuContext::create().unwrap().expect("an adapter");
    println!("adapter: {}", context.description());
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(&context, &live.scene, format).unwrap();
    renderer.set_node_transforms(&live.base_transforms);

    let (width, height) = {
        let s = text("SIZE", "3840x2160");
        let (w, h) = s.split_once('x').unwrap();
        (w.parse::<u32>().unwrap(), h.parse::<u32>().unwrap())
    };
    // The followed part of the picture: its middle.
    let (cw, ch) = (width / 2, height / 2);
    let (cx, cy) = (width / 4, height / 4);
    let make = |w: u32, h: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
        context.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow_steady"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let drawn = wgpu::TextureUsages::RENDER_ATTACHMENT;
    let target = make(width, height, format, drawn | wgpu::TextureUsages::COPY_SRC);
    let middle = make(
        cw,
        ch,
        format,
        wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
    );
    let depth = make(width, height, wgpu::TextureFormat::Depth32Float, drawn);
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());

    let fps: f64 = text("FPS", "60").parse().unwrap();
    let seconds: f64 = text("SECONDS_EACH", "10").parse().unwrap();
    let wall = text("CLOCK", "wall") == "wall";
    let cost: usize = text("COST", "0").parse().unwrap();
    let list = |name: &str, default: &str| -> Vec<String> {
        text(name, default)
            .split(',')
            .map(|s| s.trim().to_string())
            .collect()
    };

    let mut weather_tick = 1296_u64;
    for cam in list("CAMS", "play,close") {
        for hour in list("HOURS", "12,17.5") {
            let hour: f64 = hour.parse().unwrap();
            for case in list("CASES", "sun,wind,both,pan") {
                let sun = matches!(case.as_str(), "sun" | "both" | "pan");
                let wind = matches!(case.as_str(), "wind" | "both" | "pan");
                sf_render::set_wind_override(
                    sf_render::environment::Wind {
                        direction: [1.0, 0.0],
                        speed: if wind {
                            text("WIND", "3").parse().unwrap()
                        } else {
                            0.0
                        },
                    },
                    sf_render::wind::GUSTINESS_DEFAULT,
                );
                let mut camera = StdCamera::new([spot.0, spot.1]);
                camera.step = if cam == "close" { 0 } else { 2 };
                camera.update(10.0);
                let speed = match (case.as_str(), cam.as_str()) {
                    ("pan", "close") => 0.4,
                    ("pan", _) => 1.2,
                    _ => 0.0,
                };
                let view_at = |t: f64| -> Camera {
                    let mut c = camera.clone();
                    c.target[0] += (speed * (t - seconds * 0.5)) as f32;
                    c.view(&live.heights).render_camera(width, height)
                };
                renderer.set_fog_shift(Some(camera.distance));
                renderer.set_shadow_focus(Some(camera.distance));
                renderer.set_original_shadow_half(Some(sf_render::gpu::standard_shadow_half(
                    camera.distance,
                )));
                // Points fixed on the ground, for the panning camera.
                let points: Vec<Vec3> = if speed > 0.0 {
                    let step = camera.distance * 0.0016;
                    (0..160_000)
                        .map(|k| {
                            let x = spot.0 + ((k % 400) as f32 - 200.0) * step;
                            let z = spot.1 + ((k / 400) as f32 - 200.0) * step;
                            Vec3::new(x, ground(x, z), z)
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let mut follow: Option<Follow> = None;
                let mut series: std::collections::BTreeMap<&'static str, Vec<f64>> =
                    std::collections::BTreeMap::new();
                // The weather follows a new wind slowly: a minute of it before the first frame.
                for _ in 0..600 {
                    weather_tick += 1;
                    renderer.set_weather_clock(weather_tick);
                }
                let case_tick = weather_tick;
                // Two seconds first: the kept maps, the wind's followers and the histories settle.
                let warm = 2.0;
                let began = Instant::now();
                let mut frame = 0_u64;
                loop {
                    let due = frame as f64 / fps;
                    if wall {
                        let now = began.elapsed().as_secs_f64();
                        if now < due {
                            std::thread::sleep(Duration::from_secs_f64(due - now));
                        } else {
                            frame = (now * fps) as u64;
                        }
                    }
                    let t = if wall {
                        began.elapsed().as_secs_f64()
                    } else {
                        due
                    };
                    frame += 1;
                    if t > seconds + warm || series.values().any(|v| cost > 0 && v.len() >= cost) {
                        break;
                    }
                    let day = hour / 24.0 + if sun { t / DAY_SECONDS } else { 0.0 };
                    renderer.set_day_fraction(day.rem_euclid(1.0) as f32);
                    weather_tick = case_tick + (t * 10.0) as u64;
                    renderer.set_weather_clock(weather_tick);
                    renderer.set_clock((!wall).then_some(30.0 + t as f32));
                    let view = view_at(t - warm);
                    renderer.set_camera(view);
                    let post = renderer.post_aa(&context, format, width, height);
                    let into = post.as_ref().map_or(&target_view, |p| p.source());
                    let drawing = Instant::now();
                    renderer.render_to(
                        &context.device,
                        &context.queue,
                        &live.scene,
                        into,
                        &depth_view,
                        width,
                        height,
                    );
                    if let Some(p) = &post {
                        p.run(&context, &target_view);
                    }
                    let cpu = drawing.elapsed().as_secs_f64() * 1000.0;
                    if cost > 0 {
                        if t >= warm {
                            series.entry("cpu_render").or_default().push(cpu);
                        }
                        let timings = renderer.read_gpu_timings(&context.device);
                        if t >= warm {
                            for (name, ms) in timings {
                                series.entry(name).or_default().push(ms);
                            }
                        }
                        continue;
                    }
                    let mut encoder = context.device.create_command_encoder(&Default::default());
                    let from = wgpu::TexelCopyTextureInfo {
                        texture: &target,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: cx, y: cy, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    };
                    let to = wgpu::TexelCopyTextureInfo {
                        texture: &middle,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    };
                    encoder.copy_texture_to_texture(
                        from,
                        to,
                        wgpu::Extent3d {
                            width: cw,
                            height: ch,
                            depth_or_array_layers: 1,
                        },
                    );
                    context.queue.submit(Some(encoder.finish()));
                    let rgba = sf_render::gpu::read_texture_rgba8(
                        &context.device,
                        &context.queue,
                        &middle,
                        cw,
                        ch,
                    )
                    .unwrap();
                    if t < warm {
                        continue;
                    }
                    let level = |x: usize, y: usize| {
                        let p = &rgba[(y * cw as usize + x) * 4..][..3];
                        (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])) / 3.0
                    };
                    let values: Vec<f32> = if points.is_empty() {
                        rgba.as_chunks::<4>()
                            .0
                            .iter()
                            .map(|p| (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])) / 3.0)
                            .collect()
                    } else {
                        let vp = view.view_projection(width as f32 / height as f32);
                        points
                            .iter()
                            .map(|p| {
                                let c = vp.transform_point4(*p);
                                let x = (c[0] / c[3] * 0.5 + 0.5) * width as f32 - 0.5 - cx as f32;
                                let y = (0.5 - c[1] / c[3] * 0.5) * height as f32 - 0.5 - cy as f32;
                                let (ix, iy) = (x.floor(), y.floor());
                                if ix < 0.0
                                    || iy < 0.0
                                    || ix >= (cw - 1) as f32
                                    || iy >= (ch - 1) as f32
                                {
                                    return 0.0;
                                }
                                let (fx, fy) = (x - ix, y - iy);
                                let (ix, iy) = (ix as usize, iy as usize);
                                let top = level(ix, iy) * (1.0 - fx) + level(ix + 1, iy) * fx;
                                let low =
                                    level(ix, iy + 1) * (1.0 - fx) + level(ix + 1, iy + 1) * fx;
                                top * (1.0 - fy) + low * fy
                            })
                            .collect()
                    };
                    match follow.as_mut() {
                        Some(f) => f.add(t - warm, &values),
                        None => {
                            follow = Some(Follow::new(values));
                            let picture = sf_render::gpu::Frame {
                                width: cw,
                                height: ch,
                                rgba8: rgba,
                            };
                            write_png(&out.join(format!("{cam}_{hour}_{case}.png")), &picture)
                                .unwrap();
                        }
                    }
                }
                if cost > 0 {
                    let mut line = String::new();
                    let mut shadows = 0.0;
                    let mut total = 0.0;
                    for (name, values) in &mut series {
                        values.sort_by(f64::total_cmp);
                        let median = values[values.len() / 2];
                        if *name != "cpu_render" {
                            total += median;
                        }
                        if name.starts_with("shadow")
                            || matches!(*name, "xlight_near" | "xlight_far")
                        {
                            shadows += median;
                        }
                        line += &format!("{name} {median:.3} ");
                    }
                    println!(
                        "{cam:<5} {hour:>5} {case:<5} shadow passes {shadows:.3} ms, all {total:.3} ms | {line}"
                    );
                } else if let Some(f) = follow {
                    if points.is_empty() {
                        // Where the points swing back, and how much each varies.
                        let rgba8 = (0..f.last.len())
                            .flat_map(|i| {
                                let varies = (f.high[i] - f.low[i]).min(255.0) as u8;
                                [(f.visible[i] * 30).min(255) as u8, varies, varies, 255]
                            })
                            .collect();
                        let map = sf_render::gpu::Frame {
                            width: cw,
                            height: ch,
                            rgba8,
                        };
                        write_png(&out.join(format!("{cam}_{hour}_{case}_map.png")), &map).unwrap();
                    }
                    println!("{cam:<5} {hour:>5} {case:<5} {}", f.report(seconds));
                    let csv: String = f
                        .frames
                        .iter()
                        .map(|(t, sum, big)| format!("{t:.4},{sum:.0},{big}\n"))
                        .collect();
                    std::fs::write(out.join(format!("{cam}_{hour}_{case}.csv")), csv).unwrap();
                }
            }
        }
    }
}

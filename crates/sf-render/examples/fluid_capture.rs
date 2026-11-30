// SPDX-License-Identifier: GPL-3.0-or-later
//! The fluid water's capture rig (RENDER-01-15): frame sequences of the moving water.
//!
//! `fluid_capture <out_dir> [map]` with `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS` set (map
//! default: Greyfell). It builds the live scene once and plays four scenes on a pinned clock,
//! stepping the water every 1/15 s and capturing every fourth step (16 frames, about 4 s):
//!
//! * `sea`: the open sea west of the monument's island, the swell running;
//! * `wake`: a figure walking from the shore into the largest lake, leaving a wake;
//! * `splash`: impacts on that lake, the rings running out and off the shore;
//! * `shore`: low over the sea at the island's coast, the waves breaking.
//!
//! Each frame is written at 1920x1080 (`<scene>_<k>.png`) and, with `BIG=1` (the default),
//! 3840x2160 (`<scene>_4k_<k>.png`), plus a contact sheet of the sequence
//! (`<scene>_sheet.png`). `SCENES=wake,splash` limits the scenes.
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
use sf_render::fluid::WaterField;
use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::math::Vec3;
use sf_render::objects::{map_placements, PlacedKind};
use sf_render::{
    build_live_scene_with, ground_transform, interpolated_position, write_png, Art, Camera,
    ClipKind, LiveArt,
};
use std::path::{Path, PathBuf};

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).expect(name))
}

/// The step the water moves by between renders, and how many steps one captured frame is.
const STEP: f32 = 1.0 / 15.0;
const PER_FRAME: u32 = 4;
const FRAMES: u32 = 16;
const WARM_UP: u32 = 30;

/// A 4 x 4 sheet of the frames at a quarter of their size.
fn contact_sheet(frames: &[Frame]) -> Frame {
    let (tw, th) = (480u32, 270u32);
    let mut out = Frame {
        width: tw * 4,
        height: th * 4,
        rgba8: vec![0; (tw * 4 * th * 4 * 4) as usize],
    };
    for (k, f) in frames.iter().take(16).enumerate() {
        let (ox, oy) = ((k as u32 % 4) * tw, (k as u32 / 4) * th);
        let sx = f.width as f32 / tw as f32;
        let sy = f.height as f32 / th as f32;
        for y in 0..th {
            for x in 0..tw {
                let mut acc = [0u32; 4];
                let mut n = 0;
                for dy in 0..sy as u32 {
                    for dx in 0..sx as u32 {
                        let px = (x as f32 * sx) as u32 + dx;
                        let py = (y as f32 * sy) as u32 + dy;
                        if px < f.width && py < f.height {
                            let i = ((py * f.width + px) * 4) as usize;
                            for (a, v) in acc.iter_mut().zip(&f.rgba8[i..i + 4]) {
                                *a += u32::from(*v);
                            }
                            n += 1;
                        }
                    }
                }
                let o = (((oy + y) * out.width + ox + x) * 4) as usize;
                for (v, a) in out.rgba8[o..o + 4].iter_mut().zip(acc) {
                    *v = (a / n.max(1)) as u8;
                }
            }
        }
    }
    out
}

/// What a scene does at each step: the renderer, the step, the seconds since its start.
type Act<'a> = Box<dyn FnMut(&mut GpuRenderer, u32, f32) + 'a>;

/// A scene to play: its camera, and what happens at each step.
struct Play<'a> {
    name: &'static str,
    camera: Camera,
    focus: f32,
    act: Act<'a>,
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
    let lakes = sf_render::water::lakes(&world, &doc.views.region_seeds);
    let lake = lakes.iter().max_by_key(|l| l.cells.len()).expect("a lake");
    let live_art = LiveArt::from_map(&art, &doc);
    let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    let field =
        WaterField::from_scene(&live.scene, sf_render::fluid::sea_level()).expect("a terrain");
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
                Some(ClipKind::Idle),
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
    let mut renderer = GpuRenderer::new(&context, &live.scene, format).unwrap();
    renderer.set_node_transforms(&transforms);
    for u in &updates {
        renderer.apply_mesh_update(&context.queue, u);
    }
    renderer.set_day_fraction(9.17 / 24.0);
    renderer.finish_sweep(&context.device, &context.queue);

    let ground = |x: f32, y: f32| live.heights.world_height(x * 1.4, y * 1.4);
    let (mx, my) = (f32::from(monument.x), f32::from(monument.y));

    // The lake: its middle, and the shore cell nearest the middle's south-west.
    let n = lake.cells.len() as f32;
    let (cx, cy) = (
        lake.cells.iter().map(|c| f32::from(c.x)).sum::<f32>() / n,
        lake.cells.iter().map(|c| f32::from(c.y)).sum::<f32>() / n,
    );
    // The shore cell with the widest shallows: walking in from it, how far the water stays
    // under 0.8 units deep.
    let inward_of = |c: &Cell| {
        let (dx, dy) = (cx - f32::from(c.x) - 0.5, cy - f32::from(c.y) - 0.5);
        let l = dx.hypot(dy).max(1e-3);
        (dx / l, dy / l)
    };
    let shallows = |c: &Cell| {
        let (ix, iy) = inward_of(c);
        let (x0, y0) = (f32::from(c.x) + 0.5, f32::from(c.y) + 0.5);
        let mut run = 0.0;
        while run < 12.0 {
            let d = field.depth_at((x0 + ix * run) * 1.4, (y0 + iy * run) * 1.4);
            if d > 0.8 {
                break;
            }
            run += 0.25;
        }
        run
    };
    let shore_cell = lake
        .cells
        .iter()
        .filter(|c| {
            let s = field.shore[usize::from(c.y) * field.side + usize::from(c.x)];
            (1.0..2.0).contains(&s)
        })
        .max_by(|a, b| shallows(a).total_cmp(&shallows(b)))
        .copied()
        .unwrap_or(Cell::new(cx as u16, cy as u16));
    let (sx, sy) = (f32::from(shore_cell.x) + 0.5, f32::from(shore_cell.y) + 0.5);
    let (ix, iy) = inward_of(&shore_cell);
    // How far in the water reaches half a unit: the walk turns there and wades along the shore.
    let mut wade = 0.0f32;
    while wade < 10.0 && field.depth_at((sx + ix * wade) * 1.4, (sy + iy * wade) * 1.4) < 0.5 {
        wade += 0.25;
    }
    println!(
        "lake: {} cells, middle ({cx:.0}, {cy:.0}), shore cell {shore_cell:?}, shallows {:.1} cells, wading at {wade:.1}",
        lake.cells.len(),
        shallows(&shore_cell)
    );
    // Around the shore cell: the ground against the lake's level, cell by cell (`L` lake cell,
    // `+` dry ground above the level, `-` ground under the level outside the lake).
    if std::env::var_os("PROBE").is_some() {
        let level = field.level[usize::from(shore_cell.y) * field.side + usize::from(shore_cell.x)];
        for dy in -8i32..=8 {
            let mut row = String::new();
            for dx in -8i32..=8 {
                let c = Cell::new(
                    (i32::from(shore_cell.x) + dx) as u16,
                    (i32::from(shore_cell.y) + dy) as u16,
                );
                let i = usize::from(c.y) * field.side + usize::from(c.x);
                let g = field.ground[i];
                let wet = world.grid.flags(c) & sf_game::map::cell_flags::WATER != 0;
                row.push(if lake.cells.contains(&c) {
                    'L'
                } else if wet {
                    'W'
                } else if g >= level {
                    '+'
                } else {
                    '-'
                });
            }
            println!("{row}");
        }
        // The Water-flagged cells next to the lake that the level leaves dry: how far above it.
        let mut above: Vec<f32> = Vec::new();
        for c in &lake.cells {
            for d in 0..8 {
                let Some(n) = c.step(sf_game::Direction::new(d)) else {
                    continue;
                };
                if !lake.cells.contains(&n)
                    && world.grid.flags(n) & sf_game::map::cell_flags::WATER != 0
                {
                    above.push(f32::from(world.grid.height(n)) * 0.01 - level);
                }
            }
        }
        above.sort_by(f32::total_cmp);
        if !above.is_empty() {
            println!(
                "water-flagged dry neighbours: {}, above the level by min {:.2} median {:.2} max {:.2}",
                above.len(),
                above[0],
                above[above.len() / 2],
                above[above.len() - 1]
            );
        }
    }
    // The figure that wades in: the first with a model.
    let walker = live
        .figures
        .iter()
        .find(|f| f.model.is_some())
        .expect("a figure");
    // The walk, in cells: from three cells up the bank into the lake to half a unit deep, then
    // along the shore keeping that depth; a point every 0.05 cells.
    let (lx, ly) = (-iy, ix);
    let mut path: Vec<(f32, f32)> = Vec::new();
    let mut d = -3.0f32;
    while d < wade {
        path.push((sx + ix * d, sy + iy * d));
        d += 0.05;
    }
    let (mut px, mut py) = (sx + ix * wade, sy + iy * wade);
    let (mut dx, mut dy) = (lx, ly);
    for _ in 0..400 {
        let (qx, qy) = (px + dx * 0.05, py + dy * 0.05);
        // Back to half a unit deep along the shore's normal.
        let mut best = (f32::MAX, qx, qy);
        for k in -20..=20 {
            let o = k as f32 * 0.05;
            let (rx, ry) = (qx + ix * o, qy + iy * o);
            let e = (field.depth_at(rx * 1.4, ry * 1.4) - 0.5).abs();
            if e < best.0 {
                best = (e, rx, ry);
            }
        }
        let (nx, ny) = (best.1 - px, best.2 - py);
        let l = nx.hypot(ny).max(1e-4);
        (dx, dy) = (nx / l, ny / l);
        (px, py) = (px + dx * 0.05, py + dy * 0.05);
        path.push((px, py));
    }
    let lake_level =
        field.level[usize::from(shore_cell.y) * field.side + usize::from(shore_cell.x)];
    // The camera: over the lake, looking across the wading stretch.
    let (mx_, my_) = path[path.len() * 2 / 5];
    let lake_camera = {
        let eye = Vec3::new(
            (mx_ + ix * 6.0) * 1.4,
            lake_level + 7.0,
            (my_ + iy * 6.0) * 1.4,
        );
        let target = Vec3::new(mx_ * 1.4, lake_level, my_ * 1.4);
        let mut c = Camera::look_at(eye, target, Vec3::Y).with_clip(0.3, 30_000.0);
        c.fov_y_degrees = 45.0;
        c
    };
    // The splashes: in deeper water in front of the shore, the camera over the lake looking
    // back at it.
    let (tx, ty) = (sx + ix * (wade + 4.0), sy + iy * (wade + 4.0));
    let splash_camera = {
        let eye = Vec3::new(
            (tx + ix * 7.0 + lx * 3.0) * 1.4,
            lake_level + 8.0,
            (ty + iy * 7.0 + ly * 3.0) * 1.4,
        );
        let target = Vec3::new(tx * 1.4, lake_level, ty * 1.4);
        let mut c = Camera::look_at(eye, target, Vec3::Y).with_clip(0.3, 30_000.0);
        c.fov_y_degrees = 45.0;
        c
    };
    // The coast nearest the monument: a grid point with ground next to the void, and the way
    // out to sea (towards the void around it).
    let side = field.side;
    let mut coast: Option<(f32, usize, usize)> = None;
    for y in 1..side - 1 {
        for x in 1..side - 1 {
            if field.void[y * side + x] {
                continue;
            }
            let open = [(1, 0), (0, 1), (-1, 0), (0, -1)].iter().any(|(dx, dy)| {
                let (nx, ny) = ((x as i32 + dx) as usize, (y as i32 + dy) as usize);
                field.void[ny * side + nx]
            });
            if open {
                let d = (x as f32 - mx).hypot(y as f32 - my);
                if coast.is_none_or(|c| d < c.0) {
                    coast = Some((d, x, y));
                }
            }
        }
    }
    let (_, kx, ky) = coast.expect("a coast");
    // What the coast and the lake look like in numbers.
    let mut coast_heights: Vec<f32> = Vec::new();
    for y in 1..side - 1 {
        for x in 1..side - 1 {
            let g = field.ground[y * side + x];
            if !field.void[y * side + x]
                && [(1i32, 0i32), (0, 1), (-1, 0), (0, -1)]
                    .iter()
                    .any(|(dx, dy)| {
                        field.void[(y as i32 + dy) as usize * side + (x as i32 + dx) as usize]
                    })
            {
                coast_heights.push(g);
            }
        }
    }
    coast_heights.sort_by(f32::total_cmp);
    let q = |f: f32| coast_heights[((coast_heights.len() - 1) as f32 * f) as usize];
    println!(
        "coast points: {}, ground quantiles 0/10/50/90%: {:.2} {:.2} {:.2} {:.2}",
        coast_heights.len(),
        q(0.0),
        q(0.1),
        q(0.5),
        q(0.9)
    );
    let depths: Vec<f32> = lake
        .cells
        .iter()
        .map(|c| field.depth_at((f32::from(c.x) + 0.5) * 1.4, (f32::from(c.y) + 0.5) * 1.4))
        .collect();
    println!(
        "lake depth: mean {:.2}, max {:.2}",
        depths.iter().sum::<f32>() / depths.len() as f32,
        depths.iter().copied().fold(0.0, f32::max)
    );
    let (mut ox, mut oy) = (0.0f32, 0.0f32);
    for dy in -6i32..=6 {
        for dx in -6i32..=6 {
            let (nx, ny) = (kx as i32 + dx, ky as i32 + dy);
            if nx < 0 || ny < 0 || nx as usize >= side || ny as usize >= side {
                continue;
            }
            if field.void[ny as usize * side + nx as usize] {
                ox += dx as f32;
                oy += dy as f32;
            }
        }
    }
    let l = ox.hypot(oy).max(1e-3);
    let (ox, oy) = (ox / l, oy / l);
    println!("coast at ({kx}, {ky}), out to sea ({ox:.2}, {oy:.2})");
    let (kx, ky) = (kx as f32, ky as f32);
    // Low over the sea off the coast, looking along it.
    let shore_camera = {
        let (ax, ay) = (-oy, ox);
        let eye = Vec3::new(
            (kx + ox * 9.0 + ax * 7.0) * 1.4,
            6.0,
            (ky + oy * 9.0 + ay * 7.0) * 1.4,
        );
        let target = Vec3::new(
            (kx + ox * 1.0 - ax * 6.0) * 1.4,
            0.5,
            (ky + oy * 1.0 - ay * 6.0) * 1.4,
        );
        let mut c = Camera::look_at(eye, target, Vec3::Y).with_clip(0.3, 30_000.0);
        c.fov_y_degrees = 50.0;
        c
    };
    let sea_camera = {
        let eye = Vec3::new((mx - 8.0) * 1.4, ground(mx, my) + 22.0, (my + 18.0) * 1.4);
        let target = Vec3::new((mx - 60.0) * 1.4, 0.0, (my - 10.0) * 1.4);
        let mut c = Camera::look_at(eye, target, Vec3::Y).with_clip(0.5, 30_000.0);
        c.fov_y_degrees = 50.0;
        c
    };

    let walk_speed = 1.8 / 1.4 / 0.05; // path points per second
    let walker_node = walker.node;
    let walker_fig = walker;
    let base = transforms.clone();
    let live_ref = &live;
    let queue = &context.queue;
    let splash_at = Vec3::new(tx * 1.4, 0.0, ty * 1.4);
    let splash_two = Vec3::new((tx + lx * 4.0) * 1.4, 0.0, (ty + ly * 4.0) * 1.4);
    let mut plays: Vec<Play> = vec![
        Play {
            name: "sea",
            camera: sea_camera,
            focus: 45.0,
            act: Box::new(|_, _, _| {}),
        },
        Play {
            name: "wake",
            camera: lake_camera,
            focus: 20.0,
            act: Box::new(move |r: &mut GpuRenderer, _k, t| {
                // Wait a second, then walk the path.
                let k = (((t - 1.0).max(0.0) * walk_speed) as usize).min(path.len() - 2);
                let ((x, y), (x2, y2)) = (path[k], path[k + 1]);
                let heading = (y2 - y).atan2(x2 - x);
                let mut tr = base.clone();
                let h = live_ref.heights.world_height(x * 1.4, y * 1.4);
                tr[walker_node] = ground_transform(x * 1.4, y * 1.4, h);
                r.set_node_transforms(&tr);
                let moving = t > 1.0;
                let clip = if moving {
                    ClipKind::Walk
                } else {
                    ClipKind::Idle
                };
                if let Some(u) = live_ref.pose_update(walker_fig, Some(clip), t, heading) {
                    r.apply_mesh_update(queue, &u);
                }
            }),
        },
        Play {
            name: "splash",
            camera: splash_camera,
            focus: 20.0,
            act: Box::new(move |r: &mut GpuRenderer, k, _t| {
                if k == WARM_UP + 2 {
                    r.splash(splash_at, 1.0);
                }
                if k == WARM_UP + 22 {
                    r.splash(splash_two, 0.6);
                }
            }),
        },
        Play {
            name: "shore",
            camera: shore_camera,
            focus: 20.0,
            act: Box::new(|_, _, _| {}),
        },
    ];
    if let Ok(only) = std::env::var("SCENES") {
        let wanted: Vec<&str> = only.split(',').map(str::trim).collect();
        plays.retain(|p| wanted.contains(&p.name));
    }
    let big = std::env::var("BIG").map_or(true, |v| v != "0");
    let mut clock = 100.0f32;
    for play in &mut plays {
        renderer.set_camera(play.camera);
        renderer.set_fog_shift(Some(play.focus));
        let mut frames = Vec::new();
        let start = clock;
        for k in 0..WARM_UP + FRAMES * PER_FRAME {
            clock += STEP;
            renderer.set_clock(Some(clock));
            (play.act)(&mut renderer, k, clock - start);
            let capture = k >= WARM_UP && (k - WARM_UP).is_multiple_of(PER_FRAME);
            let frame = renderer
                .render_offscreen(
                    &context.device,
                    &context.queue,
                    &live.scene,
                    1920,
                    1080,
                    format,
                )
                .unwrap();
            if !capture {
                continue;
            }
            let i = (k - WARM_UP) / PER_FRAME;
            write_png(&out.join(format!("{}_{i:02}.png", play.name)), &frame).unwrap();
            if big {
                let frame4k = renderer
                    .render_offscreen(
                        &context.device,
                        &context.queue,
                        &live.scene,
                        3840,
                        2160,
                        format,
                    )
                    .unwrap();
                write_png(&out.join(format!("{}_4k_{i:02}.png", play.name)), &frame4k).unwrap();
            }
            frames.push(frame);
        }
        renderer.set_node_transforms(&transforms);
        let sheet = contact_sheet(&frames);
        let path: &Path = &out.join(format!("{}_sheet.png", play.name));
        write_png(path, &sheet).unwrap();
        println!(
            "{}: {} frames, sheet {}",
            play.name,
            frames.len(),
            path.display()
        );
    }
}

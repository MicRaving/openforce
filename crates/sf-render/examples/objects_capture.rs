// SPDX-License-Identifier: GPL-3.0-or-later
//! Offscreen capture of a map with its objects, buildings and water (RENDER-01), through the
//! standard camera at a cell.
//!
//! `objects_capture <out.png> [map] [x y] [zoom step] [yaw degrees]` with `SPELLFORCE_INSTALL`
//! and `SPELLFORCE_CORPUS` set (map default: Greyfell; cell default: the hero monument). A tool,
//! not a gate: it prints what the scene drew and where the special objects stand.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::footprint::FootprintCatalog;
use sf_game::{Cell, JobTable, MapGrid, World};
use sf_render::objects::{map_placements, PlacedKind};
use sf_render::{
    build_live_scene_with, ground_transform, interpolated_position, render_live_offscreen,
    write_png, Art, LiveArt, StdCamera,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).expect(name))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().expect("out.png"));
    let install = env_path("SPELLFORCE_INSTALL");
    let corpus = env_path("SPELLFORCE_CORPUS");
    let map_path = args
        .get(1)
        .filter(|a| !a.is_empty() && a.as_str() != "-")
        .map(PathBuf::from)
        .unwrap_or_else(|| corpus.join("map/campaign/000_Greyfell.map"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    // `BC7_FLOOR=off`: test curated BC7 against alpha 0 (the pre-r44 look, for before/after).
    if std::env::var("BC7_FLOOR").is_ok_and(|v| v == "off") {
        sf_render::devtweak::set_bc7_alpha_floor(false);
    }
    let art = Art::open(&install, &db).unwrap();
    // `HD=on`: the `hd_textures` setting on (the curated `textures_hd` folder, if any).
    art.set_hd_textures(std::env::var("HD").is_ok_and(|v| v == "on"));
    let doc = sf_map::MapDocument::load(&map_path).unwrap();
    let footprints = FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    // The RTS part of a new Greyfell starts when the opening cutscene ends, at tick 1296
    // (SCRIPT-01), i.e. 09:10; `TICK=n` overrides it.
    world.tick = std::env::var("TICK")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1296);
    let units = sf_game::units::UnitCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    // `PLACE=unit:x:y[:owner],...` adds figures (unit 0 owner 1 is the hero).
    for item in std::env::var("PLACE").unwrap_or_default().split(',') {
        let v: Vec<u16> = item.split(':').filter_map(|p| p.parse().ok()).collect();
        if let [unit, x, y, ..] = v[..] {
            let owner = v.get(3).copied().unwrap_or(0);
            let slot = world.spawn_figure(unit, Cell::new(x, y), owner);
            println!("placed unit {unit} at ({x}, {y}): slot {slot:?}");
        }
    }

    // The map's resource deposits at their amounts (RTS-01-16, RENDER-01-15); `TAKE=id:n,...`
    // takes `n` from deposit `id` first (a worked stone draws a smaller rock).
    world.init_rts(
        &doc,
        Some(std::sync::Arc::new(
            sf_game::rts::RtsCatalog::from_database(&db),
        )),
        Some(std::sync::Arc::new(footprints.clone())),
    );
    for item in std::env::var("TAKE").unwrap_or_default().split(',') {
        if let Some((id, n)) = item.split_once(':') {
            if let (Ok(id), Ok(n)) = (id.parse(), n.parse()) {
                let left = world.rts.objects.take(id, n);
                println!("deposit {id}: took {n}, left {left:?}");
            }
        }
    }
    println!("deposits: {:?}", world.rts.objects.census());

    let placements = map_placements(&doc);
    let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
    for p in &placements {
        let k = match p.kind {
            PlacedKind::Object(id) if (0x301..=0x309).contains(&id) => "special",
            PlacedKind::Object(_) => "object",
            PlacedKind::Building(_) => "building",
        };
        *by_kind.entry(k).or_default() += 1;
        if let PlacedKind::Object(id) = p.kind {
            if (0x301..=0x309).contains(&id)
                || [777, 778, 2435, 2446].contains(&id)
                || (565..=568).contains(&id)
                || (2141..=2142).contains(&id)
                || (2162..=2163).contains(&id)
                || (2583..=2584).contains(&id)
                || (2602..=2608).contains(&id)
                || id == 2756
                || id == 2772
                || id == 3071
            {
                println!(
                    "special object {id} at ({}, {}) angle {}",
                    p.cell.x, p.cell.y, p.angle
                );
            }
        }
    }
    {
        let mut census: BTreeMap<u16, usize> = BTreeMap::new();
        for p in &placements {
            if let PlacedKind::Object(id) = p.kind {
                *census.entry(id).or_default() += 1;
            }
        }
        println!("census {census:?}");
    }
    println!("placements {by_kind:?}");
    {
        let library = sf_render::objects::ObjectLibrary::load(&art);
        let mut missing: BTreeMap<PlacedKind, usize> = BTreeMap::new();
        for p in &placements {
            // A deposit's drawable comes from the resource script (RENDER-01-15).
            if matches!(p.kind, PlacedKind::Object(id) if library.is_resource(id)) {
                continue;
            }
            let loads = library.art_of(p.kind).is_some_and(|o| {
                o.meshes.iter().any(|m| {
                    art.exists(&format!("mesh/{m}.msb"))
                        || art.exists(&format!("skinning/b20/{m}.msb"))
                })
            });
            if !loads {
                *missing.entry(p.kind).or_default() += 1;
            }
        }
        for (kind, n) in &missing {
            println!(
                "without art: {kind:?} x{n}: {:?}",
                library.art_of(*kind).map(|o| &o.meshes)
            );
        }
    }
    if std::env::var_os("LIST").is_some() {
        let list_all = std::env::var("LIST").is_ok_and(|v| v == "all");
        let library = sf_render::objects::ObjectLibrary::load(&art);
        for p in &placements {
            if let Some(o) = library.art_of(p.kind) {
                if list_all
                    || matches!(p.kind, PlacedKind::Building(_))
                    || !o.meshes.iter().any(|m| {
                        m.contains("tree")
                            || m.contains("bush")
                            || m.contains("grass")
                            || m.contains("rock")
                    })
                {
                    println!(
                        "placed {:?} at ({}, {}): {:?}",
                        p.kind, p.cell.x, p.cell.y, o.meshes
                    );
                }
            }
        }
    }
    let monument = placements
        .iter()
        .find(|p| matches!(p.kind, PlacedKind::Object(777 | 2435)))
        .map(|p| p.cell);

    for seed in &doc.views.region_seeds {
        let c = Cell::new(seed.w0, seed.w1);
        println!(
            "water source ({}, {}) depth {} kind {} ground {} flooded {}",
            seed.w0,
            seed.w1,
            seed.w2,
            seed.b0,
            world.grid.height(c),
            world.grid.flags(c) & sf_game::map::cell_flags::WATER != 0
        );
    }
    for lake in sf_render::water::lakes(&world, &doc.views.region_seeds) {
        let (lo, hi) = lake
            .cells
            .iter()
            .fold(((u16::MAX, u16::MAX), (0, 0)), |(lo, hi), c| {
                (
                    (lo.0.min(c.x), lo.1.min(c.y)),
                    (hi.0.max(c.x), hi.1.max(c.y)),
                )
            });
        println!(
            "lake level {} cells {} from {lo:?} to {hi:?}",
            lake.level,
            lake.cells.len()
        );
    }

    if std::env::var_os("DUMP").is_some() {
        // A coarse map: height / 500 per 8x8 block centre, `.` for tile 0, `~` for water.
        let side = world.grid.size();
        for y in (0..side).step_by(8) {
            let row: String = (0..side)
                .step_by(8)
                .map(|x| {
                    let c = Cell::new(x, y);
                    if world.grid.flags(c) & sf_game::map::cell_flags::WATER != 0 {
                        '~'
                    } else if world.grid.cell(c).is_some_and(|s| s.tile == 0) {
                        '.'
                    } else {
                        char::from_digit(u32::from(world.grid.height(c) / 500).min(35), 36)
                            .unwrap_or('#')
                    }
                })
                .collect();
            println!("{y:4} {row}");
        }
    }

    // `HGRID=x,y,r` prints the raw heights round a cell: the map file's, then the world's after
    // the load-time footprint flattening.
    if let Ok(spec) = std::env::var("HGRID") {
        let v: Vec<i32> = spec.split(',').filter_map(|p| p.parse().ok()).collect();
        if let [cx, cy, r] = v[..] {
            let file = doc.height_field().unwrap_or_default();
            let side = i32::from(world.grid.size());
            for (title, from_file) in [("file", true), ("world", false)] {
                println!("heights ({title}):");
                for y in cy - r..=cy + r {
                    let row: Vec<String> = (cx - r..=cx + r)
                        .map(|x| {
                            let h = if from_file {
                                file.get((y * side + x) as usize).copied().unwrap_or(0)
                            } else {
                                world.grid.height(Cell::new(x as u16, y as u16))
                            };
                            format!("{h:5}")
                        })
                        .collect();
                    println!("{y:4} {}", row.join(""));
                }
            }
        }
    }
    let started = Instant::now();
    let mut live_art = LiveArt::from_map(&art, &doc);
    // `KINDS=id,id,...` with `KINDS_AT=x,y,spacing,per_row`: the scene holds only these object
    // kinds, one each, on a grid of cells from (x, y) (RENDER-05-I6: one capture shows every kind).
    if let Ok(kinds) = std::env::var("KINDS") {
        let at: Vec<u16> = std::env::var("KINDS_AT")
            .unwrap_or_else(|_| "60,250,3,10".into())
            .split(',')
            .filter_map(|p| p.parse().ok())
            .collect();
        if let [x, y, step, per_row] = at[..] {
            live_art.placements = kinds
                .split(',')
                .filter_map(|k| k.trim().parse::<u16>().ok())
                .enumerate()
                .map(|(i, id)| {
                    let (col, row) = (i as u16 % per_row, i as u16 / per_row);
                    sf_render::objects::Placement {
                        kind: PlacedKind::Object(id),
                        cell: Cell::new(x + col * step, y + row * step),
                        angle: 0,
                        adorn: None,
                    }
                })
                .collect();
        }
    }
    println!(
        "library: {} objects, {} buildings",
        live_art.library.object_count(),
        live_art.library.building_count()
    );
    let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    println!("scene built in {:.1} s", started.elapsed().as_secs_f32());
    // `LIGHTMAP=out.png` writes the light map: red the sun plane, green the sky plane.
    if let (Some(out), Some(map)) = (
        std::env::var_os("LIGHTMAP"),
        live.scene
            .terrain_surface
            .as_ref()
            .and_then(|s| s.lightmap.as_ref()),
    ) {
        let rgba8 = map
            .sun
            .iter()
            .zip(&map.sky)
            .flat_map(|(s, k)| [*s, *k, 0, 255])
            .collect();
        let side = map.side as u32;
        let frame = sf_render::GpuFrame {
            width: side,
            height: side,
            rgba8,
        };
        write_png(&PathBuf::from(out), &frame).unwrap();
    }
    if let Some(surface) = &live.scene.terrain_surface {
        for layer in surface.layers.iter() {
            let path = layer
                .name
                .strip_prefix("ground Landscape(")
                .and_then(|n| n.strip_suffix(')'))
                .and_then(|n| n.parse::<u16>().ok())
                .and_then(|n| art.landscape_texture(n));
            println!("{} {}x{} {path:?}", layer.name, layer.width, layer.height);
        }
    }
    for note in &live.scene.notes {
        println!("note: {note}");
    }
    println!(
        "nodes {} meshes {} materials {} textures {}",
        live.scene.nodes.len(),
        live.scene.meshes.len(),
        live.scene.materials.len(),
        live.scene.textures.len()
    );

    if std::env::var_os("MATS").is_some() {
        // Every material that is not plain opaque: blend, depth write, its texture.
        let mut seen = std::collections::BTreeSet::new();
        for m in &live.scene.materials {
            let Some(t) = m.texture.and_then(|t| live.scene.textures.get(t)) else {
                continue;
            };
            if m.blend != sf_render::scene::Blend::Opaque {
                continue;
            }
            let Ok(texels) = t.texels() else {
                continue;
            };
            let px = (texels.len() / 4).max(1) as f32;
            let partial = texels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[3] != 0 && p[3] != 255)
                .count() as f32
                / px;
            if partial >= 0.15 && seen.insert(t.name.clone()) {
                println!(
                    "opaque-with-soft-alpha {:?} texture {} partial {:.0}%",
                    m.name,
                    t.name,
                    partial * 100.0
                );
            }
        }
        if let Ok(pat) = std::env::var("MATS") {
            for m in &live.scene.materials {
                let tex = m.texture.and_then(|t| live.scene.textures.get(t));
                if tex.is_some_and(|t| t.name.contains(&pat)) {
                    println!(
                        "match {:?} {:?} depth {} tex {:?}",
                        m.name,
                        m.blend,
                        m.depth_write,
                        tex.map(|t| &t.name)
                    );
                }
            }
        }
        for m in &live.scene.materials {
            if m.blend != sf_render::scene::Blend::Opaque {
                let tex = m.texture.and_then(|t| live.scene.textures.get(t));
                let line = format!(
                    "material {:?} {:?} depth_write {} alpha {:.2} texture {:?}",
                    m.name,
                    m.blend,
                    m.depth_write,
                    m.base_color[3],
                    tex.map(|t| &t.name)
                );
                if seen.insert(line.clone()) {
                    println!("{line}");
                }
            }
        }
    }
    if std::env::var_os("FIGS").is_some() {
        for (index, f) in world.figures().filter(|(_, f)| !f.is_free()) {
            let meshes = art
                .dress(f, sf_render::HeroLook::default())
                .map(|r| r.meshes.join("+"))
                .unwrap_or_default();
            println!(
                "figure {index} unit {} npc {} at ({}, {}): {meshes}",
                f.unit_id, f.npc_id, f.cell.x, f.cell.y
            );
        }
    }
    let num = |i: usize| args.get(i).and_then(|v| v.parse::<f32>().ok());
    let cell = match (num(2), num(3)) {
        (Some(x), Some(y)) => Cell::new(x as u16, y as u16),
        _ => monument.unwrap_or(Cell::new(256, 256)),
    };
    let mut camera = StdCamera::at_cell(cell.x, cell.y);
    if let Some(step) = num(4) {
        camera.step = step as usize;
    }
    if let Some(yaw) = num(5) {
        camera.yaw = yaw.to_radians();
    }
    if let Some(pitch) = std::env::var("PITCH")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
    {
        camera.pitch = pitch.to_radians();
    }
    camera.update(10.0);
    let view = camera.view(&live.heights);
    // `SIZE=1920x1080` overrides the capture size.
    let (width, height) = std::env::var("SIZE")
        .ok()
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((1600, 900));
    let mut render_camera = view.render_camera(width, height);
    // `ORBIT=x,y,distance,yaw,pitch` (cells, metres, degrees) looks at a point 1 m above the
    // ground of cell (x, y) from that distance, yaw 0 from -y (the default camera's side).
    if let Ok(orbit) = std::env::var("ORBIT") {
        let v: Vec<f32> = orbit.split(',').filter_map(|p| p.parse().ok()).collect();
        if let [x, y, dist, yaw, pitch] = v[..] {
            let (wx, wy) = (x * 1.4, y * 1.4);
            let ground = live.heights.world_height(wx, wy);
            let target = sf_render::math::Vec3::new(wx, ground + 1.0, wy);
            let (yaw, pitch) = (yaw.to_radians(), pitch.to_radians());
            let eye = sf_render::math::Vec3::new(
                wx + dist * pitch.cos() * yaw.sin(),
                ground + 1.0 + dist * pitch.sin(),
                wy - dist * pitch.cos() * yaw.cos(),
            );
            render_camera = sf_render::Camera::look_at(eye, target, sf_render::math::Vec3::Y)
                .with_clip(0.3, 3000.0);
            render_camera.fov_y_degrees = 40.0;
        }
    }
    println!(
        "camera eye {:?} target {:?}",
        render_camera.eye, render_camera.target
    );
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
                Some(if std::env::var_os("WALK").is_some() {
                    sf_render::ClipKind::Walk
                } else {
                    sf_render::ClipKind::Idle
                }),
                0.3,
                sf_render::heading_of_direction(f.direction.index()),
            ) {
                updates.push(u);
            }
        }
    }
    let started = Instant::now();
    match render_live_offscreen(&live, render_camera, &transforms, &updates, width, height).unwrap()
    {
        Some(frame) => {
            write_png(&out, &frame).unwrap();
            println!(
                "wrote {} at ({}, {}) in {:.2} s",
                out.display(),
                cell.x,
                cell.y,
                started.elapsed().as_secs_f32()
            );
        }
        None => println!("no adapter"),
    }
}

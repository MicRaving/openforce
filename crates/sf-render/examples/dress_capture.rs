// SPDX-License-Identifier: GPL-3.0-or-later
//! Offscreen captures of dressed figures (FIG-STAT-T4): the default hero, a fighter avatar with
//! a sword, a shield and plate, and two Greyfell units, each idle and mid-attack.
//!
//! `dress_capture <out_dir> [head] [female]` with `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS`
//! set. A tool, not a gate: it writes PNGs and prints what each figure was made of.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::figure::Weapon;
use sf_game::{Cell, Figure, JobTable, MapGrid, World};
use sf_render::math::{Mat4, Vec3};
use sf_render::{
    build_live_scene_with, ground_transform, render_live_offscreen, write_png, Art, Camera,
    ClipKind, HeroLook, LiveArt, MeshUpdate,
};
use std::path::PathBuf;

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).expect(name))
}

fn avatar(equipment: [u16; 16], kind: u16) -> Figure {
    Figure {
        owner: 1,
        unit_id: 0,
        equipment,
        melee: Weapon {
            kind,
            ..Weapon::default()
        },
        ..Figure::default()
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().expect("out dir"));
    std::fs::create_dir_all(&out).unwrap();
    let head: u16 = args.get(1).and_then(|h| h.parse().ok()).unwrap_or(1);
    let female = args.get(2).is_some_and(|f| f == "female");
    let install = env_path("SPELLFORCE_INSTALL");
    let corpus = env_path("SPELLFORCE_CORPUS");
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();

    let map_path = corpus.join("map/campaign/000_Greyfell.map");
    let mut greyfell = sf_render::world_from_map_file(&map_path).unwrap();
    let doc = sf_map::MapDocument::load(&map_path).unwrap();
    let catalog = sf_game::units::UnitCatalog::from_database(&db);
    greyfell.populate_from_map(&doc, &catalog);
    let mut npcs: Vec<(u16, Figure)> = Vec::new();
    for (index, f) in greyfell.figures().filter(|(_, f)| !f.is_free()) {
        let look = HeroLook::default();
        let Some(r) = art.dress(f, look) else {
            if std::env::var_os("VERBOSE").is_some() {
                println!("undressed {index} unit {} eq {:?}", f.unit_id, f.equipment);
            }
            continue;
        };
        if std::env::var_os("VERBOSE").is_some() {
            println!(
                "fig {index} unit {} eq {:?} -> {:?}",
                f.unit_id, f.equipment, r
            );
        }
        if f.unit_id != 0
            && !r.attachments.is_empty()
            && !npcs.iter().any(|(_, g)| g.unit_id == f.unit_id)
        {
            println!(
                "greyfell figure {index} unit {} race {} melee {:?} -> {:?}",
                f.unit_id, f.race, f.melee.kind, r
            );
            npcs.push((index, f.clone()));
        }
    }
    let want: Vec<usize> = std::env::var("NPC")
        .ok()
        .map(|s| s.split(',').filter_map(|v| v.parse().ok()).collect())
        .unwrap_or_else(|| vec![0, 1]);

    let mut subjects: Vec<(String, Figure)> = vec![
        (
            "hero".into(),
            avatar(
                {
                    let mut e = [0u16; 16];
                    e[1] = 684;
                    e[2] = 578;
                    e
                },
                3,
            ),
        ),
        (
            "fighter".into(),
            avatar(
                {
                    let mut e = [0u16; 16];
                    e[0] = 343;
                    e[1] = 31;
                    e[2] = 385;
                    e[3] = 73;
                    e[5] = 528;
                    e
                },
                4,
            ),
        ),
    ];
    for w in want {
        if let Some((i, f)) = npcs.get(w) {
            subjects.push((format!("npc{i}_u{}", f.unit_id), f.clone()));
        }
    }

    let side = 32u16;
    let mut world = World::new(MapGrid::flat(side), JobTable::from_millis(&[]));
    for (i, (_, f)) in subjects.iter().enumerate() {
        let cell = Cell::new(6 + 3 * i as u16, 10);
        let mut f = f.clone();
        f.cell = cell;
        f.destination = cell;
        world.insert(i as u16 + 1, f);
    }
    let live_art = LiveArt {
        art: &art,
        tile_numbers: Vec::new(),
        hero: HeroLook { head, female },
        placements: Vec::new(),
        library: Default::default(),
        water_sources: Vec::new(),
        weather_slots: Vec::new(),
    };
    let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    println!(
        "figures {} skinned {}",
        live.figures.len(),
        live.scene.stats.skinned_figures
    );
    let cell = sf_render::std_camera::CELL_SIZE;
    let cx = (6.0 + 3.0 * (subjects.len() as f32 - 1.0) / 2.0) * cell;
    let target = Vec3::new(cx, 0.9, 10.0 * cell);
    let eye = Vec3::new(cx, 1.8, 10.0 * cell - 3.4 - 0.9 * subjects.len() as f32);
    let mut camera = Camera::look_at(eye, target, Vec3::Y);
    if let Some(i) = std::env::var("ZOOM")
        .ok()
        .and_then(|z| z.parse::<f32>().ok())
    {
        // Close-up of one subject (its index), upper body.
        let x = (6.0 + 3.0 * i) * cell;
        camera = Camera::look_at(
            Vec3::new(x + 0.4, 1.6, 10.0 * cell - 2.2),
            Vec3::new(x, 1.35, 10.0 * cell),
            Vec3::Y,
        );
    }
    let mut transforms: Vec<Mat4> = live.base_transforms.clone();
    for (i, fig) in live.figures.iter().enumerate() {
        let x = (6.0 + 3.0 * i as f32) * cell;
        transforms[fig.node] = ground_transform(x, 10.0 * cell, 0.0);
    }
    let yaw = -std::f32::consts::FRAC_PI_2;
    for (label, kind, frac) in [
        ("idle", ClipKind::Idle, 0.0f32),
        ("attack", ClipKind::Attack, 0.45),
        ("hit", ClipKind::Hit, 0.4),
    ] {
        let mut updates: Vec<MeshUpdate> = Vec::new();
        for fig in &live.figures {
            let model = fig.model.and_then(|m| live.models.get(m));
            if let Some(model) = model {
                let dur = model
                    .clip(kind)
                    .map_or(0.0, |(k, a)| if k == kind { a.duration } else { 0.0 });
                updates.push(MeshUpdate::vertices(
                    fig.mesh,
                    0,
                    model.pose(Some(kind), dur * frac, yaw),
                ));
            }
        }
        let name = if female {
            format!("{label}_f")
        } else {
            label.to_string()
        };
        let path = out.join(format!("dress_{name}_h{head}.png"));
        match render_live_offscreen(&live, camera, &transforms, &updates, 1400, 520).unwrap() {
            Some(frame) => {
                write_png(&path, &frame).unwrap();
                println!("wrote {}", path.display());
            }
            None => println!("no adapter"),
        }
    }
    for (i, fig) in live.figures.iter().enumerate() {
        let kinds = fig
            .model
            .and_then(|m| live.models.get(m))
            .map(|m| m.clip_kinds());
        println!("{}: clips {:?}", subjects[i].0, kinds);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Close-up captures of a human worker carrying its good (RENDER-01-20, M-A L4 vis-l7): the
//! right-hand mount, the walk-group carry movie and the good's disappearance.
//!
//! `carry_capture <out_dir>` with `SPELLFORCE_INSTALL` set. A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::{Cell, Figure, JobTable, MapGrid, World};
use sf_render::figure_anim::carry_walk;
use sf_render::math::{Mat4, Vec3};
use sf_render::{
    build_live_scene_with, ground_transform, render_live_offscreen, write_png, Art, Camera,
    ClipKind, HeroLook, LiveArt, MeshUpdate,
};
use std::path::PathBuf;

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).expect(name))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().expect("out dir"));
    std::fs::create_dir_all(&out).unwrap();
    let install = env_path("SPELLFORCE_INSTALL");
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();

    let mut worker = Figure {
        owner: 1,
        unit_id: 0,
        race: 1,
        ..Figure::default()
    };
    worker.equipment[2] = 81; // figure_human_worker (plain body, 0x006F83D0)
    worker.job.task = sf_game::rts::task::WORKER;
    worker.good = std::env::var("GOOD")
        .ok()
        .and_then(|g| g.parse().ok())
        .unwrap_or(3);
    let cell = Cell::new(8, 10);
    worker.cell = cell;
    worker.destination = cell;
    let mut world = World::new(MapGrid::flat(24), JobTable::from_millis(&[]));
    world.insert(1, worker.clone());

    let live_art = LiveArt {
        art: &art,
        tile_numbers: Vec::new(),
        hero: HeroLook::default(),
        placements: Vec::new(),
        library: Default::default(),
        water_sources: Vec::new(),
        weather_slots: Vec::new(),
    };
    let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    println!("figures {}", live.figures.len());
    let cell_size = sf_render::std_camera::CELL_SIZE;
    let (x, z) = (8.0 * cell_size, 10.0 * cell_size);
    let mut transforms: Vec<Mat4> = live.base_transforms.clone();
    for fig in &live.figures {
        transforms[fig.node] = ground_transform(x, z, 0.0);
    }
    let yaw = -std::f32::consts::FRAC_PI_2 + 0.5;
    // Four moments through the carry cycle, plus the same walk empty-handed as the reference.
    for (label, kind, frac, good) in [
        (
            "carry_0",
            carry_walk(worker.good).unwrap_or(ClipKind::Walk),
            0.0,
            worker.good,
        ),
        (
            "carry_1",
            carry_walk(worker.good).unwrap_or(ClipKind::Walk),
            0.25,
            worker.good,
        ),
        (
            "carry_2",
            carry_walk(worker.good).unwrap_or(ClipKind::Walk),
            0.5,
            worker.good,
        ),
        (
            "carry_3",
            carry_walk(worker.good).unwrap_or(ClipKind::Walk),
            0.75,
            worker.good,
        ),
        ("empty", ClipKind::Walk, 0.25, 0),
    ] {
        let mut updates: Vec<MeshUpdate> = Vec::new();
        for fig in &live.figures {
            let Some(model) = fig.model.and_then(|m| live.models.get(m)) else {
                continue;
            };
            let dur = model.clip(kind).map_or(0.0, |(_, a)| a.duration);
            updates.push(MeshUpdate::vertices(
                fig.mesh,
                0,
                model.pose_blended_carry(
                    Some((kind, dur * frac)),
                    None,
                    yaw,
                    (good != 0).then_some(good),
                ),
            ));
        }
        let camera = Camera::look_at(
            Vec3::new(x + 1.1, 1.75, z - 2.6),
            Vec3::new(x, 1.15, z),
            Vec3::Y,
        );
        let path = out.join(format!("carry_{label}.png"));
        match render_live_offscreen(&live, camera, &transforms, &updates, 720, 900).unwrap() {
            Some(frame) => {
                write_png(&path, &frame).unwrap();
                println!("wrote {} ({kind:?})", path.display());
            }
            None => println!("no adapter"),
        }
    }
}

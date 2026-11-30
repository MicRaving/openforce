// SPDX-License-Identifier: GPL-3.0-or-later
//! The avatar in a robe (`ITEM`, default 578) seen from the side, rendered offscreen through the
//! live scene's own material path, with the curated folder `GAMEDATA` (default the owner's
//! `%LOCALAPPDATA%\OpenForce\gamedata`) and `HD=0|1`. `robe_side <out.png>`. A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::{Cell, Figure, JobTable, MapGrid, World};
use sf_render::math::{Mat4, Vec3};
use sf_render::{
    build_live_scene_with, ground_transform, render_live_offscreen, write_png, Art, Camera,
    ClipKind, HeroLook, LiveArt, MeshUpdate,
};
use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(std::env::args().nth(1).expect("out png"));
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let gamedata = std::env::var_os("GAMEDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
                .join("OpenForce")
                .join("gamedata")
        });
    art.set_curated_textures(Some(sf_assets::GamedataDir::at(&gamedata)));
    let hd = std::env::var("HD").map_or(true, |v| v != "0");
    art.set_hd_textures(hd);
    let item: u16 = std::env::var("ITEM")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(578);
    let female = std::env::var_os("FEMALE").is_some();
    let mut equipment = [0u16; 16];
    equipment[2] = item;
    let mut f = Figure {
        owner: 1,
        unit_id: 0,
        equipment,
        ..Figure::default()
    };
    let mut world = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
    let cell = Cell::new(10, 10);
    f.cell = cell;
    f.destination = cell;
    world.insert(1, f);
    let live_art = LiveArt {
        art: &art,
        tile_numbers: Vec::new(),
        hero: HeroLook { head: 1, female },
        placements: Vec::new(),
        library: Default::default(),
        water_sources: Vec::new(),
        weather_slots: Vec::new(),
    };
    let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    let c = sf_render::std_camera::CELL_SIZE;
    let x = 10.0 * c;
    let z = 10.0 * c;
    let pitch: f32 = std::env::var("PITCH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8.0);
    let dist = 3.2f32;
    let eye = Vec3::new(
        x + dist * pitch.to_radians().cos(),
        0.9 + dist * pitch.to_radians().sin(),
        z,
    );
    let camera = Camera::look_at(eye, Vec3::new(x, 0.85, z), Vec3::Y);
    let mut transforms: Vec<Mat4> = live.base_transforms.clone();
    for fig in &live.figures {
        transforms[fig.node] = ground_transform(x, z, 0.0);
    }
    let mut updates: Vec<MeshUpdate> = Vec::new();
    for fig in &live.figures {
        if let Some(model) = fig.model.and_then(|m| live.models.get(m)) {
            updates.push(MeshUpdate::vertices(
                fig.mesh,
                0,
                model.pose(Some(ClipKind::Idle), 0.0, 0.0),
            ));
        }
    }
    match render_live_offscreen(&live, camera, &transforms, &updates, 900, 900).unwrap() {
        Some(frame) => {
            write_png(&out, &frame).unwrap();
            println!("wrote {}", out.display());
        }
        None => println!("no adapter"),
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Close-ups of the figures of a map (M-A L4): the owner's check of faces and idle poses.
//!
//! `figure_closeup <out_dir>` with `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS` set, and
//! - `MAP=<file>` the map (default Greyfell), `FIGS=2,8,9` the figure slots to shoot (each gets a
//!   full-body and a head picture per time), `TIMES=0,0.5,1` idle times in seconds;
//! - or `HEADS=male|female` to shoot the 32 creation heads on the default hero (`HEAD_FROM`,
//!   `HEAD_TO` pick a range) instead, in `CLIP` at `TIMES` (the hero's talk movies: `CLIP=talk`).
//!
//! `AZ=<degrees>` turns the camera about the figure (0 = from the front, 90 = from its side) and
//! `CLIP=idle|walk|run|war|attack|cast|hit|die|idlewar|special1..6` picks the movie (default idle).
//!
//! `ELEV=<degrees>` raises the camera above the horizon; `BIND=1` draws the bind pose instead of a movie; `PIXELS=<n>` multiplies the picture size.
//!
//! `DAY=<fraction>` lights the figure with the world's sun at that time of day, shadow map
//! included; `TURN=<degrees>` turns the figure and the camera together (the sun comes from
//! another side of the figure).
//!
//! A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::{Cell, Figure, JobTable, MapGrid, World};
use sf_render::math::{Mat4, Vec3};
use sf_render::{
    build_live_scene_with, ground_transform, render_live_offscreen_lit, write_png, Art, Camera,
    ClipKind, HeroLook, LiveArt, MeshUpdate,
};
use std::path::{Path, PathBuf};

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).expect(name))
}

fn clip_from_env() -> ClipKind {
    match std::env::var("CLIP").unwrap_or_default().as_str() {
        "walk" => ClipKind::Walk,
        "run" => ClipKind::Run,
        "attack" => ClipKind::Attack,
        "die" => ClipKind::Die,
        "special1" => ClipKind::Special(1),
        "special2" => ClipKind::Special(2),
        "special3" => ClipKind::Special(3),
        "special4" => ClipKind::Special(4),
        "special5" => ClipKind::Special(5),
        "special6" => ClipKind::Special(6),
        "idlewar" => ClipKind::IdleWar,
        "war" => ClipKind::War,
        "cast" => ClipKind::Cast,
        "hit" => ClipKind::Hit,
        "talk" => ClipKind::Talk,
        "talkidle" => ClipKind::TalkIdle,
        _ => ClipKind::Idle,
    }
}

fn list<T: std::str::FromStr>(name: &str) -> Vec<T> {
    std::env::var(name)
        .unwrap_or_default()
        .split(',')
        .filter_map(|v| v.trim().parse().ok())
        .collect()
}

/// Shoot one figure in a flat world: a full-body and a head picture at each idle time.
fn shoot(
    art: &Art,
    figure: &Figure,
    look: HeroLook,
    times: &[f32],
    out: &Path,
    label: &str,
    kind: ClipKind,
) {
    println!("{label}: {:?}", art.dress(figure, look));
    let mut world = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
    let cell = Cell::new(16, 16);
    let mut f = figure.clone();
    f.cell = cell;
    f.destination = cell;
    world.insert(1, f);
    let live_art = LiveArt {
        art,
        tile_numbers: Vec::new(),
        hero: look,
        placements: Vec::new(),
        library: Default::default(),
        water_sources: Vec::new(),
        weather_slots: Vec::new(),
    };
    let mut live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    // TINT=1: each submesh of the figure in its own flat colour (which layer is which).
    if std::env::var_os("TINT").is_some() {
        const PALETTE: [[f32; 4]; 8] = [
            [1.0, 0.2, 0.2, 1.0],
            [0.2, 1.0, 0.2, 1.0],
            [0.2, 0.4, 1.0, 1.0],
            [1.0, 1.0, 0.2, 1.0],
            [1.0, 0.2, 1.0, 1.0],
            [0.2, 1.0, 1.0, 1.0],
            [1.0, 0.6, 0.2, 1.0],
            [0.6, 0.6, 0.6, 1.0],
        ];
        let meshes: Vec<usize> = live.figures.iter().map(|f| f.mesh).collect();
        for mesh in meshes {
            let ranges: Vec<usize> = live.scene.meshes[mesh]
                .submeshes
                .iter()
                .map(|s| s.material)
                .collect();
            for (k, material) in ranges.into_iter().enumerate() {
                let m = &mut live.scene.materials[material];
                m.texture = None;
                m.base_color = PALETTE[k % PALETTE.len()];
                println!("submesh {k}: {:?}", PALETTE[k % PALETTE.len()]);
            }
        }
    }
    let cs = sf_render::std_camera::CELL_SIZE;
    let (x, z) = (16.0 * cs, 16.0 * cs);
    let mut transforms: Vec<Mat4> = live.base_transforms.clone();
    for fig in &live.figures {
        transforms[fig.node] = ground_transform(x, z, 0.0);
    }
    let Some(model) = live
        .figures
        .first()
        .and_then(|f| f.model)
        .and_then(|m| live.models.get(m))
    else {
        println!("{label}: no model");
        return;
    };
    let height = model.height().max(0.5);
    let turn = std::env::var("TURN")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(0.0)
        .to_radians();
    let az = std::env::var("AZ")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(0.0)
        .to_radians();
    let az_label = az;
    let az = az + turn;
    let (saz, caz) = az.sin_cos();
    let dist = height * 2.2;
    // ELEV=<degrees>: the camera looks down from this angle above the horizon.
    let elev = std::env::var("ELEV")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(0.0)
        .to_radians();
    let (eye_up, eye_back) = (dist * elev.sin(), elev.cos());
    println!(
        "{label}: asked {kind:?}, plays {:?}",
        model.clip(kind).map(|(k, a)| (k, a.duration))
    );
    // The yaw that faces the camera standing at -z (dress_capture's rule).
    let yaw = -std::f32::consts::FRAC_PI_2 + turn;
    let views = [
        (
            "full",
            Camera::look_at(
                Vec3::new(
                    x + dist * eye_back * saz,
                    height * 0.5 + eye_up,
                    z - dist * eye_back * caz,
                ),
                Vec3::new(x, height * 0.5, z),
                Vec3::Y,
            ),
            (480, 640),
        ),
        (
            "head",
            Camera::look_at(
                Vec3::new(
                    x + 0.15 * caz + 0.75 * saz,
                    height * 0.92,
                    z - 0.75 * caz + 0.15 * saz,
                ),
                Vec3::new(x, height * 0.9, z),
                Vec3::Y,
            ),
            (480, 480),
        ),
    ];
    for t in times {
        let updates: Vec<MeshUpdate> = live
            .figures
            .iter()
            .filter_map(|fig| {
                let model = fig.model.and_then(|m| live.models.get(m))?;
                let clip = (std::env::var_os("BIND").is_none()).then_some(kind);
                // GPU_SKIN=1: the pose skinned by the renderer's compute pass (perf4-r40).
                if std::env::var_os("GPU_SKIN").is_some() {
                    let to = clip.map(|k| (k, *t));
                    let pose = model.skin_pose(to, None, yaw, None, Default::default())?;
                    return Some(MeshUpdate::skinned(fig.mesh, pose));
                }
                let mut posed = model.pose(clip, *t, yaw);
                // HIDE_LAYERS=4,5: the surfaces (`layer_fix::layers_of`) of submesh `HIDE_SUB`
                // (default 1) collapsed to a point, to see which one a patch belongs to.
                if let Ok(list) = std::env::var("HIDE_LAYERS") {
                    let sub = std::env::var("HIDE_SUB")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(1);
                    let layers = sf_render::layer_fix::layers_of(&model.mesh, sub);
                    for n in list.split(',').filter_map(|n| n.parse::<usize>().ok()) {
                        for &v in layers.get(n).map_or(&[][..], |l| &l.vertices[..]) {
                            posed[v as usize].position = [0.0; 3];
                        }
                    }
                }
                Some(MeshUpdate::vertices(fig.mesh, 0, posed))
            })
            .collect();
        let mul = std::env::var("PIXELS")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(1);
        for (view, camera, (w, h)) in &views {
            let (w, h) = (w * mul, h * mul);
            let path = out.join(format!(
                "{label}_{view}_{kind:?}_az{}_t{t}.png",
                az_label.to_degrees().round()
            ));
            // DAY=<fraction of the day>: the world's sun light with its shadow map instead of
            // the neutral light (`TURN=<degrees>` turns the figure and the camera together, so
            // the sun falls from another side).
            let light = std::env::var("DAY")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .map(|day| sf_render::SceneLight::at_day_fraction(day).0);
            match render_live_offscreen_lit(
                &live,
                *camera,
                &transforms,
                &updates,
                None,
                light,
                w,
                h,
            )
            .unwrap()
            {
                Some(frame) => write_png(&path, &frame).unwrap(),
                None => println!("no adapter"),
            }
        }
    }
    println!("{label}: shot ({} times)", times.len());
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().expect("out dir"));
    std::fs::create_dir_all(&out).unwrap();
    let install = env_path("SPELLFORCE_INSTALL");
    let corpus = env_path("SPELLFORCE_CORPUS");
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let mut times: Vec<f32> = list("TIMES");
    if times.is_empty() {
        times.push(0.0);
    }

    if let Ok(sex) = std::env::var("HEADS") {
        let female = sex == "female";
        let from = list::<u16>("HEAD_FROM").first().copied().unwrap_or(1);
        let to = list::<u16>("HEAD_TO").first().copied().unwrap_or(32);
        for head in from..=to {
            let mut equipment = [0u16; 16];
            equipment[2] = 578;
            let avatar = Figure {
                owner: 1,
                unit_id: 0,
                equipment,
                ..Figure::default()
            };
            shoot(
                &art,
                &avatar,
                HeroLook { head, female },
                &times,
                &out,
                &format!("head{head:02}_{sex}"),
                clip_from_env(),
            );
        }
        return;
    }

    // UNITS=625,2598: unit-table units, dressed from their equipment rows.
    let units: Vec<u16> = list("UNITS");
    if !units.is_empty() {
        for unit_id in units {
            let figure = Figure {
                owner: 0,
                unit_id,
                ..Figure::default()
            };
            shoot(
                &art,
                &figure,
                HeroLook::default(),
                &times,
                &out,
                &format!("unit{unit_id}"),
                clip_from_env(),
            );
        }
        return;
    }

    let map_path = std::env::var_os("MAP")
        .map(PathBuf::from)
        .unwrap_or_else(|| corpus.join("map/campaign/000_Greyfell.map"));
    let mut map_world = sf_render::world_from_map_file(&map_path).unwrap();
    let doc = sf_map::MapDocument::load(&map_path).unwrap();
    let catalog = sf_game::units::UnitCatalog::from_database(&db);
    map_world.populate_from_map(&doc, &catalog);
    for index in list::<u16>("FIGS") {
        let Some(figure) = map_world.figure(index) else {
            println!("figure {index}: not in the map");
            continue;
        };
        let figure = figure.clone();
        shoot(
            &art,
            &figure,
            HeroLook::default(),
            &times,
            &out,
            &format!("fig{index}_u{}", figure.unit_id),
            if std::env::var_os("PLAIN").is_none() && sf_game::job::is_idle_class(figure.job.id.0) {
                sf_render::idle_variant(index, 0)
            } else {
                ClipKind::Idle
            },
        );
    }
}

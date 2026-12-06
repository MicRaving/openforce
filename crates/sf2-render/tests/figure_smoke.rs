// SPDX-License-Identifier: GPL-3.0-or-later
//! The M2 figure smoke (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-FIGURE-SMOKE`): a guard and an
//! archer that `p301` places, posed at the first frame of their idle clip, stand on the M1a ground
//! at their map positions; the picture goes to `target/sf2-render/m2-figures-p301.png`. Numbers:
//! the feet meet the ground, the figures are man-sized and on screen, the GPU skinner draws what
//! the CPU rule poses, and the player colour changes the picture. Skips without
//! `SPELLFORCE2_INSTALL` or a graphics adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    dead_code
)]

#[path = "common/mod.rs"]
mod common;

use std::path::PathBuf;

use sf2_game::{Product, World};
use sf2_render::model::{FigureLibrary, FigureStage, Motion, Placement};
use sf2_render::team::Palette;
use sf2_render::{build_scene, MapArt, Sf2Basis};
use sf_render::{
    write_png, Camera, CameraSpec, GpuContext, GpuFrame, GpuRenderer, MeshUpdate, Scene, Vec3,
};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const RTS: u16 = 9006;
/// Realm Soldier and Realm Ranger of the base database, with the weapon class their sets ask.
const UNITS: [(u32, u32); 2] = [(81, 0), (75, 2)];

fn render(context: &GpuContext, scene: &Scene, updates: &[MeshUpdate]) -> GpuFrame {
    let format = wgpu_format();
    let mut renderer = GpuRenderer::new(context, scene, format).unwrap();
    renderer.set_clock(Some(0.0));
    renderer.set_weather_clock(0);
    for update in updates {
        renderer.apply_mesh_update(&context.queue, update);
    }
    renderer
        .render_offscreen(
            &context.device,
            &context.queue,
            scene,
            WIDTH,
            HEIGHT,
            format,
        )
        .unwrap()
}

fn wgpu_format() -> wgpu::TextureFormat {
    wgpu::TextureFormat::Rgba8UnormSrgb
}

fn differing(a: &GpuFrame, b: &GpuFrame, by: u32) -> usize {
    a.rgba8
        .chunks(4)
        .zip(b.rgba8.chunks(4))
        .filter(|(a, b)| (0..3).map(|i| u32::from(a[i].abs_diff(b[i]))).sum::<u32>() > by)
        .count()
}

#[test]
fn a_guard_and_an_archer_stand_on_the_p301_ground() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return;
    };
    let mount = common::mount(&install);
    let read = |path: &str| mount.read(path).ok();
    let key = common::map_keys(&mount)
        .into_iter()
        .find(|k| k.to_ascii_lowercase().replace('\\', "/").contains("/p301_"))
        .expect("the p301 map");
    let map = sf2_map::Map::parse(&mount.read(&key).unwrap()).unwrap();
    let art = MapArt::from_map(&map).unwrap();
    let world = World::load_bare(&map, Product::Gold).unwrap();
    let ground_scene = build_scene(&art, &world).unwrap();

    // The two map figures of those units that stand closest together.
    let placed = |id: u32| {
        world
            .entities()
            .iter()
            .filter(move |e| e.unit.is_some_and(|u| u.id == id && u.chunk() == Some(RTS)))
    };
    let (guard, archer) = placed(UNITS[0].0)
        .flat_map(|g| placed(UNITS[1].0).map(move |a| (g, a)))
        .min_by(|x, y| {
            let gap = |(g, a): &(&sf2_game::world::Entity, &sf2_game::world::Entity)| {
                (g.position[0] - a.position[0]).hypot(g.position[2] - a.position[2])
            };
            gap(x).total_cmp(&gap(y))
        })
        .expect("p301 places both");

    let units = common::units(&mount);
    let mut library = FigureLibrary::new(common::team_colours(&mount), Palette::Rts);
    let mut build = |colours: [u8; 2], skinned_on_the_gpu: bool| {
        let mut scene = ground_scene.clone();
        let mut stage = FigureStage::default();
        let mut updates = Vec::new();
        let mut drawn = Vec::new();
        for (((id, weapon), entity), colour) in UNITS.iter().zip([guard, archer]).zip(colours) {
            let unit = units
                .iter()
                .find(|u| u.chunk == RTS && u.parts.id == *id)
                .expect("the unit record");
            let look = library.look(&read, &unit.parts, &unit.figure).unwrap();
            let clip = look
                .idle_clip(&read, Some(*weapon))
                .unwrap()
                .expect("an idle clip");
            let binding = look.bind(&clip);
            // They face the camera, which stands toward `-z`.
            let heading = (0.0, -1.0);
            let idle = look.pose(
                Some(Motion {
                    clip: &clip,
                    binding: &binding,
                    t: 0.0,
                    looping: true,
                }),
                heading,
                1.0,
            );
            let [x, _, z] = entity.position;
            let y = world.height_at(x, z).expect("on the map");
            let first = if skinned_on_the_gpu {
                look.pose(None, heading, 1.0)
            } else {
                idle.clone()
            };
            let spawned = library
                .spawn(
                    &read,
                    &mut scene,
                    &mut stage,
                    &look,
                    Some(colour),
                    Placement {
                        position: [x, y, z],
                    },
                    first,
                )
                .unwrap();
            if skinned_on_the_gpu {
                updates.push(MeshUpdate::skinned(spawned.mesh, idle.clone()));
            }
            let vertices = idle.cpu_vertices();
            let bounds =
                vertices
                    .iter()
                    .fold(([f32::MAX; 3], [f32::MIN; 3]), |(mut lo, mut hi), v| {
                        for a in 0..3 {
                            lo[a] = lo[a].min(v.position[a]);
                            hi[a] = hi[a].max(v.position[a]);
                        }
                        (lo, hi)
                    });
            drawn.push((look, [x, y, z], entity.position[1], bounds, vertices.len()));
        }
        let centre = Sf2Basis::world_vec([
            (drawn[0].1[0] + drawn[1].1[0]) * 0.5,
            (drawn[0].1[1] + drawn[1].1[1]) * 0.5 + 1.1,
            (drawn[0].1[2] + drawn[1].1[2]) * 0.5,
        ]);
        let eye = centre + Vec3::new(0.0, 2.2, -9.0);
        scene.camera = CameraSpec::named(
            "figures",
            Camera::look_at(eye, centre, Vec3::Y).with_clip(0.2, 2000.0),
        );
        (scene, updates, drawn)
    };

    let (scene, updates, drawn) = build([0, 2], true);
    for (look, position, stored, (lo, hi), vertices) in &drawn {
        let ground = world.height_at(position[0], position[2]).unwrap();
        let feet = position[1] + lo[1];
        eprintln!(
            "{}: {vertices} vertices, {} parts at {position:?} (stored y {stored}), bounds {lo:?} \
             .. {hi:?}, feet {:.3} from the ground",
            look.key().body,
            look.part_count(),
            feet - ground
        );
        assert!(
            (feet - ground).abs() < 0.1,
            "feet {feet} on ground {ground}"
        );
        assert!((stored - ground).abs() < 0.5, "the map stands them there");
        assert!(
            (1.7..3.2).contains(&(hi[1] - lo[1])),
            "man-sized with a weapon"
        );
        assert!(hi[0] - lo[0] < 2.5 && hi[2] - lo[2] < 2.5);
        assert!(look.notes().is_empty(), "{:?}", look.notes());
    }
    // The map's scene is the ground and its water (`SF2-RENDER-SCENE`); each figure adds one node.
    let labels: Vec<&str> = ground_scene
        .nodes
        .iter()
        .map(|n| n.label.as_str())
        .collect();
    assert_eq!(labels, ["ground", "water"]);
    assert_eq!(scene.nodes.len(), ground_scene.nodes.len() + UNITS.len());

    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("skipped the picture: no graphics adapter");
        return;
    };
    let picture = render(&context, &scene, &updates);
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/sf2-render");
    write_png(&out.join("m2-figures-p301.png"), &picture).unwrap();

    let mut bare = ground_scene.clone();
    bare.camera = scene.camera.clone();
    let empty = render(&context, &bare, &[]);
    let covered = differing(&picture, &empty, 24);

    // The same pose posed on the CPU into the vertex buffers: the compute skinner draws it.
    let (cpu_scene, none, _) = build([0, 2], false);
    assert!(none.is_empty());
    let cpu = render(&context, &cpu_scene, &[]);
    let mismatch = differing(&picture, &cpu, 12);

    // The bind pose the meshes started with is not what was drawn.
    let unposed = render(&context, &scene, &[]);
    let moved = differing(&picture, &unposed, 24);

    let (other, other_updates, _) = build([2, 0], true);
    let recoloured = differing(&picture, &render(&context, &other, &other_updates), 24);
    eprintln!(
        "figure pixels {covered}, GPU vs CPU pose {mismatch}, posed vs bind {moved}, swapped \
         colours {recoloured}"
    );
    assert!(covered > 6000, "the figures are on screen: {covered}");
    assert!(mismatch < covered / 100, "the GPU pose differs: {mismatch}");
    assert!(moved > 500, "the pose update did nothing: {moved}");
    assert!(recoloured > 100, "the player colour shows: {recoloured}");
    assert!(
        recoloured < covered,
        "only painted texels change: {recoloured}"
    );
}

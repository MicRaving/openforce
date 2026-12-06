// SPDX-License-Identifier: GPL-3.0-or-later
//! OpenForce's trees over the retail data (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-TREE-*`):
//! every database tree model with a `.spt` builds (a stand-in only where it has no picture),
//! inside the triangle budget, the same way twice; and eight models, two a class, stand on the
//! `p301` ground in `target/sf2-render/m4-trees-8.png` with their bark and cut-out leaves.
//! Without `SPELLFORCE2_INSTALL` it reports that it skipped; the pictures also need a graphics
//! adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    dead_code
)]

#[path = "common/mod.rs"]
mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use sf2_assets::treeatlas::{Names, TreeFiles};
use sf2_assets::Spt;
use sf2_data::tables::{ObjectRecord, ResourceRecord};
use sf2_data::Database;
use sf2_game::{Product, World};
use sf2_render::model::{FigureLibrary, FigureStage, Motion, Placement as Stand};
use sf2_render::placed::{transform, PlacedClass, Placement};
use sf2_render::team::Palette;
use sf2_render::tree::{TreeClass, TreeLibrary, TreeLook, TreeModel, FULL_TRIANGLE_BUDGET};
use sf2_render::{build_scene, MapArt, Sf2Basis, CELL_SIZE};
use sf_render::{
    write_png, Camera, CameraSpec, GpuContext, GpuFrame, GpuRenderer, MeshUpdate, Node, NodeKind,
    Scene, TextureData, TexturePixels, Vec3,
};

/// Every tree model path the databases name (`SF2-ASSETS-TREEART`).
fn tree_models(mount: &sf2_pak::Mount) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut take = |path: &str| {
        let path = path.to_ascii_lowercase().replace('\\', "/");
        if path.contains("/gfx/plants/") || path.contains("/objects/trees") {
            out.insert(path);
        }
    };
    for layer in ["base", "addon1", "addon2"] {
        let Ok(bytes) = mount.read(&format!("{layer}/data/gamedata.cff")) else {
            continue;
        };
        let Ok(db) = Database::from_bytes(&bytes) else {
            continue;
        };
        for record in db.records(9014).into_iter().flatten() {
            if let Some(object) = ObjectRecord::of(record) {
                object.model_paths().into_iter().for_each(&mut take);
            }
        }
        for record in db.records(9015).into_iter().flatten() {
            if let Some(resource) = ResourceRecord::of(record) {
                resource.model_paths().into_iter().for_each(&mut take);
            }
        }
    }
    out
}

/// FNV-1a over a mesh's vertices and indices.
fn hash(model: &TreeModel) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    let mut eat = |word: u32| {
        for byte in word.to_le_bytes() {
            h = (h ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
        }
    };
    for v in &model.mesh.vertices {
        for x in v.position.iter().chain(&v.normal).chain(&v.uv) {
            eat(x.to_bits());
        }
    }
    model.mesh.indices.iter().for_each(|i| eat(*i));
    h
}

fn sound(look: &TreeLook) {
    for model in [&look.full, &look.far] {
        let count = model.mesh.vertices.len() as u32;
        assert!(count > 0, "{}", look.model);
        assert!(
            model.mesh.indices.iter().all(|i| *i < count),
            "{}",
            look.model
        );
        assert!(
            model.mesh.vertices.iter().all(|v| v
                .position
                .iter()
                .chain(&v.normal)
                .chain(&v.uv)
                .all(|x| x.is_finite())),
            "{}: a vertex is not finite",
            look.model
        );
    }
    assert!(
        look.full.triangles() <= FULL_TRIANGLE_BUDGET,
        "{}: {} triangles",
        look.model,
        look.full.triangles()
    );
    assert!(look.far.triangles() <= 24, "{}: far", look.model);
}

#[test]
fn every_tree_model_builds_the_same_way_twice() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return;
    };
    let mount = common::mount(&install);
    let read = |path: &str| mount.read(path).ok();
    let names = Names::new(mount.keys());
    let models = tree_models(&mount);
    let mut library = TreeLibrary::default();
    let mut second = TreeLibrary::default();
    let (mut with_art, mut no_spt, mut billboards) = (0usize, 0usize, 0usize);
    let mut triangles: BTreeMap<TreeClass, Vec<usize>> = BTreeMap::new();
    let mut stand_ins = Vec::new();
    for model in &models {
        let Some(look) = library.look(&read, &names, model).unwrap() else {
            no_spt += 1;
            continue;
        };
        sound(&look);
        let again = second.look(&read, &names, model).unwrap().unwrap();
        assert_eq!(hash(&look.full), hash(&again.full), "{model}");
        assert_eq!(hash(&look.far), hash(&again.far), "{model}");
        assert!(Arc::ptr_eq(
            &look,
            &library.look(&read, &names, model).unwrap().unwrap()
        ));
        billboards += usize::from(look.far_is_billboard);
        let mut files = TreeFiles::resolve(model, &names);
        let spt = Spt::read(&read(files.spt.as_deref().unwrap()).unwrap()).unwrap();
        files.attach(&spt, &names);
        if files.has_bark() && files.has_foliage() {
            with_art += 1;
            assert!(!look.stand_in, "{model} has art and is a stand-in");
            assert!(!look.full.textures.is_empty(), "{model}");
        }
        if look.stand_in {
            assert!(files.is_empty(), "{model} stands in though art resolves");
            stand_ins.push(model.clone());
        } else {
            triangles
                .entry(look.class)
                .or_default()
                .push(look.full.triangles());
        }
    }
    let counts = library.counts().clone();
    eprintln!(
        "{} tree models, {no_spt} without a .spt; built {} + {} stand-ins; {with_art} with trunk \
         and foliage art by SF2-ASSETS-TREEART; with bark {}, with foliage {}; far billboards \
         {billboards}; pictures that do not decode {}",
        models.len(),
        counts.built,
        counts.stand_ins,
        counts.with_bark,
        counts.with_foliage,
        counts.bad_pictures
    );
    for (class, list) in &mut triangles {
        list.sort_unstable();
        eprintln!(
            "  {:10} n={:3} triangles min {} median {} max {}",
            class.name(),
            list.len(),
            list[0],
            list[list.len() / 2],
            list[list.len() - 1]
        );
    }
    for model in &stand_ins {
        eprintln!("  stand-in: {model}");
    }
    assert_eq!(models.len(), 453);
    assert_eq!(no_spt, 23);
    assert_eq!(with_art, 356);
    assert_eq!(counts.built + counts.stand_ins, 430);
    assert!(counts.stand_ins <= 14, "{}", counts.stand_ins);
    assert_eq!(counts.bad_pictures, 0);
}

const WIDTH: u32 = 1600;
const HEIGHT: u32 = 900;

/// The eight models of the picture, two a class: back row, then front row.
const EIGHT: [&str; 8] = [
    "base/gfx/plants/broadleaves/englishoak/englishoak_01",
    "base/gfx/plants/broadleaves/weepingwillow/weepingwillow_01",
    "base/gfx/plants/conifers/douglasfir/douglasfir_rt_07",
    "base/gfx/plants/conifers/scotchpine/scotchpine_01",
    "base/gfx/plants/bush/americanboxwood/americanboxwood_07",
    "base/gfx/plants/bush/azalea/azalea_03",
    "base/gfx/plants/grass/saguracactus/saguarocactus_rt_01",
    "base/gfx/plants/grass/saguracactus/saguarocactus_rt_04",
];

/// The other families, for the second picture.
const MORE: [&str; 8] = [
    "addon1/gfx/objects/trees/palmes/date palm/datepalm01",
    "addon1/gfx/objects/trees/palmes/coconut palm/coconutpalm01",
    "base/gfx/plants/broadleaves/reddelicious/reddelicious_01",
    "addon1/gfx/objects/trees/root/rootmoss01",
    "base/gfx/plants/grass/cinnamonfern/cinnamonfern_rt_01",
    "base/gfx/plants/grass/red _yucca/red_yucca_01",
    "base/gfx/plants/grass/pricklypearcactus/pricklypearcactus_rt_02",
    "addon1/gfx/objects/trees/liveoakmoss/green style/liveoakmoss05",
];

/// A flat, dry, grassy spot of the map near one of its placed soldiers (whose ground is known to
/// be walkable) that holds the arrangement: no water surface over it, the colour map greener than
/// blue, and as level as can be found.
fn clearing(art: &MapArt, world: &World, ground: &Scene) -> (f32, f32) {
    let (w, d) = (art.ground.width(), art.ground.depth());
    let water: Vec<[f32; 3]> = ground
        .nodes
        .iter()
        .filter(|n| n.label == "water")
        .flat_map(|n| {
            ground
                .mesh(n.mesh)
                .unwrap()
                .vertices
                .iter()
                .map(|v| v.position)
        })
        .collect();
    let mut best = (f32::MAX, (0.0, 0.0));
    for entity in world.entities().iter().filter(|e| e.unit.is_some()) {
        for (ox, oz) in [
            (-24.0f32, -3.0f32),
            (-48.0, -15.0),
            (0.0, -15.0),
            (-24.0, -30.0),
        ] {
            let corner = (entity.position[0] + ox, entity.position[2] + oz);
            let (cx, cz) = ((corner.0 / CELL_SIZE) as i32, (corner.1 / CELL_SIZE) as i32);
            if cx < 20 || cz < 30 || cx + 60 >= i32::from(w) || cz + 60 >= i32::from(d) {
                continue;
            }
            let (mut low, mut high, mut green, mut n) = (f32::MAX, f32::MIN, 0.0f32, 0.0f32);
            for y in (cz - 4..cz + 26).step_by(2) {
                for x in (cx - 2..cx + 36).step_by(2) {
                    let (x, y) = (x as u16, y as u16);
                    let h = art.ground.sample(x, y).unwrap();
                    low = low.min(h);
                    high = high.max(h);
                    let [r, g, b, _] = art.colour.rgba(u32::from(x), u32::from(d - 1 - y)).unwrap();
                    green += f32::from(g) - 0.5 * (f32::from(r) + f32::from(b));
                    n += 1.0;
                }
            }
            let score = (high - low) - 0.2 * (green / n);
            let flooded = || {
                water.iter().any(|p| {
                    (corner.0 - 6.0..corner.0 + 54.0).contains(&p[0])
                        && (corner.1 - 8.0..corner.1 + 40.0).contains(&p[2])
                        && p[1] > low - 0.2
                })
            };
            if score < best.0 && !flooded() {
                best = (score, corner);
            }
        }
    }
    assert!(best.0 < f32::MAX, "no clearing");
    best.1
}

/// Where model `i` of eight stands from the clearing's corner: the tall ones behind.
fn spot(i: usize) -> (f32, f32) {
    let column = (i % 4) as f32;
    if i < 4 {
        (6.0 + column * 12.0, 24.0)
    } else {
        (8.0 + column * 11.0, 8.0)
    }
}

/// Put eight models on the ground and aim the camera at them.
fn stand(ground: &Scene, world: &World, corner: (f32, f32), models: &[TreeModel]) -> Scene {
    let mut scene = ground.clone();
    for (i, model) in models.iter().enumerate() {
        let (dx, dz) = spot(i);
        let (x, z) = (corner.0 + dx, corner.1 + dz);
        let y = world.height_at(x, z).expect("on the map");
        let mesh = model.add_to(&mut scene);
        scene.push_node(Node {
            mesh,
            transform: transform(&Placement {
                class: PlacedClass::Object,
                kind: 0,
                rts: false,
                position: [x, y, z],
                rotation: [0.0, i as f32 * 1.7, 0.0],
                scale: 1.0,
                offset: Some(0.0),
            }),
            kind: NodeKind::Object,
            label: format!("tree {i}"),
            skinned: false,
        });
    }
    let (x, z) = (corner.0 + 24.0, corner.1 + 15.0);
    let centre = Sf2Basis::world_vec([x, world.height_at(x, z).unwrap() + 4.0, z]);
    let eye = centre + Vec3::new(0.0, 17.0, -34.0);
    scene.camera = CameraSpec::named(
        "trees",
        Camera::look_at(eye, centre, Vec3::Y).with_clip(0.5, 3000.0),
    );
    scene
}

fn render(scene: &Scene, updates: &[MeshUpdate]) -> Option<GpuFrame> {
    let context = GpuContext::create().unwrap()?;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(&context, scene, format).unwrap();
    renderer.set_clock(Some(0.0));
    renderer.set_weather_clock(0);
    for update in updates {
        renderer.apply_mesh_update(&context.queue, update);
    }
    Some(
        renderer
            .render_offscreen(
                &context.device,
                &context.queue,
                scene,
                WIDTH,
                HEIGHT,
                format,
            )
            .unwrap(),
    )
}

/// Pixels that differ between two frames.
fn differing(a: &GpuFrame, b: &GpuFrame) -> Vec<usize> {
    a.rgba8
        .chunks(4)
        .zip(b.rgba8.chunks(4))
        .enumerate()
        .filter(|(_, (a, b))| (0..3).map(|i| u32::from(a[i].abs_diff(b[i]))).sum::<u32>() > 18)
        .map(|(i, _)| i)
        .collect()
}

fn luma(frame: &GpuFrame, pixel: usize) -> f64 {
    let p = &frame.rgba8[pixel * 4..pixel * 4 + 3];
    0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])
}

/// How much neighbouring pixels of a set differ in brightness: texture detail.
fn grain(frame: &GpuFrame, pixels: &[usize]) -> f64 {
    let set: BTreeSet<usize> = pixels.iter().copied().collect();
    let (mut sum, mut n) = (0.0, 0usize);
    for &p in pixels {
        if set.contains(&(p + WIDTH as usize)) {
            sum += (luma(frame, p) - luma(frame, p + WIDTH as usize)).abs();
            n += 1;
        }
    }
    sum / n.max(1) as f64
}

/// A model with only the sub-meshes drawn with a textured (or flat) material of the given side.
fn part(model: &TreeModel, wood: bool) -> TreeModel {
    let mut out = model.clone();
    let keep = if wood { 0 } else { 1 };
    out.mesh.submeshes = model
        .mesh
        .submeshes
        .iter()
        .copied()
        .filter(|s| s.material == keep)
        .collect();
    out.mesh.indices = Vec::new();
    for s in &mut out.mesh.submeshes {
        let range = s.first_index..s.first_index + s.index_count;
        s.first_index = out.mesh.indices.len();
        out.mesh
            .indices
            .extend_from_slice(&model.mesh.indices[range]);
    }
    out
}

fn alphas(texture: &TextureData) -> (usize, usize, usize) {
    let TexturePixels::Rgba8(pixels) = &texture.pixels else {
        panic!("{}: tree pictures are decoded", texture.name);
    };
    pixels
        .chunks(4)
        .fold((0, 0, 0), |(holes, solid, between), p| match p[3] {
            0 => (holes + 1, solid, between),
            255 => (holes, solid + 1, between),
            _ => (holes, solid, between + 1),
        })
}

#[test]
fn eight_trees_stand_on_the_p301_ground_with_bark_and_leaves() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return;
    };
    let mount = common::mount(&install);
    let read = |path: &str| mount.read(path).ok();
    let names = Names::new(mount.keys());
    let key = common::map_keys(&mount)
        .into_iter()
        .find(|k| k.to_ascii_lowercase().replace('\\', "/").contains("/p301_"))
        .expect("the p301 map");
    let map = sf2_map::Map::parse(&mount.read(&key).unwrap()).unwrap();
    let art = MapArt::from_map(&map).unwrap();
    let world = World::load_bare(&map, Product::Gold).unwrap();
    let ground = build_scene(&art, &world).unwrap();
    let corner = clearing(&art, &world, &ground);

    let mut library = TreeLibrary::default();
    let mut looks = |list: &[&str]| -> Vec<Arc<TreeLook>> {
        list.iter()
            .map(|model| {
                let look = library
                    .look(&read, &names, model)
                    .unwrap()
                    .unwrap_or_else(|| panic!("{model}: no .spt"));
                sound(&look);
                eprintln!(
                    "{model}: {} height {:.1}, {} triangles, far {} ({}), {} pictures",
                    look.class.name(),
                    look.height,
                    look.full.triangles(),
                    look.far.triangles(),
                    if look.far_is_billboard {
                        "billboard"
                    } else {
                        "cross"
                    },
                    look.full.textures.len()
                );
                look
            })
            .collect()
    };
    let eight = looks(&EIGHT);
    let more = looks(&MORE);
    let wanted = [
        TreeClass::Broadleaf,
        TreeClass::Conifer,
        TreeClass::Bush,
        TreeClass::Cactus,
    ];
    for (i, look) in eight.iter().enumerate() {
        assert_eq!(look.class, wanted[i / 2], "{}", look.model);
        assert!(!look.stand_in, "{}", look.model);
        // Bark is drawn solid; foliage is a cut-out with no half-drawn texel.
        let picture = |side: usize| {
            look.full.materials[side]
                .texture
                .map(|t| &look.full.textures[t])
        };
        if let Some(bark) = picture(0) {
            let (holes, _, between) = alphas(bark);
            assert_eq!(holes + between, 0, "{}", bark.name);
        }
        if look.class != TreeClass::Cactus {
            let leaves = picture(1).unwrap_or_else(|| panic!("{}: no leaf picture", look.model));
            let (holes, solid, between) = alphas(leaves);
            assert_eq!(between, 0, "{}", leaves.name);
            assert!(
                holes > solid / 4 && solid > 1000,
                "{}: {holes}/{solid}",
                leaves.name
            );
        } else {
            assert!(picture(0).is_some(), "{}: the cactus skin", look.model);
        }
    }
    // Both broadleaves and both conifers show bark.
    for look in &eight[..4] {
        assert_eq!(look.full.textures.len(), 2, "{}", look.model);
    }

    let full = |looks: &[Arc<TreeLook>]| -> Vec<TreeModel> {
        looks.iter().map(|l| l.full.clone()).collect()
    };
    let mut scene = stand(&ground, &world, corner, &full(&eight));

    // A Realm Soldier for scale, in front of the front row.
    let units = common::units(&mount);
    let unit = units
        .iter()
        .find(|u| u.chunk == 9006 && u.parts.id == 81)
        .expect("the guard");
    let mut figures = FigureLibrary::new(common::team_colours(&mount), Palette::Rts);
    let look = figures.look(&read, &unit.parts, &unit.figure).unwrap();
    let clip = look.idle_clip(&read, Some(0)).unwrap().expect("idle");
    let binding = look.bind(&clip);
    let pose = look.pose(
        Some(Motion {
            clip: &clip,
            binding: &binding,
            t: 0.0,
            looping: true,
        }),
        (0.0, -1.0),
        1.0,
    );
    let (x, z) = (corner.0 + 25.0, corner.1 + 3.0);
    let y = world.height_at(x, z).unwrap();
    let mut figure_stage = FigureStage::default();
    let spawned = figures
        .spawn(
            &read,
            &mut scene,
            &mut figure_stage,
            &look,
            Some(0),
            Stand {
                position: [x, y, z],
            },
            pose.clone(),
        )
        .unwrap();
    let updates = [MeshUpdate::skinned(spawned.mesh, pose)];

    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/sf2-render");
    let Some(picture) = render(&scene, &updates) else {
        eprintln!("skipped the pictures: no graphics adapter");
        return;
    };
    write_png(&out.join("m4-trees-8.png"), &picture).unwrap();
    let mut bare = ground.clone();
    bare.camera = scene.camera.clone();
    let empty = render(&bare, &[]).unwrap();

    // The other families and the far models, for a person to look at.
    for (name, models) in [
        ("m4-trees-more.png", full(&more)),
        (
            "m4-trees-far.png",
            eight.iter().map(|l| l.far.clone()).collect(),
        ),
    ] {
        let scene = stand(&ground, &world, corner, &models);
        let frame = render(&scene, &[]).unwrap();
        assert!(differing(&frame, &empty).len() > 5000, "{name}");
        write_png(&out.join(name), &frame).unwrap();
    }

    // Leaves: the cut-out covers clearly less than the same cards drawn solid.
    let leaves: Vec<TreeModel> = eight[..6].iter().map(|l| part(&l.full, false)).collect();
    let solid: Vec<TreeModel> = leaves
        .iter()
        .map(|model| {
            let mut model = model.clone();
            for t in &mut model.textures {
                if let TexturePixels::Rgba8(p) = &t.pixels {
                    let mut p = p.as_ref().clone();
                    p.chunks_mut(4).for_each(|p| p[3] = 255);
                    t.pixels = TexturePixels::rgba(p);
                    t.verdicts = None;
                }
            }
            model
        })
        .collect();
    let cut = render(&stand(&ground, &world, corner, &leaves), &[]).unwrap();
    let whole = render(&stand(&ground, &world, corner, &solid), &[]).unwrap();
    let (cut_cover, whole_cover) = (
        differing(&cut, &empty).len(),
        differing(&whole, &empty).len(),
    );

    // Trunks, close up on the oak's foot: the bark picture gives the wood a grain that a flat
    // colour under the same light does not have.
    let trunks: Vec<TreeModel> = eight.iter().map(|l| part(&l.full, true)).collect();
    let flat: Vec<TreeModel> = trunks
        .iter()
        .map(|model| {
            let mut model = model.clone();
            for m in &mut model.materials {
                m.texture = None;
                m.base_color = [0.3, 0.22, 0.15, 1.0];
            }
            model.textures.clear();
            model
        })
        .collect();
    let close = |models: &[TreeModel]| {
        let mut scene = stand(&ground, &world, corner, models);
        let (dx, dz) = spot(0);
        let (x, z) = (corner.0 + dx, corner.1 + dz);
        let foot = Vec3::new(x, world.height_at(x, z).unwrap() + 1.8, z);
        scene.camera = CameraSpec::named(
            "bark",
            Camera::look_at(foot + Vec3::new(0.0, 0.6, -3.4), foot, Vec3::Y).with_clip(0.1, 3000.0),
        );
        scene
    };
    let barked = render(&close(&trunks), &[]).unwrap();
    let plain = render(&close(&flat), &[]).unwrap();
    write_png(
        &out.join("m4-trees-bark.png"),
        &render(&close(&full(&eight)), &[]).unwrap(),
    )
    .unwrap();
    let changed = differing(&barked, &plain);
    let (rough, smooth) = (grain(&barked, &changed), grain(&plain, &changed));
    eprintln!(
        "{key}: clearing {corner:?}; tree pixels {}; leaf cover cut-out {cut_cover} vs solid \
         cards {whole_cover}; close-up pixels changed by the bark {}, grain {rough:.2} vs flat \
         {smooth:.2}",
        differing(&picture, &empty).len(),
        changed.len()
    );
    assert!(differing(&picture, &empty).len() > 40_000);
    assert!(cut_cover > 20_000);
    assert!(
        (cut_cover as f64) < 0.85 * whole_cover as f64,
        "the leaf cards are not cut out: {cut_cover} vs {whole_cover}"
    );
    assert!(
        changed.len() > 20_000,
        "the bark picture does not show: {}",
        changed.len()
    );
    assert!(rough > smooth * 1.5, "no grain: {rough} vs {smooth}");
}

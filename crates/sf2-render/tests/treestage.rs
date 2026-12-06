// SPDX-License-Identifier: GPL-3.0-or-later
//! The map's trees on the stage (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-TREE-STAGE`): every object
//! and resource record whose row names a slot-13 plant is drawn as an instance of its model's look,
//! grouped per model and 16x16-cell block, with the far card beyond `TREE_NEAR` and nothing beyond
//! `TREE_FAR`.
//!
//! The census walks the 112 Gold maps (57,715 tree objects and 53,007 tree resources); the pictures
//! `target/sf2-render/m4-trees-p301.png` and `m4-trees-p304.png` frame a wood on the new campaign
//! and on the map with the most trees, and the numbers beside them count the nodes, the draw runs
//! and the triangles. Without `SPELLFORCE2_INSTALL` the tests report that they skipped; the
//! pictures also need a graphics adapter.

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
use std::rc::Rc;

use sf2_assets::treeatlas::Names;
use sf2_data::LayerStack;
use sf2_game::{Product, World};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};
use sf2_render::placed::{placements, tree_model, PlacedClass};
use sf2_render::stage::{MapStage, StageConfig, TreeLod, TREE_BLOCK_CELLS, TREE_FAR, TREE_NEAR};
use sf2_render::{MapArt, Sf2Basis};
use sf2_save::campaign::{file_key, CampaignGame, Files};
use sf_render::{
    write_png, Camera, CameraSpec, GpuContext, GpuFrame, GpuRenderer, Mat4, MeshUpdate, Scene, Vec3,
};

const SEED: u64 = 0x5F32_0012;
const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

struct Gold {
    mount: Rc<ProductMount>,
    stack: Rc<LayerStack>,
    keys: Vec<String>,
}

impl Gold {
    fn open() -> Option<Gold> {
        let Some(root) = common::install() else {
            eprintln!("skipped: set SPELLFORCE2_INSTALL");
            return None;
        };
        let mount = Installs::with_roots(Some(root), None, None)
            .open_campaign(Campaign::ShadowWars)
            .expect("the Gold install mounts");
        let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
        let keys = mount
            .mount()
            .keys()
            .into_iter()
            .map(str::to_owned)
            .collect();
        Some(Gold {
            mount: Rc::new(mount),
            stack: Rc::new(stack),
            keys,
        })
    }

    fn files(&self) -> Files {
        let mount = Rc::clone(&self.mount);
        Rc::new(move |key: &str| mount.read(key).ok())
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.mount.read(&file_key(path)).ok()
    }

    fn names(&self) -> Names {
        Names::new(self.keys.iter().map(String::as_str))
    }

    fn config(&self) -> StageConfig {
        StageConfig {
            tree_files: Some(self.names()),
            ..StageConfig::default()
        }
    }

    /// The key of the one map whose name contains `name`.
    fn map_key(&self, name: &str) -> String {
        self.keys
            .iter()
            .filter(|k| k.to_ascii_lowercase().ends_with(".map"))
            .find(|k| k.to_ascii_lowercase().replace('\\', "/").contains(name))
            .unwrap_or_else(|| panic!("no map {name}"))
            .clone()
    }
}

fn render(
    context: &GpuContext,
    scene: &Scene,
    transforms: &[Mat4],
    updates: &[MeshUpdate],
) -> GpuFrame {
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(context, scene, format).unwrap();
    renderer.set_clock(Some(0.0));
    renderer.set_weather_clock(0);
    renderer.set_node_transforms(transforms);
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

fn differing(a: &GpuFrame, b: &GpuFrame) -> usize {
    a.rgba8
        .chunks(4)
        .zip(b.rgba8.chunks(4))
        .filter(|(a, b)| (0..3).map(|i| u32::from(a[i].abs_diff(b[i]))).sum::<u32>() > 24)
        .count()
}

/// The trees of a stage: (bands, nodes, draw runs of the tree meshes, triangles now).
#[derive(Debug, Default, PartialEq, Eq)]
struct Census {
    near: usize,
    far: usize,
    off: usize,
    instances: usize,
    groups: usize,
    nodes: usize,
    near_triangles: u64,
    far_triangles: u64,
    meshes: BTreeSet<String>,
    draw_runs: usize,
}

fn census(stage: &MapStage) -> Census {
    let mut out = Census::default();
    let scene = stage.scene();
    let mut meshes = BTreeSet::new();
    for (model, instances, lod, _, nodes) in stage.tree_groups() {
        out.groups += 1;
        out.instances += instances;
        out.nodes += nodes.len();
        match lod {
            TreeLod::Near => out.near += instances,
            TreeLod::Far => out.far += instances,
            TreeLod::Off => out.off += instances,
        }
        // The visible node of each tree: its full crown in the near band, its card in the far one.
        let shown = |i: usize| match lod {
            TreeLod::Near => Some(nodes.start + 2 * i),
            TreeLod::Far => Some(nodes.start + 2 * i + 1),
            TreeLod::Off => None,
        };
        for i in 0..instances {
            let Some(node) = shown(i) else { break };
            let mesh = scene.nodes[node].mesh;
            meshes.insert(mesh);
            let triangles = scene.mesh(mesh).map_or(0, |m| m.triangle_count()) as u64;
            match lod {
                TreeLod::Near => out.near_triangles += triangles,
                _ => out.far_triangles += triangles,
            }
        }
        out.meshes.insert(model.to_string());
    }
    // The renderer batches the nodes of one mesh into one run per sub-mesh.
    out.draw_runs = meshes
        .iter()
        .filter_map(|mesh| scene.mesh(*mesh))
        .map(|mesh| mesh.submeshes.len())
        .sum();
    out
}

/// The camera of the picture: above and behind the middle of the densest wood, so the near crowns
/// and the far cards both show.
fn wood_camera(stage: &MapStage) -> CameraSpec {
    let centre = stage
        .tree_groups()
        .max_by_key(|(_, instances, _, _, _)| *instances)
        .map(|(_, _, _, centre, _)| centre)
        .expect("a wood");
    let middle = Vec3::new(centre[0], centre[1] + 5.0, centre[2]);
    let eye = middle + Vec3::new(30.0, 45.0, -55.0);
    CameraSpec::named(
        "trees",
        Camera::look_at(eye, middle, Vec3::Y).with_clip(0.5, 3000.0),
    )
}

/// Hide every tree node of a stage's transform list, so a frame can be compared with the trees.
fn without_trees(stage: &MapStage, transforms: &[Mat4]) -> Vec<Mat4> {
    let mut hidden = transforms.to_vec();
    for (_, _, _, _, nodes) in stage.tree_groups() {
        for node in nodes {
            if let Some(at) = hidden.get_mut(node) {
                *at = sf_render::hidden_transform();
            }
        }
    }
    hidden
}

/// FNV-1a over a stage's tree node labels and transforms.
fn tree_hash(stage: &MapStage) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    let mut eat = |word: u32| {
        for byte in word.to_le_bytes() {
            h = (h ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
        }
    };
    let scene = stage.scene();
    for (model, instances, lod, _, nodes) in stage.tree_groups() {
        for byte in model.bytes().chain([lod as u8]) {
            eat(u32::from(byte));
        }
        eat(instances as u32);
        for node in nodes {
            for row in scene.nodes[node].transform.0 {
                for value in row {
                    eat(value.to_bits());
                }
            }
        }
    }
    h
}

#[test]
fn every_tree_record_of_the_gold_maps_names_a_model() {
    let Some(gold) = Gold::open() else { return };
    let read = |path: &str| gold.read(path);
    let names = gold.names();
    let mut library = sf2_render::tree::TreeLibrary::default();
    let mut records = [0usize; 3];
    let mut models: BTreeMap<String, usize> = BTreeMap::new();
    let mut no_spt = BTreeSet::new();
    let mut per_map: BTreeMap<String, usize> = BTreeMap::new();
    let map_keys: Vec<String> = gold
        .keys
        .iter()
        .filter(|k| k.to_ascii_lowercase().ends_with(".map"))
        .cloned()
        .collect();
    assert_eq!(map_keys.len(), 112, "the Gold maps");
    for key in &map_keys {
        let map = sf2_map::Map::parse(&gold.mount.read(key).unwrap()).unwrap();
        let placed = placements(&map).unwrap_or_else(|e| panic!("{key}: {e}"));
        let mut here = 0;
        for record in &placed {
            let Some(path) = tree_model(&gold.stack, record) else {
                continue;
            };
            let class = match record.class {
                PlacedClass::Object => 0,
                PlacedClass::Resource => 1,
                PlacedClass::Building => 2,
            };
            records[class] += 1;
            here += 1;
            *models.entry(path).or_default() += 1;
        }
        let name = key
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(key)
            .trim_end_matches(".map")
            .to_ascii_lowercase();
        per_map.insert(name, here);
    }
    for model in models.keys() {
        match library.look(&read, &names, model).unwrap() {
            Some(_) => {}
            None => {
                no_spt.insert(model.clone());
            }
        }
    }
    let counts = library.counts().clone();
    let stand_ins: Vec<&String> = models
        .keys()
        .filter(|m| {
            library
                .look(&read, &names, m)
                .unwrap()
                .is_some_and(|look| look.stand_in)
        })
        .collect();
    eprintln!(
        "{} tree objects + {} tree resources = {} tree records over {} maps; {} distinct \
         models, {} built ({} stand-ins), {} WITHOUT the name a .spt answers to, {} without any \
         picture",
        records[0],
        records[1],
        records.iter().sum::<usize>(),
        map_keys.len(),
        models.len(),
        counts.built,
        counts.stand_ins,
        no_spt.len(),
        stand_ins.len()
    );
    for model in &no_spt {
        let trees = models.get(model).copied().unwrap_or(0);
        eprintln!("  no .spt: {model} ({trees} trees)");
    }
    for model in &stand_ins {
        eprintln!(
            "  no picture: {model} ({} trees)",
            models.get(model.as_str()).copied().unwrap_or(0)
        );
    }
    let mut ranked: Vec<(&String, &usize)> = per_map.iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(a.1));
    let busiest: Vec<String> = ranked
        .iter()
        .take(5)
        .map(|(name, trees)| format!("{name} {trees}"))
        .collect();
    eprintln!("the five busiest maps: {}", busiest.join(", "));
    assert_eq!(
        per_map.get("p304_golden_fields").copied(),
        Some(3_500),
        "p304, the map the brief names"
    );
    assert_eq!(records[0], 57_715, "tree objects");
    assert_eq!(records[1], 53_007, "tree resources");
    assert_eq!(records[2], 0, "no building is a tree");
    // The models every map's records name all build; a model without a `.spt` is listed above.
    assert_eq!(counts.bad_pictures, 0);
    assert!(
        no_spt.is_empty(),
        "{} models of the maps name no .spt",
        no_spt.len()
    );
}

/// One campaign on `p301`, with its stage and the trees on it.
struct Play {
    campaign: CampaignGame,
    stage: MapStage,
    counts: sf2_render::stage::StageCounts,
    /// The bands before a caller sets its view: the stand-in eye above the party.
    live: Census,
    census: Census,
    hash: u64,
}

fn p301(gold: &Gold) -> Play {
    let campaign = CampaignGame::start(
        Campaign::ShadowWars,
        Rc::clone(&gold.stack),
        gold.files(),
        SEED,
        None,
    )
    .expect("a new campaign");
    let map = sf2_map::Map::parse(&gold.read(campaign.map()).expect("the map")).unwrap();
    let art = MapArt::from_map(&map).unwrap();
    let read = |path: &str| gold.read(path);
    let mut stage = MapStage::load(
        &map,
        &art,
        campaign.game().world(),
        &gold.stack,
        &read,
        gold.config(),
    )
    .expect("the stage loads");
    let records = placements(&map)
        .unwrap()
        .iter()
        .filter(|record| tree_model(&gold.stack, record).is_some())
        .count();
    assert_eq!(
        stage.trees().records,
        records,
        "every tree record is a tree"
    );
    assert_eq!(
        stage.trees().placed,
        records,
        "and every one is on the stage"
    );
    let counts = stage.counts();
    let live = census(&stage);
    stage.set_view(stage.scene().camera.eye);
    let census = census(&stage);
    let hash = tree_hash(&stage);
    Play {
        campaign,
        stage,
        counts,
        live,
        census,
        hash,
    }
}

#[test]
fn the_p301_trees_stand_on_the_new_campaign() {
    let Some(gold) = Gold::open() else { return };
    let first = p301(&gold);
    let second = p301(&gold);
    eprintln!(
        "p301: {} trees in {} groups, {} model(s); nodes {}, near/far/off {}/{}/{}, draw runs {}, \
         triangles near {} far {}; placed things {:?}; stage counts {:?}; skipped {:?}; stand-ins \
         {}",
        first.census.instances,
        first.census.groups,
        first.census.meshes.len(),
        first.census.nodes,
        first.census.near,
        first.census.far,
        first.census.off,
        first.census.draw_runs,
        first.census.near_triangles,
        first.census.far_triangles,
        first.stage.placed(),
        first.counts,
        first.stage.trees().skipped,
        first.stage.trees().stand_ins,
    );
    assert_eq!(first.hash, second.hash, "two runs place the same trees");
    assert_eq!(first.census, second.census);
    assert_eq!(first.live, second.live);
    assert_eq!(first.counts, second.counts);
    let trees = first.stage.trees();
    // Without a view the stage measures from the stand-in above the party: the nearest crowns.
    eprintln!("p301 without a view: {:?}", first.live);
    assert!(first.live.near > 0, "{:?}", first.live);
    assert!(first.live.far > 0, "{:?}", first.live);
    assert!(first.census.instances > 500, "{:?}", first.census);
    assert_eq!(trees.placed, first.census.instances);
    assert_eq!(first.census.instances, trees.placed);
    assert_eq!(first.counts.trees_drawn, trees.placed);
    assert!(
        first.counts.things_drawn > trees.placed,
        "{:?}",
        first.counts
    );
    assert!(trees.skipped.is_empty(), "{:?}", trees.skipped);
    assert!(
        first.census.meshes.len() > 5,
        "one model per map would be suspicious: {}",
        first.census.meshes.len()
    );
    // Two nodes per tree: the full crown and the far card, the second one hidden at this eye.
    assert_eq!(first.census.nodes, 2 * trees.placed);

    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("skipped the picture: no graphics adapter");
        return;
    };
    let mut play = first;
    let camera = wood_camera(&play.stage);
    let eye = camera.eye;
    play.stage.set_view(eye);
    let before = census(&play.stage);
    let updates = play.stage.frame(1.0);
    play.stage.scene_mut().camera = camera;
    let transforms = play.stage.transforms();
    let picture = render(&context, play.stage.scene(), &transforms, &updates);
    let bare = render(
        &context,
        play.stage.scene(),
        &without_trees(&play.stage, &transforms),
        &updates,
    );
    let covered = differing(&picture, &bare);
    let total = (WIDTH * HEIGHT) as usize;
    eprintln!(
        "m4-trees-p301: the eye {:?} shows near {} far {} off {}; the trees cover {covered} of \
         {total} pixels ({}%)",
        eye,
        before.near,
        before.far,
        before.off,
        covered * 100 / total
    );
    assert!(covered > 20_000, "{covered}");
    assert!(
        covered < 3 * total / 4,
        "the wood hides the map: {covered} of {total}"
    );
    assert!(before.near > 0, "{before:?}");
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/sf2-render");
    write_png(&out.join("m4-trees-p301.png"), &picture).unwrap();

    // The bands turn with the eye: mixed bands around the wood, cards from far away, nothing at
    // the far distance.
    let (cx, cz) = (eye[0], eye[2]);
    let mut bands = |view: [f32; 3]| {
        play.stage.set_view(view);
        census(&play.stage)
    };
    let close = bands([cx, eye[1], cz]);
    let card = bands([cx + 600.0, eye[1], cz]);
    let gone = bands([cx + 3_000.0, eye[1], cz]);
    eprintln!(
        "the same trees from three eyes: close near/far/off {}/{}/{}, 600 away {}/{}/{}, \
         3000 away {}/{}/{}",
        close.near,
        close.far,
        close.off,
        card.near,
        card.far,
        card.off,
        gone.near,
        gone.far,
        gone.off
    );
    let total = close.instances;
    assert_eq!(total, card.instances);
    assert!(
        close.near > 0 && close.near < total,
        "a wood is mixed: {close:?}"
    );
    assert_eq!(card.near, 0, "{card:?}");
    assert!(card.far > card.instances / 2, "{card:?}");
    assert_eq!(gone.near + gone.far, 0, "{gone:?}");
    assert_eq!(gone.off, total);
    // One group's own middle is in the near band, whatever the eye.
    let centre = play
        .stage
        .tree_groups()
        .max_by_key(|(_, instances, _, _, _)| *instances)
        .map(|(_, _, _, centre, _)| centre)
        .expect("a group");
    play.stage.set_view(centre);
    let nearest = play
        .stage
        .tree_groups()
        .max_by_key(|(_, instances, _, _, _)| *instances)
        .map(|(_, instances, lod, _, _)| (instances, lod))
        .expect("a group");
    assert_eq!(nearest.1, TreeLod::Near, "{nearest:?}");
    let _ = play.campaign.game().world();
}

/// The map with the most trees: a picture and the cost of the pass at two eyes.
#[test]
fn the_p304_trees_are_the_largest_count() {
    let Some(gold) = Gold::open() else { return };
    let key = gold.map_key("/p304_");
    let map = sf2_map::Map::parse(&gold.mount.read(&key).unwrap()).unwrap();
    let art = MapArt::from_map(&map).unwrap();
    let world = World::load(&map, &gold.stack, Product::Gold).unwrap();
    let read = |path: &str| gold.read(path);
    let mut stage = MapStage::load(&map, &art, &world, &gold.stack, &read, gold.config())
        .expect("the stage loads");
    let records = placements(&map)
        .unwrap()
        .iter()
        .filter(|record| tree_model(&gold.stack, record).is_some())
        .count();
    assert_eq!(stage.trees().records, records);
    assert_eq!(
        stage.trees().placed,
        records,
        "every tree of p304 is on the stage"
    );
    let camera = wood_camera(&stage);
    let eye = camera.eye;
    stage.set_view(eye);
    let near = census(&stage);
    let again = MapStage::load(&map, &art, &world, &gold.stack, &read, gold.config())
        .expect("the stage loads twice");
    let mut again = again;
    again.set_view(eye);
    assert_eq!(
        tree_hash(&stage),
        tree_hash(&again),
        "two runs place the same trees"
    );
    assert_eq!(census(&stage), census(&again));
    let trees = stage.trees();
    eprintln!(
        "p304: {} trees in {} groups, {} model(s); {} near crowns ({} triangles), {} far cards \
         ({} triangles), {} off; nodes {}, draw runs {}; placed things {:?}; skipped {:?}; \
         stand-ins {}; stage {:?}",
        near.instances,
        near.groups,
        near.meshes.len(),
        near.near,
        near.near_triangles,
        near.far,
        near.far_triangles,
        near.off,
        near.nodes,
        near.draw_runs,
        stage.placed(),
        trees.skipped,
        trees.stand_ins,
        stage.counts()
    );
    // The census: p304_golden_fields; the walk measured 3,500 trees (the design's estimate from
    // the corpus shares was 3,472; p353 is the true busiest map with 3,674).
    assert_eq!(near.instances, 3_500, "{near:?}");
    assert_eq!(trees.placed, 3_500);
    assert_eq!(near.nodes, 2 * 3_500);
    assert!(trees.skipped.is_empty(), "{:?}", trees.skipped);
    assert!(
        trees.near_triangles > 20 * trees.far_triangles / 10,
        "the full crowns cost more than the cards: {} vs {}",
        trees.near_triangles,
        trees.far_triangles
    );

    // The whole map seen from one corner costs the far cards only.
    let across = [0.0, 260.0, 0.0];
    stage.set_view(across);
    let far = census(&stage);
    eprintln!(
        "p304 from across the map: near {} ({} triangles) far {} ({} triangles) off {}; {} tree \
         nodes of the scene's {} (the rest are the map's figures and objects)",
        far.near,
        far.near_triangles,
        far.far,
        far.far_triangles,
        far.off,
        far.nodes,
        stage.scene().nodes.len()
    );
    assert_eq!(far.near, 0);
    assert!(far.far > 0);
    assert!(
        far.far_triangles <= far.far as u64 * 24,
        "a card is at most 24 triangles: {} for {} trees",
        far.far_triangles,
        far.far
    );

    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("skipped the picture: no graphics adapter");
        return;
    };
    stage.set_view(eye);
    let updates = stage.frame(1.0);
    stage.scene_mut().camera = camera;
    let transforms = stage.transforms();
    let picture = render(&context, stage.scene(), &transforms, &updates);
    let bare = render(
        &context,
        stage.scene(),
        &without_trees(&stage, &transforms),
        &updates,
    );
    let covered = differing(&picture, &bare);
    let total = (WIDTH * HEIGHT) as usize;
    eprintln!(
        "m4-trees-p304: the trees cover {covered} of {total} pixels ({}%)",
        covered * 100 / total
    );
    assert!(covered > 20_000, "{covered}");
    assert!(
        covered < total / 2,
        "the wood hides the map: {covered} of {total}"
    );
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/sf2-render");
    write_png(&out.join("m4-trees-p304.png"), &picture).unwrap();
}

/// The bands of the tree LOD are one table, and the block is 16 cells (a unit test, no install).
#[test]
fn the_tree_bands_split_at_the_two_distances() {
    assert_eq!(TreeLod::of(0.0), TreeLod::Near);
    assert_eq!(TreeLod::of(TREE_NEAR), TreeLod::Near);
    assert_eq!(TreeLod::of(TREE_NEAR + 0.01), TreeLod::Far);
    assert_eq!(TreeLod::of(TREE_FAR), TreeLod::Far);
    assert_eq!(TreeLod::of(TREE_FAR + 0.01), TreeLod::Off);
    assert_eq!(TREE_BLOCK_CELLS, 16);
    let block = sf2_render::stage::tree_block_of([0.0, 0.0, 0.0]);
    assert_eq!(block, (0, 0));
    let side = sf2_render::CELL_SIZE * 16.0;
    assert_eq!(
        sf2_render::stage::tree_block_of([side - 0.1, 0.0, side + 0.1]),
        (0, 1)
    );
    assert_eq!(
        sf2_render::stage::tree_block_of([-0.1, 0.0, 2.0 * side]),
        (-1, 2)
    );
    let _ = Sf2Basis::world_vec([0.0; 3]);
}

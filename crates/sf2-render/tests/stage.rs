// SPDX-License-Identifier: GPL-3.0-or-later
//! The map stage on a new campaign (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-STAGE`,
//! `SF2-RENDER-UNITS`, `SF2-RENDER-HEIGHTS`): `p301` after `CampaignGame::start`, every figure drawn
//! or counted with its reason, figures and objects spawned and removed during play, two runs alike,
//! and the offscreen picture `target/sf2-render/m3-stage-p301.png`; the units of all four tables
//! and the camera grid of all Gold maps. Skips without `SPELLFORCE2_INSTALL`, the picture also
//! without a graphics adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[path = "common/mod.rs"]
mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;

use sf2_data::tables::{Avatar, Hero, UnitShare};
use sf2_data::{Item, LayerStack};
use sf2_game::goods;
use sf2_game::heroes::Who;
use sf2_game::{
    Command, EntityClass, EntityId, ObjectSpawn, Product, Spawn, UnitRef, World, DEFAULT_PLAYER,
};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};
use sf2_render::heights::CameraGround;
use sf2_render::model::Look;
use sf2_render::stage::{MapStage, StageConfig, StageCounts};
use sf2_render::units::{unit_figure, weapon_class, HeadLook, NoFigure};
use sf2_render::{MapArt, Sf2Basis};
use sf2_save::campaign::{file_key, CampaignGame, Files};
use sf2_script::Arg;
use sf_render::{
    write_png, Camera, CameraSpec, GpuContext, GpuFrame, GpuRenderer, Mat4, Material, Mesh,
    MeshUpdate, Scene, SubMeshRange, Vec3,
};

const SEED: u64 = 0x5F32_0003;
const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
/// Shae, a hero P301 does not hand out, and a chest item that is not hers: the avatar's starting
/// armour, whose female body differs from her own chest item's.
const SHAE: u32 = 11;
const SHAE_NAME: &str = "HeroShae";
const SHAE_CHEST: u32 = 173;
const CHEST: u8 = 7;

struct Gold {
    mount: Rc<ProductMount>,
    stack: Rc<LayerStack>,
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
        Some(Gold {
            mount: Rc::new(mount),
            stack: Rc::new(stack),
        })
    }

    fn files(&self) -> Files {
        let mount = Rc::clone(&self.mount);
        Rc::new(move |key: &str| mount.read(key).ok())
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.mount.read(&file_key(path)).ok()
    }
}

struct Play {
    campaign: CampaignGame,
    stage: MapStage,
}

fn begin(gold: &Gold) -> Play {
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
    let stage = MapStage::load(
        &map,
        &art,
        campaign.game().world(),
        &gold.stack,
        &read,
        StageConfig::default(),
    )
    .expect("the stage loads");
    Play { campaign, stage }
}

impl Play {
    fn step(&mut self, gold: &Gold) -> sf2_render::stage::TickReport {
        self.campaign.step().expect("a step");
        let read = |path: &str| gold.read(path);
        self.stage
            .tick(self.campaign.game().world(), &gold.stack, &read)
    }

    fn avatar(&self) -> (EntityId, [f32; 3]) {
        let e = self
            .campaign
            .game()
            .world()
            .living_tagged("pl_HumanAvatar")
            .next()
            .expect("the avatar");
        (e.id, e.position)
    }

    fn living_figures(&self) -> usize {
        self.campaign
            .game()
            .world()
            .entities()
            .iter()
            .filter(|e| e.class == EntityClass::Figure && e.alive)
            .count()
    }

    fn tagged(&self, tag: &str) -> EntityId {
        self.campaign
            .game()
            .world()
            .living_tagged(tag)
            .next()
            .unwrap_or_else(|| panic!("no {tag}"))
            .id
    }
}

/// The female (`gender` 1) or male body model of a chest item.
fn chest_body(gold: &Gold, item: u32, gender: u8) -> String {
    let record = gold.stack.get(9001, item).expect("the item").record;
    Item::equipment(record)
        .and_then(|i| i.model(5, gender))
        .expect("a body model")
        .model
}

/// The body of the chest item a roster sheet wears.
fn worn_body(gold: &Gold, play: &Play, who: Who, gender: u8) -> String {
    let sheet = play
        .campaign
        .game()
        .world()
        .sheet(DEFAULT_PLAYER, who)
        .expect("a sheet");
    chest_body(gold, sheet.equipment.item(CHEST).expect("a chest"), gender)
}

fn failed(counts: &StageCounts) -> usize {
    counts.figures_failed.values().sum()
}

fn hidden(scene: &Scene, node: usize) -> bool {
    scene.nodes[node].transform == Mat4::from_scale(0.0)
}

/// The whole play: load, spawn through the script host and the world, remove, and what came out.
struct Run {
    play: Play,
    log: String,
    transforms: Vec<Mat4>,
    updates: Vec<MeshUpdate>,
    spawned: Vec<EntityId>,
}

fn run(gold: &Gold) -> Run {
    let mut play = begin(gold);
    let counts = play.stage.counts();
    eprintln!("at load: {counts:?}");
    for problem in play.stage.problems() {
        eprintln!("  {problem}");
    }
    let living = play.living_figures();
    assert!(
        counts.figures >= living,
        "{} figures staged, {living} alive",
        counts.figures
    );
    assert_eq!(counts.figures_drawn + failed(&counts), counts.figures);
    assert!(
        counts.figures_drawn * 10 >= counts.figures * 9,
        "{counts:?}"
    );
    assert!(counts.things_drawn > 1000, "{counts:?}");
    assert!(counts.boxes_shown * 100 < counts.things_drawn, "{counts:?}");
    assert!(counts.water_regions > 0, "{counts:?}");
    let water: Vec<_> = play
        .stage
        .scene()
        .nodes
        .iter()
        .filter(|n| n.label == "water")
        .collect();
    assert_eq!(water.len(), 1, "the water is in the scene once");
    let (avatar, _) = play.avatar();
    assert!(play.stage.is_drawn(avatar), "the avatar is a figure");
    // The avatar wears what the roster says: the body of its worn chest item.
    assert_eq!(
        play.stage.look(avatar).expect("its look").key().body,
        worn_body(gold, &play, Who::Avatar, 1),
    );
    let first = play.stage.hand_over();
    assert!(play.stage.take_growth().is_none(), "nothing new yet");
    for _ in 0..20 {
        play.step(gold);
    }
    let mut renderer_scene = first;
    if let Some(growth) = play.stage.take_growth() {
        assert!(renderer_scene.join_growth(growth));
    }

    // The intro cutscene has begun in those steps and teleported the avatar (`sf2-save`'s
    // `p301_opening`): what follows is spawned beside where it stands now.
    let (_, at) = play.avatar();

    // A figure the script spawns, and a hero the world creates.
    let before = play.stage.counts();
    let nodes = play.stage.scene().nodes.len();
    let npc = play
        .campaign
        .game()
        .world()
        .entities()
        .iter()
        .find(|e| e.unit.is_some_and(|u| u.category == 1) && play.stage.is_drawn(e.id))
        .and_then(|e| e.unit)
        .expect("a drawn NPC");
    let team = play.campaign.game().world().teams()[0].name.clone();
    play.campaign.script_action(
        "CScriptActionSpawnNPC",
        &[
            Arg::str("of_stage_npc"),
            Arg::Int(1),
            Arg::Int(npc.id as i32),
            Arg::Num(f64::from(at[0] + 3.0)),
            Arg::Num(f64::from(at[2] + 1.0)),
            Arg::str(&team),
        ],
    );
    let world = play.campaign.game_mut().world_mut();
    let position = world
        .add_hero(&gold.stack, DEFAULT_PLAYER, SHAE)
        .expect("Shae joins the roster");
    world.equip(DEFAULT_PLAYER, Who::Hero(position), CHEST, SHAE_CHEST);
    let hero = world
        .spawn_hero(
            &gold.stack,
            DEFAULT_PLAYER,
            SHAE_NAME,
            // The open side of the start: a building's box stands right beside it towards `-x`.
            [at[0] + 2.0, at[2] - 2.0],
        )
        .expect("Shae");
    let report = play.step(gold);
    let scripted = play.tagged("of_stage_npc");
    let after = play.stage.counts();
    assert!(report.figures_added >= 2, "{report:?}");
    assert_eq!(after.figures, before.figures + report.figures_added);
    assert!(play.stage.scene().nodes.len() >= nodes + 2);
    for id in [scripted, hero] {
        assert!(play.stage.is_drawn(id), "{:?}", play.stage.problems());
        let node = play.stage.figure_node(id).unwrap();
        assert!(node >= nodes, "a node of its own, added to the scene");
    }
    let growth = play.stage.take_growth().expect("the new figures");
    assert!(growth.delta_base.is_some() && !growth.meshes.is_empty());
    let body = &play.stage.look(hero).expect("her look").key().body;
    assert_eq!(*body, worn_body(gold, &play, Who::Hero(position), 1));
    assert_eq!(*body, chest_body(gold, SHAE_CHEST, 1));
    let own = unit_figure(
        &gold.stack,
        UnitRef {
            id: SHAE,
            category: 3,
        },
        None,
    )
    .unwrap();
    assert_ne!(
        Some(body.clone()),
        own.parts.body,
        "not her record's armour"
    );
    assert!(renderer_scene.join_growth(growth));
    assert_eq!(renderer_scene.meshes.len(), play.stage.scene().meshes.len());
    assert_eq!(renderer_scene.nodes.len(), play.stage.scene().nodes.len());

    // An object a script places, and a map object and a figure taken away.
    let boxed = play
        .campaign
        .game()
        .world()
        .entities()
        .iter()
        .find(|e| e.class == EntityClass::Object && play.stage.box_node(e.id).is_some())
        .map(|e| (e.id, e.kind))
        .expect("a boxed object");
    let box_node = play.stage.box_node(boxed.0).unwrap();
    let placed = play
        .campaign
        .game_mut()
        .world_mut()
        .spawn_object(ObjectSpawn {
            kind: boxed.1,
            tag: Some("of_stage_object"),
            at: [at[0], at[2] + 4.0],
            direction: 0.0,
        })
        .expect("an object");
    let report = play.step(gold);
    assert!(report.boxes_added >= 1, "{report:?}");
    assert!(play.stage.box_node(placed).is_some());
    let count = play.stage.counts();
    let world = play.campaign.game_mut().world_mut();
    assert!(world.remove_entity(scripted));
    assert!(world.remove_entity(boxed.0));
    let report = play.step(gold);
    assert!(
        report.figures_removed >= 1 && report.boxes_dropped >= 1,
        "{report:?}"
    );
    let gone = play.stage.counts();
    assert_eq!(gone.figures, count.figures - report.figures_removed);
    assert!(gone.boxes_dropped > count.boxes_dropped);
    assert!(play.stage.box_node(boxed.0).is_none());
    assert!(hidden(play.stage.scene(), box_node), "the box is gone");
    let updates = play.stage.frame(1.0);
    let figure_node = play.stage.figure_node(scripted).unwrap();
    assert!(
        hidden(play.stage.scene(), figure_node),
        "the figure is gone"
    );
    assert_eq!(updates.len(), play.stage.counts().figures_drawn);

    let log = format!("{:?}\n{:?}", play.stage.counts(), play.stage.notes());
    let transforms = play.stage.transforms();
    Run {
        play,
        log,
        transforms,
        updates,
        spawned: vec![avatar, hero],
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

#[test]
fn the_p301_stage_follows_the_campaign() {
    let Some(gold) = Gold::open() else { return };
    let first = run(&gold);
    let second = run(&gold);
    assert_eq!(first.log, second.log, "two runs agree");
    assert_eq!(first.transforms, second.transforms);
    assert_eq!(first.updates.len(), second.updates.len());
    for (a, b) in first.updates.iter().zip(&second.updates) {
        assert_eq!(a.cpu_vertices(), b.cpu_vertices());
    }
    eprintln!("{}", first.log);

    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("skipped the picture: no graphics adapter");
        return;
    };
    let mut play = first.play;
    let updates = play.stage.frame(1.0);
    // Frame the two where they stand, from the open side.
    let feet: Vec<Vec3> = first
        .spawned
        .iter()
        .map(|id| {
            let e = play.campaign.game().world().entity(*id).unwrap();
            Sf2Basis::world_vec(e.position)
        })
        .collect();
    let centre = (feet[0] + feet[1]).scale(0.5) + Vec3::new(0.0, 1.0, 0.0);
    let eye = centre + Vec3::new(11.0, 12.0, -9.0);
    play.stage.scene_mut().camera = CameraSpec::named(
        "stage",
        Camera::look_at(eye, centre, Vec3::Y).with_clip(0.5, 3000.0),
    );
    let transforms = play.stage.transforms();
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/sf2-render");
    let picture = render(&context, play.stage.scene(), &transforms, &updates);
    write_png(&out.join("m3-stage-p301.png"), &picture).unwrap();
    // The numbers: how much of each figure shows beside the boxes and without them. The boxes are
    // painted dark for this, as their lit faces are as light as the figures' clothes.
    let mut scene = play.stage.scene().clone();
    let boxes: Vec<usize> = (0..scene.nodes.len())
        .filter(|i| {
            let label = scene.nodes[*i].label.as_str();
            matches!(label, "object" | "resource" | "building" | "box")
        })
        .collect();
    for i in &boxes {
        let mesh = scene.meshes[scene.nodes[*i].mesh].clone();
        for sub in &mesh.submeshes {
            scene.materials[sub.material].base_color = [0.02, 0.10, 0.02, 1.0];
        }
    }
    let mut open = transforms.clone();
    for i in &boxes {
        open[*i] = Mat4::from_scale(0.0);
    }
    let with = render(&context, &scene, &transforms, &updates);
    let unboxed = render(&context, &scene, &open, &updates);
    for (name, id) in ["the avatar", "Shae"].into_iter().zip(&first.spawned) {
        let node = play.stage.figure_node(*id).unwrap();
        let taken = |from: &[Mat4], shown: &GpuFrame| {
            let mut without = from.to_vec();
            without[node] = Mat4::from_scale(0.0);
            differing(shown, &render(&context, &scene, &without, &updates))
        };
        let (seen, whole) = (taken(&transforms, &with), taken(&open, &unboxed));
        eprintln!("m3-stage-p301: {name} covers {seen} pixels, {whole} without the boxes");
        assert!(seen > 1000, "{name}: {seen}");
        assert!(
            seen * 10 >= whole * 8,
            "{name} is hidden: {seen} of {whole}"
        );
    }
    write_png(&out.join("m3-stage-p301-dark-boxes.png"), &with).unwrap();
    objects_against_their_boxes(&context, &play, &transforms, &updates, &picture, &out);
}

/// `SF2-RENDER-MODELLIST-SMOKE`: the same framing with every placed thing's meshes, without them
/// and as boxes of their meshes' bounds: the meshes stand inside their boxes and fill less.
fn objects_against_their_boxes(
    context: &GpuContext,
    play: &Play,
    transforms: &[Mat4],
    updates: &[MeshUpdate],
    picture: &GpuFrame,
    out: &std::path::Path,
) {
    write_png(&out.join("m4-objects-p301.png"), picture).unwrap();
    let scene = play.stage.scene();
    let placed: Vec<usize> = (0..scene.nodes.len())
        .filter(|i| {
            matches!(
                scene.nodes[*i].label.as_str(),
                "object" | "resource" | "building"
            )
        })
        .collect();
    let mut boxes = scene.clone();
    let mut made: BTreeMap<usize, usize> = BTreeMap::new();
    for &i in &placed {
        let mesh = scene.nodes[i].mesh;
        let index = *made.entry(mesh).or_insert_with(|| {
            let (low, high) = scene.meshes[mesh].bounds().unwrap();
            let mut cube = Mesh::unit_cube("bounds");
            for v in &mut cube.vertices {
                let at = |u: f32, a: f32, b: f32| (a + b) * 0.5 + u * (b - a);
                let [x, y, z] = v.position;
                v.position = [
                    at(x, low.x, high.x),
                    at(y, low.y, high.y),
                    at(z, low.z, high.z),
                ];
            }
            cube.submeshes = vec![SubMeshRange {
                first_index: 0,
                index_count: cube.indices.len(),
                material: 0,
            }];
            let material = Material::flat(None, [0.9, 0.1, 0.1, 1.0]);
            boxes.add_model(cube, vec![material], Vec::new())
        });
        boxes.nodes[i].mesh = index;
    }
    let mut without = transforms.to_vec();
    for &i in &placed {
        without[i] = Mat4::from_scale(0.0);
    }
    let bare = render(context, scene, &without, updates);
    let as_boxes = render(context, &boxes, transforms, updates);
    write_png(&out.join("m4-objects-p301-as-boxes.png"), &as_boxes).unwrap();
    let covers = |frame: &GpuFrame| -> Vec<bool> {
        frame
            .rgba8
            .chunks(4)
            .zip(bare.rgba8.chunks(4))
            .map(|(a, b)| (0..3).map(|i| u32::from(a[i].abs_diff(b[i]))).sum::<u32>() > 24)
            .collect()
    };
    let (meshes, bounds) = (covers(picture), covers(&as_boxes));
    let count = |m: &[bool]| m.iter().filter(|c| **c).count();
    let outside = meshes
        .iter()
        .zip(&bounds)
        .filter(|(m, b)| **m && !**b)
        .count();
    let stats = play.stage.placed();
    eprintln!(
        "m4-objects-p301: meshes cover {} pixels, their boxes {}, {} of the meshes' outside the \
         boxes; {} nodes, {} meshes, {} draw calls, {} triangles, {} bytes of textures; {:?}",
        count(&meshes),
        count(&bounds),
        outside,
        stats.nodes,
        stats.meshes,
        stats.draw_calls,
        stats.triangles,
        play.stage.object_library().texture_bytes(),
        stats.classes
    );
    assert!(count(&meshes) > 20_000);
    assert!(count(&meshes) < count(&bounds));
    assert!(outside * 20 < count(&meshes), "{outside}");
}

/// A building the player places shows its frame, then its model, then its upgrade
/// (`SF2-RENDER-MODELLIST`), on the 1v1 map `p321`.
#[test]
fn a_placed_farm_goes_from_frame_to_farm_to_upgrade() {
    const FARM: u16 = 130;
    const FARM_UPGRADE: u16 = 9;
    const HALL: u32 = 184;
    const CRAFTSMAN: u32 = 69;
    let Some(gold) = Gold::open() else { return };
    let key = gold
        .mount
        .mount()
        .keys()
        .into_iter()
        .find(|k| k.to_ascii_lowercase().replace('\\', "/").contains("/p321_"))
        .expect("p321")
        .to_owned();
    let map = sf2_map::Map::parse(&gold.mount.read(&key).unwrap()).unwrap();
    let art = MapArt::from_map(&map).unwrap();
    let mut world = World::load(&map, &gold.stack, Product::Gold).unwrap();
    world.set_aggro_enabled(false);
    // A map load pays no kit (`SF2-WORLD-ECONOMY`): the player is the first team link with one.
    let player = world
        .teams()
        .iter()
        .flat_map(|team| team.links.iter())
        .find(|link| !link.kit.is_empty())
        .map(|link| link.player.clone())
        .expect("a linked player");
    let read = |path: &str| gold.read(path);
    let mut stage = MapStage::load(
        &map,
        &art,
        &world,
        &gold.stack,
        &read,
        StageConfig::default(),
    )
    .unwrap();
    for kind in [goods::STONE, goods::SILVER, goods::LENYA] {
        world
            .inventory_mut()
            .transfer_good(&player, i32::from(kind), 5000);
    }
    let hall = world
        .entities()
        .iter()
        .find(|e| e.kind == HALL && e.owner.as_deref() == Some(player.as_str()))
        .map(|e| e.position)
        .expect("the hall");
    let worker = world
        .spawn_figure(
            &gold.stack,
            Spawn {
                unit: UnitRef {
                    id: CRAFTSMAN,
                    category: 2,
                },
                level: 1,
                tag: None,
                owner: Some(&player),
                at: [hall[0] + 8.0, hall[2]],
            },
        )
        .unwrap();
    let count = world.entities().len();
    let mut farm = None;
    'sites: for ring in 0..8 {
        for k in 0..16 {
            let a = k as f32 * std::f32::consts::TAU / 16.0;
            let r = 10.0 + ring as f32 * 4.0;
            world.push_command(Command::PlaceBuilding {
                player: player.clone(),
                building: FARM,
                at: [hall[0] + r * a.cos(), hall[2] + r * a.sin()],
                builder: Some(worker),
            });
            world.step();
            stage.tick(&world, &gold.stack, &read);
            if world.entities().len() > count {
                farm = Some(EntityId(count as u32));
                break 'sites;
            }
        }
    }
    let farm = farm.expect("a site");
    let shown = |stage: &MapStage| -> Vec<String> {
        stage
            .thing_nodes(farm)
            .map(|n| {
                let scene = stage.scene();
                let name = &scene.meshes[scene.nodes[n].mesh].name;
                name.rsplit(['/', '\\']).next().unwrap().to_string()
            })
            .collect()
    };
    assert_eq!(shown(&stage), ["building_realm_human_farm_frame"]);
    let run = |world: &mut World, stage: &mut MapStage, done: &dyn Fn(&World) -> bool| {
        for _ in 0..6000 {
            world.step();
            stage.tick(world, &gold.stack, &read);
            if done(world) {
                return;
            }
        }
        panic!("not done: {:?}", world.economy_refusals());
    };
    run(&mut world, &mut stage, &|w| {
        w.construction_progress(farm).is_none()
    });
    assert_eq!(shown(&stage), ["building_realm_human_farm_main"]);
    world.push_command(Command::Upgrade {
        building: farm,
        upgrade: FARM_UPGRADE,
    });
    run(&mut world, &mut stage, &|w| {
        !w.upgrades_done(farm).is_empty()
    });
    assert_eq!(shown(&stage), ["building_realm_human_farm_upgrade"]);
    assert!(stage.counts().boxes_dropped >= 2);
}
#[test]
fn every_unit_of_the_four_tables_gives_a_figure_or_a_reason() {
    let Some(gold) = Gold::open() else { return };
    let read = |path: &str| gold.read(path);
    let mut looks = BTreeMap::new();
    let mut tally: BTreeMap<(u16, Result<(), NoFigure>), usize> = BTreeMap::new();
    let mut unloadable = Vec::new();
    for (chunk, category) in [(9005u16, 1u32), (9006, 2), (9049, 3), (9028, 4)] {
        let ids: Vec<u32> = gold.stack.iter_chunk(chunk).map(|r| r.id).collect();
        assert!(!ids.is_empty(), "{chunk}");
        for id in ids {
            let found = unit_figure(&gold.stack, UnitRef { id, category }, None);
            *tally
                .entry((chunk, found.as_ref().map(|_| ()).map_err(|e| *e)))
                .or_default() += 1;
            if let Ok(figure) = found {
                let key = (figure.parts.body.clone(), figure.animation_figure.clone());
                let ok = looks.entry(key).or_insert_with(|| {
                    Look::load(&read, &figure.parts, &figure.animation_figure)
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                });
                if let Err(error) = ok {
                    unloadable.push(format!("{chunk}/{id}: {error}"));
                }
            }
        }
    }
    eprintln!("{tally:#?}");
    let mut chestless: BTreeMap<(u16, &str), usize> = BTreeMap::new();
    for chunk in [9028u16, 9049] {
        for resolved in gold.stack.iter_chunk(chunk) {
            let id = resolved.id;
            let category = if chunk == 9028 { 4 } else { 3 };
            if unit_figure(&gold.stack, UnitRef { id, category }, None) != Err(NoFigure::NoBody) {
                continue;
            }
            let worn = if chunk == 9028 {
                Avatar::of(resolved.record).unwrap().starting_equipment()
            } else {
                Hero::of(resolved.record).unwrap().starting_equipment()
            };
            let why = match worn.iter().find(|e| e.slot == 7) {
                None => "no chest entry",
                Some(e) if e.item == 0 => "a generated chest item",
                Some(_) => "a chest item without a body of the gender",
            };
            *chestless.entry((chunk, why)).or_default() += 1;
        }
    }
    eprintln!("avatars and heroes without a body: {chestless:?}");
    eprintln!("{} looks, unloadable: {unloadable:#?}", looks.len());
    // Every avatar and hero names a look of 9013, and the looks' genders follow the units' flags.
    let (mut agree, mut differ) = (0usize, Vec::new());
    for chunk in [9028u16, 9049] {
        for resolved in gold.stack.iter_chunk(chunk) {
            let record = resolved.record;
            let look = if chunk == 9028 {
                Avatar::of(record).unwrap().unknown_0x01()
            } else {
                Hero::of(record).unwrap().unknown_0x01()
            }
            .unwrap();
            let head = gold
                .stack
                .get(9013, u32::from(look))
                .and_then(|r| HeadLook::of(r.record))
                .unwrap_or_else(|| panic!("{chunk}/{}: no look {look}", resolved.id));
            let female = UnitShare::of(record).unwrap().flags().unwrap() & 1;
            if female == head.gender {
                agree += 1;
            } else {
                differ.push((chunk, resolved.id, look));
            }
        }
    }
    eprintln!("gender of look against unit flag bit 0: {agree} agree, differ {differ:?}");
    assert!(agree >= differ.len() * 20, "{agree} / {differ:?}");
    assert!(
        !tally
            .keys()
            .any(|(_, r)| matches!(r, Err(NoFigure::NoLook))),
        "{tally:?}"
    );
}

#[test]
fn the_weapon_items_attack_kinds_are_their_weapon_classes() {
    let Some(gold) = Gold::open() else { return };
    let mut seen: BTreeMap<String, BTreeSet<Option<u32>>> = BTreeMap::new();
    for resolved in gold.stack.iter_chunk(9001) {
        let record = resolved.record;
        let Some(item) = Item::equipment(record) else {
            continue;
        };
        let at = if record.version == Some(2) { 15 } else { 16 };
        let Some(sf2_data::Value::Group(group)) = record.fields.get(at) else {
            continue;
        };
        let Some(kind) = sf2_data::tables::AttackList::of(group)
            .and_then(|list| list.entries().first().and_then(|e| e.kind()))
        else {
            continue;
        };
        seen.entry(item.subcategory().unwrap_or("").to_string())
            .or_default()
            .insert(weapon_class(kind));
    }
    for (subcategory, class) in [
        ("Weapon_1H_Sword", 0),
        ("Weapon_1H_Axe", 0),
        ("Weapon_2H_Sword", 1),
        ("Weapon_Bow", 2),
        ("Weapon_Crossbow", 3),
        ("Weapon_2H_Staff", 4),
        ("Weapon_1H_Dagger", 6),
    ] {
        assert_eq!(
            seen.get(subcategory),
            Some(&BTreeSet::from([Some(class)])),
            "{subcategory}"
        );
    }
}

#[test]
fn every_gold_map_has_a_camera_grid_that_reads_its_ground() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return;
    };
    let mount = common::mount(&install);
    let keys = common::map_keys(&mount);
    let (mut padded, mut worst) = (0usize, 0.0f32);
    for key in &keys {
        let map = sf2_map::Map::parse(&mount.read(key).unwrap()).unwrap();
        let art = MapArt::from_map(&map).unwrap();
        let camera = CameraGround::new(&art.ground).unwrap_or_else(|e| panic!("{key}: {e}"));
        assert!(camera.grid().size().is_power_of_two(), "{key}");
        padded += usize::from(camera.grid().size() != art.ground.side());
        let record = sf2_map::WorldRecord::parse(map.chunk(1000).unwrap().raw()).unwrap();
        let terrain = record.height_grid().unwrap();
        let width = f32::from(art.ground.width() - 1) * 1.4;
        let depth = f32::from(art.ground.depth() - 1) * 1.4;
        for i in 0..200u32 {
            let x = (i * 37 % 199) as f32 / 199.0 * width * 0.999;
            let z = (i * 53 % 197) as f32 / 197.0 * depth * 0.999;
            let want = terrain.height_at(x, z).unwrap();
            worst = worst.max((camera.height_at(x, z) - want).abs());
        }
    }
    eprintln!(
        "{} maps, {padded} padded past the ground's own side, worst height difference {worst}",
        keys.len()
    );
    assert!(keys.len() >= 100);
    assert!(worst < 0.02, "{worst}");
}

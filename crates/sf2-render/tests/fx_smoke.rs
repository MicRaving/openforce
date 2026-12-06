// SPDX-License-Identifier: GPL-3.0-or-later
//! The effect smoke (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-FX-SMOKE`): the ten most-used effects
//! (`SF2-FX-TOP`) and every Gold effect load and evaluate, and Fire Ball's cast effect is drawn
//! over the `p301` ground at three clock values through OpenForce's effect pass
//! (`target/sf2-render/fx-fireball-*.png`). Skips without `SPELLFORCE2_INSTALL`; the pictures also
//! need a graphics adapter.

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
use sf2_render::fx::{self, EffectInstance, FxArt, FxFrame, Placement};
use sf2_render::{build_scene, MapArt};
use sf_render::{write_png, Camera, CameraSpec, GpuContext, GpuFrame, GpuRenderer, Scene, Vec3};

const TOP: [&str; 10] = [
    "Effect_Misc_ElvenLantern01",
    "Effect_Spawn_Unit",
    "Effect_Demonic_Egg",
    "Effect_DeSpawn_Unit",
    "Effect_Misc_Oracle",
    "Effect_Misc_LandmarkBig",
    "Effect_DemonicMage_Trajectory",
    "Effect_Misc_DwarfSafeCircle",
    "Effect_Building_Darkness",
    "Effect_Blood_Hit",
];

fn effect_key(mount: &sf2_pak::Mount, name: &str) -> Option<String> {
    let file = format!("{}.xml", name.to_ascii_lowercase());
    mount.keys().into_iter().find_map(|k| {
        let k_low = k.to_ascii_lowercase().replace('\\', "/");
        (k_low.contains("gfx/effects/") && k_low.rsplit('/').next() == Some(file.as_str()))
            .then(|| k.to_owned())
    })
}

/// An add-on effect of a loose tree (the mount lists only archive names).
fn loose_key(mount: &sf2_pak::Mount, name: &str) -> Option<String> {
    ["addon2", "addon1", "base"]
        .iter()
        .map(|root| format!("{root}/gfx/effects/{name}.xml"))
        .find(|key| mount.loose_path(key).is_some())
}

fn load(mount: &sf2_pak::Mount, key: &str) -> sf2_effects::Effect {
    let bytes = mount.read(key).unwrap();
    sf2_effects::parse(&bytes, Some(key.to_string())).unwrap_or_else(|e| panic!("{key}: {e}"))
}

fn finite(frame: &FxFrame) -> bool {
    frame
        .quads
        .iter()
        .all(|q| q.centre.iter().chain(&q.half).all(|c| c.is_finite()))
        && frame
            .lights
            .iter()
            .all(|l| l.position.iter().all(|c| c.is_finite()) && l.range > 0.0)
}

#[test]
fn the_ten_most_used_effects_load_and_run() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return;
    };
    let mount = common::mount(&install);
    // The FiD tree is where SF2-FX-TOP was counted; Gold lacks the add-on's own effects.
    let fid = std::env::var("SPELLFORCE2_FID_INSTALL")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .map(|p| common::mount(&p));
    let mut art = FxArt::default();
    for name in TOP {
        let (source, key) = match effect_key(&mount, name) {
            Some(key) => (&mount, key),
            None => {
                let Some(other) = &fid else {
                    panic!("{name} is not in the Gold install");
                };
                let key = effect_key(other, name)
                    .or_else(|| loose_key(other, name))
                    .unwrap_or_else(|| panic!("{name} is missing"));
                (other, key)
            }
        };
        let effect = load(source, &key);
        let instance = EffectInstance::new(&effect, 1, Placement::at([10.0, 0.0, 10.0]));
        let mut frames = Vec::new();
        for progress in [0.25, 0.5, 0.75] {
            let frame = instance.at_progress(progress);
            assert!(finite(&frame), "{name}");
            assert_eq!(frame.counts.dropped, 0, "{name}");
            frames.push(frame);
        }
        art.load(&frames, &mut |p| source.read(p).ok());
        let c = frames[1].counts;
        eprintln!("{name} ({key}): {c:?}");
        assert!(
            c.particles + c.billboards + c.lights + c.meshes + c.decals + c.satellites > 0,
            "{name} shows nothing at half time"
        );
    }
    eprintln!(
        "textures {} loaded, missing {:?}",
        art.loaded(),
        art.missing
    );
    assert!(art.loaded() > 0);
    assert!(art.missing.is_empty(), "{:?}", art.missing);
}

#[test]
fn every_gold_effect_evaluates() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return;
    };
    let mount = common::mount(&install);
    let (mut files, mut particles, mut lights, mut boards, mut dropped) = (0, 0, 0, 0, 0);
    for key in mount.keys() {
        let low = key.to_ascii_lowercase().replace('\\', "/");
        if !(low.contains("gfx/effects/") && low.ends_with(".xml")) {
            continue;
        }
        let Ok(effect) = sf2_effects::parse(&mount.read(key).unwrap(), None) else {
            continue;
        };
        files += 1;
        let instance = EffectInstance::new(&effect, 5, Placement::default());
        for progress in [0.1, 0.5, 0.9] {
            let frame = instance.at_progress(progress);
            assert!(finite(&frame), "{key}");
            particles += frame.counts.particles;
            lights += frame.counts.lights;
            boards += frame.counts.billboards;
            dropped += frame.counts.dropped;
        }
    }
    eprintln!(
        "{files} effects x 3 clocks: {particles} particles, {boards} billboards, {lights} lights, \
         {dropped} dropped"
    );
    assert!(files >= 740, "{files}");
    assert!(particles > 10_000 && lights > 100 && boards > 100);
}

fn render(
    context: &GpuContext,
    scene: &Scene,
    art: &FxArt,
    batch: Option<fx::EffectBatch>,
) -> GpuFrame {
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(context, scene, format).unwrap();
    renderer.set_clock(Some(0.0));
    renderer.set_weather_clock(0);
    if let Some(batch) = batch {
        renderer.attach_effects(context, &art.art).unwrap();
        renderer.set_effect_batch(batch);
    }
    renderer
        .render_offscreen(&context.device, &context.queue, scene, 1280, 720, format)
        .unwrap()
}

fn differing(a: &GpuFrame, b: &GpuFrame, by: u32) -> usize {
    a.rgba8
        .chunks(4)
        .zip(b.rgba8.chunks(4))
        .filter(|(a, b)| (0..3).map(|i| u32::from(a[i].abs_diff(b[i]))).sum::<u32>() > by)
        .count()
}

#[test]
fn fire_balls_cast_effect_on_p301() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return;
    };
    let mount = common::mount(&install);
    let key = common::map_keys(&mount)
        .into_iter()
        .find(|k| k.to_ascii_lowercase().replace('\\', "/").contains("/p301_"))
        .expect("the p301 map");
    let map = sf2_map::Map::parse(&mount.read(&key).unwrap()).unwrap();
    let art = MapArt::from_map(&map).unwrap();
    let world = World::load_bare(&map, Product::Gold).unwrap();
    let mut scene = build_scene(&art, &world).unwrap();
    // The first map figure the database knows is the caster.
    let caster = world
        .entities()
        .iter()
        .find(|e| e.unit.is_some_and(|u| u.chunk() == Some(9006)))
        .expect("p301 places units");
    let [x, _, z] = caster.position;
    let y = world.height_at(x, z).expect("on the map");
    let feet = [x, y, z];
    let mut placement = Placement::at(feet);
    // The caster's hand, a stand-in position for the slot (`SF2-FX-ANCHOR` is not wired yet).
    placement
        .source_slots
        .insert("SpellCastHand_L".to_string(), [x - 0.5, y + 1.4, z]);
    let name = effect_key(&mount, "Effect_Fireball_cast").expect("the cast effect");
    let effect = load(&mount, &name);
    let instance = EffectInstance::new(&effect, 301, placement);
    assert!(
        (instance.length() - 0.96).abs() < 0.01,
        "{}",
        instance.length()
    );

    let progresses = [0.2f32, 0.5, 0.8];
    let frames: Vec<FxFrame> = progresses
        .iter()
        .map(|p| instance.at_progress(*p))
        .collect();
    for (p, f) in progresses.iter().zip(&frames) {
        eprintln!("progress {p}: {:?}, lights {:?}", f.counts, f.lights);
        assert_eq!(f.counts.emitters, 4);
        assert_eq!(f.counts.decals, 1, "the fire wave decal is not drawn yet");
        assert_eq!(f.counts.meshes + f.counts.satellites, 0);
        assert_eq!(f.counts.unresolved_slots, 0);
        // 40 + 32 + 20 + 80 particles at most.
        assert!(f.counts.particles <= 172);
        // `Light Range` is 6 at every clock.
        assert_eq!(f.lights.len(), 1);
        assert!((f.lights[0].range - 6.0).abs() < 1e-5);
        assert!((f.lights[0].position[1] - (y + 1.4)).abs() < 1e-4);
    }
    let counts: Vec<usize> = frames.iter().map(|f| f.counts.particles).collect();
    // The wave's 80 are born at once; the others over the clock.
    assert!(counts[0] >= 80, "{counts:?}");
    assert!(counts[0] < counts[1] && counts[1] < counts[2], "{counts:?}");

    let mut textures = FxArt::default();
    textures.load(&frames, &mut |p| mount.read(p).ok());
    assert!(textures.missing.is_empty(), "{:?}", textures.missing);

    let centre = Vec3::new(x, y + 1.2, z);
    let camera = Camera::look_at(centre + Vec3::new(0.0, 4.0, -11.0), centre, Vec3::Y)
        .with_clip(0.2, 2000.0);
    scene.camera = CameraSpec::named("fx", camera);
    let ground = |gx: f32, gz: f32| world.height_at(gx, gz).unwrap_or(y);
    let batches: Vec<fx::EffectBatch> = frames
        .iter()
        .map(|f| fx::batch(f, &textures, &camera, &ground))
        .collect();
    for (frame, batch) in frames.iter().zip(&batches) {
        assert_eq!(batch.vertices.len(), frame.quads.len() * 6);
        assert_eq!(batch.lights.len(), 1);
    }

    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("skipped the pictures: no graphics adapter");
        return;
    };
    let bare = render(&context, &scene, &textures, None);
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/sf2-render");
    for (p, batch) in progresses.iter().zip(&batches) {
        let picture = render(&context, &scene, &textures, Some(batch.clone()));
        let file = out.join(format!("fx-fireball-{:02}.png", (p * 100.0).round() as u32));
        write_png(&file, &picture).unwrap();
        let mut dark = batch.clone();
        dark.vertices.clear();
        dark.runs.clear();
        let lit = render(&context, &scene, &textures, Some(dark));
        let drawn = differing(&picture, &bare, 24);
        let glow = differing(&lit, &bare, 3);
        eprintln!(
            "progress {p}: {drawn} pixels changed, the light alone {glow}, {}",
            file.display()
        );
        assert!(drawn > 800, "the effect is on screen: {drawn}");
        assert!(glow > 200, "the light shows: {glow}");
    }
}

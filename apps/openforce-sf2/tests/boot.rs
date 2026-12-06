// SPDX-License-Identifier: GPL-3.0-or-later
//! The app headless on a new Shadow Wars campaign (`p301`), driven through its public face: boot to
//! the first frame's scene, ticks under a fixed frame clock, a click that walks the avatar, the
//! scene hand-over order, quicksave and load. Skips without `SPELLFORCE2_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use openforce_sf2::{BootOptions, GameOptions, Sf2Game};
use sf_render::{set_frame_tick_budget, LiveApp, LiveButton, LiveEvent, LiveFrame, LiveKey};

const VIEW: (u32, u32) = (1280, 720);

fn installed() -> bool {
    let found = std::env::var_os("SPELLFORCE2_INSTALL")
        .map(PathBuf::from)
        .is_some_and(|p| p.is_dir());
    if !found {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
    }
    found
}

fn boot(save_dir: PathBuf) -> Sf2Game {
    Sf2Game::new(
        &BootOptions {
            seed: 1,
            ..BootOptions::default()
        },
        GameOptions {
            save_dir,
            scripted: true,
        },
    )
    .expect("p301 boots")
}

/// What `run_live` does each redraw: poll the scene, then the frame.
fn redraw(game: &mut Sf2Game, nodes: &mut usize, meshes: &mut usize) -> LiveFrame {
    if game.take_scene().is_some() {
        // Either a growth or a whole scene: afterwards the renderer holds all the stage has.
        *nodes = game.stage().scene().nodes.len();
        *meshes = game.stage().scene().meshes.len();
    }
    let frame = game.frame(VIEW);
    assert!(
        frame.transforms.len() <= *nodes,
        "transforms past the scene"
    );
    for update in &frame.mesh_updates {
        assert!(update.mesh < *meshes, "a pose for a mesh not handed over");
    }
    frame
}

fn key(game: &mut Sf2Game, key: LiveKey) {
    for pressed in [true, false] {
        game.event(LiveEvent::Key { key, pressed }, VIEW);
    }
}

#[test]
fn a_new_campaign_boots_draws_walks_saves_and_loads() {
    if !installed() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("openforce-sf2-test-{}", std::process::id()));
    set_frame_tick_budget(1);
    let mut game = boot(dir.clone());
    let scene = game.initial_scene();
    let (mut nodes, mut meshes) = (scene.nodes.len(), scene.meshes.len());
    assert!(nodes > 1000, "{nodes} nodes");
    // The stage resolves the map's trees from the mount's names (`StageConfig::tree_files`,
    // `SF2-RENDER-TREE-STAGE`): p301 places 2,007 of them.
    assert!(
        game.stage().trees().placed > 1_900,
        "{} trees placed",
        game.stage().trees().placed
    );

    let first = redraw(&mut game, &mut nodes, &mut meshes);
    assert_eq!(first.transforms.len(), nodes);
    assert!(!first.mesh_updates.is_empty(), "figures are posed");
    assert!(first.hud.is_some(), "the overlay is drawn");
    let p = game.probe();
    println!("{p:#?}");
    assert_eq!(p.phase, "InGame");
    assert!(
        p.map.to_lowercase().contains("p301_iron_fields"),
        "{}",
        p.map
    );
    assert_eq!(p.errors, 0);
    assert_eq!(p.script_build_failures, 0);
    assert!(p.world_figures > 100, "{}", p.world_figures);
    assert!(p.render_water_regions > 0);
    assert_eq!(p.tick, 1);
    let avatar = p.avatar.expect("the avatar");

    // The camera stands on the avatar, whose pixel is inside the window.
    let (ax, ay) = game.aim_avatar(VIEW).expect("the avatar is in front");
    assert!(
        (0.0..1280.0).contains(&ax) && (0.0..720.0).contains(&ay),
        "{ax},{ay}"
    );

    // The aim of a ground point picks that point back.
    let (x, z) = (avatar.x + 8.0, avatar.z);
    let pixel = game.aim_ground(x, z, VIEW).expect("on screen");
    let back = game.ground_at_pixel(pixel, VIEW).expect("a ground hit");
    assert!(
        (back[0] - x).abs() < 0.5 && (back[1] - z).abs() < 0.5,
        "{back:?} for {x},{z}"
    );

    for _ in 0..19 {
        redraw(&mut game, &mut nodes, &mut meshes);
    }
    let p = game.probe();
    assert_eq!(p.tick, 20);
    assert!(p.script_fired > 0, "the scripts run");
    println!(
        "after 20 ticks: fired {} lines {} cutscene {} figures {} boxed {}",
        p.script_fired, p.script_lines, p.script_cutscene, p.world_figures, p.render_figures_failed
    );

    // The intro cutscene has begun (`sf2-save`'s `p301_opening`): the window draws the scene's
    // own camera take, not the player's rig (`SF2-CUT-CAMERA`), and the letterbox replaces the
    // status/notice overlay (`SF2-CUT-LETTERBOX`).
    assert!(p.script_cutscene, "the intro runs");
    assert!(p.camera.cutscene, "a take draws the picture");
    assert!(
        p.camera.take.to_lowercase().contains("cs_a_01_take06"),
        "{}",
        p.camera.take
    );
    assert!(
        (p.camera.fov - 0.8f32.to_degrees()).abs() < 0.1,
        "the take's own field of view: {}",
        p.camera.fov
    );
    assert!(
        game.overlay_content().speech.is_empty(),
        "the status/notice overlay is hidden in a scene"
    );
    assert!(p.cutscene_bars && !p.cutscene_hud, "{p:#?}");

    // The subtitle comes from the language file by the line's tag (`SF2-TEXT-TAG`): the Gold
    // scripts' own text has lost its umlauts, so none of it is on screen. The opening outcries
    // (0.2 s) are not drawn during the scene; the first `CutsceneSay` is at 11.3 s.
    let mut subtitle = String::new();
    for _ in 0..120 {
        redraw(&mut game, &mut nodes, &mut meshes);
        subtitle = game.probe().cutscene_text;
        if !subtitle.is_empty() {
            break;
        }
    }
    println!("subtitle: {subtitle}");
    assert!(!subtitle.is_empty(), "the first line fills the subtitle");
    assert!(
        !subtitle.contains('\u{fffd}') && !subtitle.contains('<'),
        "{subtitle}"
    );
    assert!(
        !subtitle.contains("[P301"),
        "every tag is known: {subtitle}"
    );
    let p = game.probe();
    assert!(
        p.camera.take.to_lowercase().contains("cs_a_01_take"),
        "{}",
        p.camera.take
    );

    // SF2-CUT-INPUT: the player cannot drive during the scene, so a click here would be dropped;
    // the player's own camera and orders start at the handover. The p301 script ends the scene by
    // itself at 43 s; wait it out.
    let mut ended = false;
    for _ in 0..500 {
        redraw(&mut game, &mut nodes, &mut meshes);
        if !game.probe().script_cutscene {
            ended = true;
            break;
        }
    }
    assert!(ended, "the intro hands the picture back by itself");
    let p = game.probe();
    assert!(!p.camera.cutscene, "the player's rig draws again");
    assert!(p.cutscene_hud && !p.cutscene_bars, "{p:#?}");
    let avatar = p.avatar.expect("the avatar");

    // A left click on the ground walks the avatar (the player drives again after the handover).
    let pixel = game
        .aim_ground(avatar.x + 8.0, avatar.z + 2.0, VIEW)
        .expect("on screen");
    game.event(
        LiveEvent::Cursor {
            x: pixel.0,
            y: pixel.1,
        },
        VIEW,
    );
    for pressed in [true, false] {
        game.event(
            LiveEvent::Button {
                button: LiveButton::Left,
                pressed,
            },
            VIEW,
        );
    }
    let mut walked = false;
    for _ in 0..60 {
        redraw(&mut game, &mut nodes, &mut meshes);
        walked |= game.probe().avatar.is_some_and(|a| a.job == "Goto");
    }
    let after = game.probe().avatar.expect("the avatar");
    println!("walk: job seen {walked}, moved {}", after.moved);
    assert!(walked, "the click ordered a walk");
    assert!(after.moved > 3.0, "{}", after.moved);

    // Camera: the held right key pans, the wheel and Q change zoom and yaw.
    let before = game.probe().camera;
    game.event(
        LiveEvent::Key {
            key: LiveKey::D,
            pressed: true,
        },
        VIEW,
    );
    for _ in 0..10 {
        redraw(&mut game, &mut nodes, &mut meshes);
    }
    game.event(
        LiveEvent::Key {
            key: LiveKey::D,
            pressed: false,
        },
        VIEW,
    );
    game.event(LiveEvent::Wheel(-1.0), VIEW);
    game.event(
        LiveEvent::Key {
            key: LiveKey::Q,
            pressed: true,
        },
        VIEW,
    );
    redraw(&mut game, &mut nodes, &mut meshes);
    let moved = game.probe().camera;
    assert!(moved.x != before.x || moved.z != before.z, "{moved:?}");
    assert_eq!(moved.step, before.step + 1);
    assert!(moved.yaw != before.yaw);
    game.event(
        LiveEvent::Key {
            key: LiveKey::Q,
            pressed: false,
        },
        VIEW,
    );
    key(&mut game, LiveKey::Space);
    redraw(&mut game, &mut nodes, &mut meshes);
    let centred = game.probe();
    let a = centred.avatar.clone().expect("the avatar");
    assert!((centred.camera.x - a.x).abs() < 1.0, "{centred:?}");

    // Pause holds the tick.
    key(&mut game, LiveKey::P);
    let tick = game.probe().tick;
    redraw(&mut game, &mut nodes, &mut meshes);
    assert_eq!(game.probe().tick, tick);
    assert!(game.probe().paused);
    key(&mut game, LiveKey::P);

    // Quicksave, walk on, load: the world is the saved one and the whole scene is handed over.
    key(&mut game, LiveKey::F5);
    assert!(game.quicksave_path().is_file(), "{:?}", game.errors());
    let saved = game.probe();
    for _ in 0..5 {
        redraw(&mut game, &mut nodes, &mut meshes);
    }
    key(&mut game, LiveKey::F9);
    assert_eq!(game.probe().tick, saved.tick);
    assert!(game.take_scene().is_some(), "the loaded map's scene");
    nodes = game.stage().scene().nodes.len();
    meshes = game.stage().scene().meshes.len();
    redraw(&mut game, &mut nodes, &mut meshes);
    let p = game.probe();
    assert_eq!(p.errors, 0, "{:?}", game.errors());
    assert_eq!(p.tick, saved.tick + 1);
    assert_eq!(game.stats().rebuilds, 1);

    // A missing save is an error on screen, not the end of the run.
    std::fs::remove_dir_all(&dir).expect("the test folder");
    key(&mut game, LiveKey::F9);
    assert_eq!(game.probe().errors, 1);
    assert!(game.overlay_content().errors[0].contains("load failed"));
    assert!(!game.wants_exit());
    key(&mut game, LiveKey::Escape);
    assert!(game.wants_exit());
    set_frame_tick_budget(0);
}

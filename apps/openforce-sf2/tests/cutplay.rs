// SPDX-License-Identifier: GPL-3.0-or-later
//! The cutscene screen and input, headless on the real window's app (`SF2-CUT-INPUT`,
//! `SF2-CUT-LETTERBOX`, `SF2-CUT-SKIP`).
//!
//! P301 Iron Fields' opening runs by itself: the bars are in, the player's orders and the camera
//! input reach nothing, one press of the cutscene key cuts the line being shown and a held key
//! arms the line player's skip word so the scene runs out to its handover. Skips without
//! `SPELLFORCE2_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::float_cmp
)]

use std::path::PathBuf;

use openforce_sf2::{BootOptions, GameOptions, Sf2Game};
use sf_render::{set_frame_tick_budget, LiveApp, LiveButton, LiveEvent, LiveKey};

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

/// Play `n` fixed-budget frames (one tick each).
fn frames(game: &mut Sf2Game, n: u32) {
    for _ in 0..n {
        let _ = game.frame(VIEW);
    }
}

/// A key's press and release in the same frame budget.
fn tap(game: &mut Sf2Game, key: LiveKey) {
    game.event(LiveEvent::Key { key, pressed: true }, VIEW);
    game.event(
        LiveEvent::Key {
            key,
            pressed: false,
        },
        VIEW,
    );
}

#[test]
fn a_scene_blocks_the_player_and_the_key_runs_it_out() {
    if !installed() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("openforce-sf2-cutplay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    set_frame_tick_budget(1);
    let mut game = Sf2Game::new(
        &BootOptions {
            seed: 1,
            ..BootOptions::default()
        },
        GameOptions {
            save_dir: dir.join("saves"),
            scripted: true,
        },
    )
    .expect("p301 boots");

    // The opening's cutscene starts at 1.4 s (`p301_opening`'s step 14).
    for _ in 0..40 {
        if game.probe().script_cutscene {
            break;
        }
        let _ = game.frame(VIEW);
    }
    let probe = game.probe();
    assert!(probe.script_cutscene, "the opening cuts in");
    assert_eq!(probe.script_build_failures, 0);
    // The letterbox draws instead of the status/notice overlay (`SF2-CUT-LETTERBOX`).
    assert!(probe.cutscene_bars, "the bars are in");
    assert!(!probe.cutscene_hud, "the HUD is hidden during the scene");
    assert!(probe.cutscene_text.is_empty(), "no line has started yet");

    // SF2-CUT-INPUT: no player order, no camera input, no click.
    let avatar = game.avatar_position().expect("the avatar stands");
    let queued = game.campaign().game().world().queued_commands();
    assert!(
        !game.walk_to([avatar[0] + 8.0, avatar[1]]),
        "a cutscene takes no walk order"
    );
    let camera_x = game.probe().camera.x;
    game.event(LiveEvent::Cursor { x: 640.0, y: 400.0 }, VIEW);
    game.event(
        LiveEvent::Button {
            button: LiveButton::Left,
            pressed: true,
        },
        VIEW,
    );
    game.event(
        LiveEvent::Button {
            button: LiveButton::Left,
            pressed: false,
        },
        VIEW,
    );
    game.event(
        LiveEvent::Key {
            key: LiveKey::D,
            pressed: true,
        },
        VIEW,
    );
    frames(&mut game, 20);
    game.event(
        LiveEvent::Key {
            key: LiveKey::D,
            pressed: false,
        },
        VIEW,
    );
    assert_eq!(
        game.campaign().game().world().queued_commands(),
        queued,
        "the click queued nothing"
    );
    assert_eq!(game.probe().camera.x, camera_x, "the pan key moved nothing");

    // Wait for the first subtitle (the first `CutsceneSay` is at 11.3 s).
    let mut shown = false;
    for _ in 0..160 {
        if !game.probe().cutscene_text.is_empty() {
            shown = true;
            break;
        }
        let _ = game.frame(VIEW);
    }
    assert!(shown, "the first line fills the subtitle");
    let probe = game.probe();
    assert!(!probe.cutscene_speaker.is_empty(), "{probe:?}");
    println!(
        "subtitle: {}: {}",
        probe.cutscene_speaker, probe.cutscene_text
    );

    // One press cuts the line being shown; the next line starts a step later (SF2-CUT-SKIP).
    let lines = probe.script_lines;
    tap(&mut game, LiveKey::Space);
    let mut advanced = false;
    for _ in 0..10 {
        let _ = game.frame(VIEW);
        if game.probe().script_lines > lines {
            advanced = true;
            break;
        }
    }
    assert!(
        advanced,
        "one press advances the line ({} -> {})",
        lines,
        game.probe().script_lines
    );

    // A held key repeats: the skip word is armed and the rest of the scene runs out, one line a
    // tick, to the handover.
    game.event(
        LiveEvent::Key {
            key: LiveKey::Space,
            pressed: true,
        },
        VIEW,
    );
    let mut ended = false;
    for _ in 0..200 {
        let _ = game.frame(VIEW);
        if !game.probe().script_cutscene {
            ended = true;
            break;
        }
    }
    game.event(
        LiveEvent::Key {
            key: LiveKey::Space,
            pressed: false,
        },
        VIEW,
    );
    assert!(ended, "holding the key runs the scene out to the handover");
    let probe = game.probe();
    assert!(!probe.cutscene_bars, "the bars are out");
    assert!(probe.cutscene_hud, "the HUD is back");
    assert!(probe.cutscene_text.is_empty());

    // And the player drives again: an order queues and is applied.
    let avatar = game.avatar_position().expect("the avatar stands");
    assert!(game.walk_to([avatar[0] + 8.0, avatar[1]]), "orders work");
    let queued = game.campaign().game().world().queued_commands();
    assert!(queued > 0);
    frames(&mut game, 5);
    assert!(
        game.campaign().game().world().applied_commands() > 0,
        "the world applied the order"
    );

    set_frame_tick_budget(0);
    let _ = std::fs::remove_dir_all(&dir);
}

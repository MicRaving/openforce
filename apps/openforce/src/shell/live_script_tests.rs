// SPDX-License-Identifier: GPL-3.0-or-later
//! Script rows that only the app's own frame loop can show (scriptcmd-final: O-F4, O-F9). Each
//! test builds the tutorial the way the creation screen does, with the scripts on, and drives the
//! game through `Game::frame_at` (the window's frame: the skip of a cutscene lives there).
//!
//! Skips when the install or the corpus is absent.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use sf_render::{LiveApp, LiveEvent, LiveKey};

fn dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The tutorial, started the way "Accept" starts it, with the scripts on.
fn tutorial_shell(install: &Path, corpus: &Path) -> Shell {
    let mut shell = crate::shell::tests::bare_shell(None);
    shell.options.install = install.to_path_buf();
    shell.options.corpus = Some(corpus.to_path_buf());
    shell.options.no_scripts = false;
    shell.boot().unwrap();
    shell.open_creator().unwrap();
    let outcome = {
        let ui = shell.creator.as_mut().unwrap();
        for _ in 0..15 {
            let _ = ui
                .screen
                .act(sf_ui::CharAction::StatUp(sf_game::avatar::Stat::Wisdom));
            let _ = ui
                .screen
                .act(sf_ui::CharAction::StatUp(sf_game::avatar::Stat::Charisma));
        }
        ui.screen.act(sf_ui::CharAction::Accept)
    };
    shell.creation_outcome(outcome);
    assert!(
        shell.tutorial,
        "Accept without Skip Prologue starts the tutorial"
    );
    shell.load_game().unwrap();
    shell
}

const LEV: u32 = 3326;

fn lev_life(game: &Game) -> Option<(u32, u32)> {
    let world = game.world_ref();
    let fig = world.find_npc(LEV).and_then(|s| world.figure(s))?;
    Some((
        u32::from(fig.stats.life.current() as u16),
        u32::from(fig.stats.life.max()),
    ))
}

/// One frame of the window's loop between ticks.
fn tick(game: &mut Game) {
    game.step_once();
    game.frame_at(0, 5);
}

/// Play the intro, skipping it `skip_after` ticks after it starts (`None`: never), and return
/// Lev's life 600 ticks after the cutscene is over.
fn lev_after_intro(install: &Path, corpus: &Path, skip_after: Option<u64>) -> (u32, u32, u64) {
    let mut shell = tutorial_shell(install, corpus);
    let game = shell.game.as_mut().expect("the tutorial is running");
    let mut waited = 0;
    while !game.in_cutscene() {
        tick(game);
        waited += 1;
        assert!(waited < 3000, "the intro never started");
    }
    let started = game.world_ref().tick;
    let mut skipped = false;
    let mut frames = 0;
    while game.in_cutscene() {
        if !skipped && skip_after.is_some_and(|n| game.world_ref().tick >= started + n) {
            game.event(
                LiveEvent::Key {
                    key: LiveKey::Escape,
                    pressed: true,
                },
                (1280, 720),
            );
            skipped = true;
        }
        if skipped {
            game.frame_at(0, 5);
        } else {
            tick(game);
        }
        frames += 1;
        assert!(frames < 40_000, "the intro never ended");
    }
    let over = game.world_ref().tick;
    for _ in 0..600 {
        tick(game);
    }
    let (life, max) = lev_life(game).expect("Lev stands on the map");
    (life, max, over - started)
}

/// O-F4: however the intro ends, Lev is hurt afterwards. Skipping runs the same ticks faster, so
/// the cutscene's last actions (`n0_CutsceneTutIntro.lua`: the flag at 760, Lev's life set to 1 at
/// 770) are applied for a skip before, at and after them.
#[test]
fn a_skipped_intro_still_wounds_lev() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        return;
    };
    let (life, max, length) = lev_after_intro(&install, &corpus, None);
    eprintln!("no skip: the intro lasted {length} ticks, Lev {life}/{max}");
    assert!(
        life * 10 < max,
        "Lev is wounded after the intro ({life}/{max})"
    );
    for skip_after in [
        1,
        length / 4,
        length / 2,
        length.saturating_sub(40),
        length.saturating_sub(5),
    ] {
        let (life, max, _) = lev_after_intro(&install, &corpus, Some(skip_after));
        eprintln!("skip after {skip_after}: Lev {life}/{max}");
        assert!(
            life * 10 < max,
            "a skip {skip_after} ticks into the intro left Lev at {life}/{max}"
        );
    }
}

/// O-F9: the tutorial's goblin wave (state 12.a of `n3358.lua`) through the app's frame loop. The
/// scripts' own text flow raises the info text on the screen (`play/sync.rs`), the door script
/// opens door 3334, and the eight goblins' `Goto{Range = 15}` orders march them to the settlement.
/// Nothing is set by hand but the flow's starting state (the scenario probe's `force_state`).
#[test]
fn the_goblin_wave_marches_through_the_apps_frame_loop() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        return;
    };
    let mut shell = tutorial_shell(&install, &corpus);
    let game = shell.game.as_mut().expect("the tutorial is running");
    // The intro out of the way, as a player skips it.
    let mut waited = 0;
    while !game.in_cutscene() {
        tick(game);
        waited += 1;
        assert!(waited < 3000, "the intro never started");
    }
    game.event(
        LiveEvent::Key {
            key: LiveKey::Escape,
            pressed: true,
        },
        (1280, 720),
    );
    let mut frames = 0;
    while game.in_cutscene() {
        game.frame_at(0, 5);
        frames += 1;
        assert!(frames < 40_000, "the intro never ended");
    }
    assert!(
        game.script_mut()
            .expect("the scripts are on")
            .force_state("_NPC_3358", "Tutorial#62"),
        "the tutorial's flow has the state in front of 12.a"
    );
    let wave = 3659u32..=3666;
    let report = |game: &Game, label: &str| {
        let world = game.world_ref();
        let line: Vec<String> = wave
            .clone()
            .map(|npc| {
                world
                    .find_npc(npc)
                    .and_then(|s| world.figure(s))
                    .map_or_else(
                        || format!("{npc}: gone"),
                        |f| {
                            format!(
                                "{npc}: ({},{}) job {} dest ({},{})",
                                f.cell.x, f.cell.y, f.job.id.0, f.destination.x, f.destination.y
                            )
                        },
                    )
            })
            .collect();
        eprintln!("[t{}] {label}: {}", world.tick, line.join(" | "));
    };
    report(game, "before");
    let settlement = sf_game::Cell::new(204, 208);
    let mut ordered_at = None;
    for step in 0..2400u32 {
        tick(game);
        if step % 300 == 0 {
            report(game, "marching");
        }
        let world = game.world_ref();
        if ordered_at.is_none()
            && wave.clone().any(|npc| {
                world
                    .find_npc(npc)
                    .and_then(|s| world.figure(s))
                    .is_some_and(|f| f.destination != f.cell)
            })
        {
            ordered_at = Some(world.tick);
            report(game, "first goto order taken");
        }
    }
    report(game, "end");
    assert!(
        ordered_at.is_some(),
        "no goblin was ever given a destination"
    );
    let world = game.world_ref();
    for npc in wave {
        let cell = world
            .find_npc(npc)
            .and_then(|s| world.figure(s))
            .map(|f| f.cell)
            .unwrap_or_else(|| panic!("goblin {npc} is gone"));
        assert!(
            cell.x
                .abs_diff(settlement.x)
                .max(cell.y.abs_diff(settlement.y))
                <= 15,
            "goblin {npc} stands at {cell:?}, far from the settlement"
        );
    }
}

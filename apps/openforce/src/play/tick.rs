// SPDX-License-Identifier: GPL-3.0-or-later
//! The tick's two halves: the world-only core, and the commands the window records for it
//! (PERF-02-multicore).
//!
//! A tick runs on the window thread in one fixed order. The **core** - the computer players' pass
//! and `World::step` - touches only the world; [`run_core`] runs it. Everything the window owns
//! (the scripts, the HUD's step, the fight events, the sound view, the figure sync) runs after it
//! in `Game::post_tick`. The **commands** the player asked for are data until the next tick's
//! start, where [`run_commands`] applies them in arrival order: the single random stream is drawn
//! from that order alone, so the same commands give the same tick every run.
//!
//! Round 46 put the core on a worker thread of its own (`OPENFORCE_SIM_THREAD`, simthread-r46);
//! the owner found the world it left one tick ahead of the window harmful (rollbacks in the RPG
//! camera, a slower frame), and round 70 removed the worker, the switch and its options row. The
//! tick has run serially since, through the functions here.

use sf_game::{Applied, Queued};

/// The recorded commands applied in arrival order; the answers the window's own state needs.
pub fn run_commands(world: &mut sf_game::World, batch: Vec<Queued>) -> Vec<Applied> {
    let mut answers = Vec::with_capacity(batch.len());
    for queued in batch {
        let result = queued.command.apply(world);
        if !matches!(result, sf_game::CommandResult::Done) {
            answers.push(Applied {
                frame: queued.frame,
                result,
            });
        }
    }
    answers
}

/// The tick's world-only half: the computer players' pass and the world's step. The window's own
/// half runs after it on the same thread, so the two together are the tick, in the tick's order.
pub fn run_core(world: &mut sf_game::World, computer: Option<&mut sf_ai::Skirmish>) {
    if let Some(ai) = computer {
        ai.before_tick(world);
    }
    world.step(&mut sf_game::GridPlanner);
}

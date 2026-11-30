// SPDX-License-Identifier: GPL-3.0-or-later
//! The smoke cutscene pass.

use super::*;

/// `--cutscene --reload`: the opening cutscene must not play again after a save and a load.
/// Runs the game until the opening cutscene has begun and ended, checks that a save is refused
/// while a scene runs (the original refuses it too), saves after the scene, quickloads that file
/// and runs on, reporting whether a scene is playing at the load or starts within `ticks` ticks.
pub(super) fn smoke_cutscene_reload(options: ShellOptions, ticks: u64) -> R<serde_json::Value> {
    // The map's scripts load deep in the call stack; the pass runs on a thread with room.
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || cutscene_reload_pass(options, ticks))
        .map_err(|e| err(ErrorKind::Internal, format!("pass thread: {e}")))?
        .join()
        .map_err(|_| err(ErrorKind::Internal, "the pass thread panicked"))?
}

fn cutscene_reload_pass(options: ShellOptions, ticks: u64) -> R<serde_json::Value> {
    const MAX_TICKS: u32 = 3000;
    let mut shell = smoke_start(options)?;
    let (mut began, mut ended) = (None, None);
    let mut refused_during = None;
    for _ in 0..MAX_TICKS {
        if !shell.tick() {
            break;
        }
        let Some(game) = shell.game() else { break };
        let (tick, active) = (game.tick(), game.in_cutscene());
        if active && began.is_none() {
            began = Some(tick);
            // The first tick of the scene: a save now is refused.
            refused_during = Some(shell.quicksave().is_err());
        }
        if began.is_some() && !active {
            ended = Some(tick);
            break;
        }
    }
    // `--save-at N`: the ticks played after the scene before the save (default 20).
    for _ in 0..shell.options.save_at.unwrap_or(20) {
        shell.tick();
    }
    let saved = shell.quicksave()?;
    shell.quickload()?;
    let at_load = shell.game().is_some_and(Game::in_cutscene);
    let mut restarted_at = None;
    for _ in 0..ticks {
        if !shell.tick() {
            break;
        }
        if restarted_at.is_none() && shell.game().is_some_and(Game::in_cutscene) {
            restarted_at = shell.game().map(Game::tick);
        }
    }
    Ok(serde_json::json!({
        "status": "smoke-cutscene-reload",
        "save": saved.display().to_string(),
        "began": began,
        "ended": ended,
        "save_refused_during_scene": refused_during,
        "in_cutscene_at_load": at_load,
        "scene_restarted_at": restarted_at,
        "restarted": at_load || restarted_at.is_some(),
    }))
}

impl Shell {
    /// The smoke cutscene pass (CUTSCENE-01): run until the opening cutscene has begun and ended
    /// (at most 2,000 ticks), capture the view every 20 ticks and write the directed camera of
    /// every tick to `cutscene_camera.jsonl` in the run directory.
    pub(in crate::shell) fn smoke_cutscene(&mut self) -> R<serde_json::Value> {
        const MAX_TICKS: u32 = 2000;
        let cwd = std::env::current_dir()
            .map_err(|e| err(ErrorKind::Io, format!("current directory: {e}")))?;
        let root = rundir::run_root(&cwd, self.options.run_dir.as_deref(), "smoke")?;
        std::fs::create_dir_all(&root)
            .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", root.display())))?;
        let mut shots = Vec::new();
        let mut camera = String::new();
        let (mut began, mut ended) = (None, None);
        for _ in 0..MAX_TICKS {
            if !self.tick() {
                break;
            }
            let Some(game) = self.game.as_deref_mut() else {
                break;
            };
            let tick = game.tick();
            let active = game.in_cutscene();
            if active && began.is_none() {
                began = Some(tick);
            }
            if let Some((eye, fwd)) = game.directed_pose() {
                // The figures the opening looks at (Rohen 3107, the messenger 2916).
                let world = game.world_ref();
                let cell = |npc: u32| {
                    world
                        .find_npc(npc)
                        .and_then(|s| world.figure(s))
                        .map(|f| [f.cell.x, f.cell.y])
                };
                let row = serde_json::json!({
                    "tick": tick, "eye": eye, "forward": fwd,
                    "npc3107": cell(3107), "npc2916": cell(2916),
                });
                camera.push_str(&row.to_string());
                camera.push('\n');
            }
            if active && tick % 20 == 0 {
                self.smoke_shot(&root, &format!("cutscene_{tick:05}.png"), &mut shots);
            }
            if began.is_some() && !active {
                ended = Some(tick);
                break;
            }
        }
        let path = root.join("cutscene_camera.jsonl");
        std::fs::write(&path, camera)
            .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", path.display())))?;
        Ok(serde_json::json!({
            "began": began,
            "ended": ended,
            "camera": path.display().to_string(),
            "shots": shots.len(),
            "first_shot": shots.first(),
        }))
    }
}

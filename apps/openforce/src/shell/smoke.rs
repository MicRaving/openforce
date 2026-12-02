// SPDX-License-Identifier: GPL-3.0-or-later
//! The smoke runs: the bounded, headless walk through the shell and its report.

use super::*;

mod cast;
mod charwin;
mod cutscene;
mod loot;
mod quests;
mod talk;

impl Shell {
    /// `--shot`: select the live figure nearest the hero and capture the view (`end.png`).
    pub(super) fn smoke_end_shot(&mut self) -> R<Option<String>> {
        let cwd = std::env::current_dir()
            .map_err(|e| err(ErrorKind::Io, format!("no working directory: {e}")))?;
        let root = rundir::run_root(&cwd, self.options.run_dir.as_deref(), "smoke")?;
        std::fs::create_dir_all(&root)
            .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", root.display())))?;
        let Some(game) = self.game.as_deref_mut() else {
            return Ok(None);
        };
        let hero = game.hero();
        let near = game
            .world_ref()
            .figure(hero)
            .map(|h| h.cell)
            .and_then(|at| {
                game.world_ref()
                    .figures()
                    .filter(|(i, f)| *i != hero && !f.is_free())
                    .min_by_key(|(i, f)| (sf_game::path::heuristic(f.cell, at), *i))
                    .map(|(i, _)| i)
            });
        game.select(near);
        let mut shots = Vec::new();
        self.smoke_shot(&root, "end.png", &mut shots);
        Ok(shots.pop())
    }

    /// A capture of what the player sees (the 3D view when a GPU is there, the HUD and dialog over
    /// it) into the run directory.
    pub(super) fn smoke_shot(
        &mut self,
        root: &std::path::Path,
        name: &str,
        shots: &mut Vec<String>,
    ) {
        let Some(game) = self.game.as_deref_mut() else {
            return;
        };
        let frame = game.offscreen(CANVAS_WIDTH, CANVAS_HEIGHT).ok().flatten();
        let path = root.join(name);
        match game.capture_hud_png(frame, &path) {
            Ok(()) => shots.push(path.display().to_string()),
            Err(e) => eprintln!("spellforce: note: cannot write {}: {e}", path.display()),
        }
    }

    /// A capture at a window size: the HUD and the dialog box as the window draws them (the
    /// text at the window's own face sheet, UI-01-36).
    pub(super) fn smoke_shot_window(
        &mut self,
        root: &std::path::Path,
        name: &str,
        shots: &mut Vec<String>,
        width: u32,
        height: u32,
    ) {
        let Some(game) = self.game.as_deref_mut() else {
            return;
        };
        let frame = game.offscreen(width, height).ok().flatten();
        let path = root.join(name);
        match game.capture_window_png(frame, width, height, false, &path) {
            Ok(()) => shots.push(path.display().to_string()),
            Err(e) => eprintln!("spellforce: note: cannot write {}: {e}", path.display()),
        }
    }

    /// `--hud-shots`: the HUD over the 3D view at each requested window size.
    pub(super) fn smoke_hud_shots(&mut self) -> R<Vec<String>> {
        let sizes = self.options.hud_shots.clone();
        if sizes.is_empty() {
            return Ok(Vec::new());
        }
        let cwd = std::env::current_dir()
            .map_err(|e| err(ErrorKind::Io, format!("current directory: {e}")))?;
        let root = rundir::run_root(&cwd, self.options.run_dir.as_deref(), "smoke")?;
        std::fs::create_dir_all(&root)
            .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", root.display())))?;
        let mut out = Vec::new();
        for (w, h, reveal) in sizes {
            let Some(game) = self.game.as_deref_mut() else {
                break;
            };
            let frame = game.offscreen(w, h).ok().flatten();
            let path = root.join(format!("hud_{w}x{h}{}.png", if reveal { "r" } else { "" }));
            match game.capture_window_png(frame, w, h, reveal, &path) {
                Ok(()) => out.push(path.display().to_string()),
                Err(e) => eprintln!("spellforce: note: cannot write {}: {e}", path.display()),
            }
            if std::env::var_os("OPENFORCE_HUD_SWEEP").is_some() {
                let sweep = game.hud_selfcheck(w, h);
                let wrong = sweep.mismatches;
                eprintln!(
                    "spellforce: HUD self-check at {w}x{h}: {} frames ({} with a quest step's text under the pointer), {wrong} pixels differ from a full repaint",
                    sweep.frames, sweep.quest_hover_frames
                );
                for stage in &sweep.stages {
                    eprintln!(
                        "spellforce:   {}: {:.2} ms a frame, worst {:.1} ms",
                        stage.name,
                        stage.mean_ms(),
                        stage.worst_ms
                    );
                }
                if wrong != 0 {
                    return Err(err(
                        ErrorKind::Internal,
                        format!("the HUD's partial repaints differ from a full repaint by {wrong} pixels at {w}x{h}"),
                    ));
                }
            }
        }
        Ok(out)
    }
}

/// The headless pass: Boot -> MainMenu -> (a simulated click on Campaign) -> Loading ->
/// `ticks` in-game ticks. No window, no audio device. Returns a JSON line with the transitions
/// and the sim hash.
pub fn smoke(options: ShellOptions, ticks: u64) -> R<serde_json::Value> {
    if options.reload && options.cutscene {
        return cutscene::smoke_cutscene_reload(options, ticks);
    }
    if options.reload {
        return smoke_reload(options, ticks);
    }
    let mut shell = smoke_start(options)?;
    smoke_report(&mut shell, ticks)
}

/// The through-save determinism pass: a straight run of `ticks` ticks from the `--load` save (or
/// a new game),
/// against a run that saves at tick `--save-at` (counted from the load), quickloads that file and
/// runs on to `ticks`. The sim hashes of the two must be equal.
pub(super) fn smoke_reload(options: ShellOptions, ticks: u64) -> R<serde_json::Value> {
    let Some(at) = options.save_at else {
        return Err(err(ErrorKind::Schema, "--reload needs --save-at K"));
    };
    if at > ticks {
        return Err(err(ErrorKind::Schema, "--save-at is after --steps"));
    }
    let mut straight = smoke_start(options.clone())?;
    for _ in 0..ticks {
        straight.tick();
    }
    let straight_hash = straight.game().map_or(0, Game::sim_hash);
    let straight_tick = straight.game().map_or(0, Game::tick);

    let mut split = smoke_start(options)?;
    for _ in 0..at {
        split.tick();
    }
    let hash_at_save = split.game().map_or(0, Game::sim_hash);
    let tick_at_save = split.game().map_or(0, Game::tick);
    let saved = split.quicksave()?;
    split.quickload()?;
    let hash_after_load = split.game().map_or(0, Game::sim_hash);
    let tick_after_load = split.game().map_or(0, Game::tick);
    for _ in at..ticks {
        split.tick();
    }
    let reloaded_hash = split.game().map_or(0, Game::sim_hash);
    let reloaded_tick = split.game().map_or(0, Game::tick);
    Ok(serde_json::json!({
        "status": "smoke-reload",
        "save": saved.display().to_string(),
        "save_at": at,
        "steps": ticks,
        "tick_at_save": tick_at_save,
        "tick_after_load": tick_after_load,
        "hash_at_save": format!("{hash_at_save:016x}"),
        "hash_after_load": format!("{hash_after_load:016x}"),
        "straight_tick": straight_tick,
        "straight_hash": format!("{straight_hash:016x}"),
        "reloaded_tick": reloaded_tick,
        "reloaded_hash": format!("{reloaded_hash:016x}"),
        "equal": straight_hash == reloaded_hash && straight_tick == reloaded_tick,
    }))
}

/// Boot, click Campaign (or boot into `--load`) and reach the game.
pub(super) fn smoke_start(options: ShellOptions) -> R<Shell> {
    crate::play::stop_wall_clock();
    let mut shell = Shell::new(options);
    shell.boot()?;

    // The click goes through the window's own event path at the reference size, where canvas
    // and window pixels coincide.
    let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
    let centre = shell
        .menu
        .as_ref()
        .and_then(|m| m.kept.tree().find_tag(0))
        .map(|b| {
            let r = b.canvas_rect();
            (r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0)
        })
        .ok_or_else(|| err(ErrorKind::Schema, "the menu has no Campaign button"))?;
    let (x, y) = centre;
    let _ = shell.frame(viewport);
    shell.event(LiveEvent::Cursor { x, y }, viewport);
    shell.event(
        LiveEvent::Button {
            button: LiveButton::Left,
            pressed: true,
        },
        viewport,
    );
    shell.event(
        LiveEvent::Button {
            button: LiveButton::Left,
            pressed: false,
        },
        viewport,
    );
    if shell.phase() == Phase::PreGame {
        // The campaign opens the pre-game screen (UI-01-21): take its "New Character" choice.
        let _ = shell.frame(viewport);
        let choice = shell
            .pregame
            .as_ref()
            .and_then(|p| p.screen.tree().find_tag(sf_ui::pregame::TAG_NEW))
            .map(|b| {
                let r = b.canvas_rect();
                (r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0)
            })
            .ok_or_else(|| {
                err(
                    ErrorKind::Schema,
                    "the pre-game screen has no New Character button",
                )
            })?;
        let (x, y) = choice;
        shell.event(LiveEvent::Cursor { x, y }, viewport);
        for pressed in [true, false] {
            shell.event(
                LiveEvent::Button {
                    button: LiveButton::Left,
                    pressed,
                },
                viewport,
            );
        }
    }
    if shell.phase() == Phase::CharCreate {
        // Run through the creation screen with its defaults: draw it, then click Accept.
        let _ = shell.frame(viewport);
        // Accept needs the whole stat pool spent (as in the engine): choose the T-001 hero, a
        // black mage with Charisma and Wisdom raised by fifteen points each (the level-1 cap).
        if let Some(ui) = shell.creator.as_mut() {
            let _ = ui.screen.act(sf_ui::CharAction::ToggleSkipPrologue);
            let _ = ui.screen.act(sf_ui::CharAction::Archetype(
                sf_game::avatar::Archetype::BlackMage,
            ));
            for stat in [
                sf_game::avatar::Stat::Charisma,
                sf_game::avatar::Stat::Wisdom,
            ] {
                for _ in 0..15 {
                    let _ = ui.screen.act(sf_ui::CharAction::StatUp(stat));
                }
            }
        }
        let _ = shell.frame(viewport);
        let accept = shell
            .creator
            .as_ref()
            .and_then(|ui| {
                ui.screen
                    .tree()
                    .buttons()
                    .find(|b| b.name() == "btAcceptMain")
                    .map(|b| b.canvas_rect())
            })
            .ok_or_else(|| {
                err(
                    ErrorKind::Schema,
                    "the creation screen has no Accept button",
                )
            })?;
        let (x, y) = (
            accept.x as f32 + accept.w as f32 / 2.0,
            accept.y as f32 + accept.h as f32 / 2.0,
        );
        shell.event(LiveEvent::Cursor { x, y }, viewport);
        for pressed in [true, false] {
            shell.event(
                LiveEvent::Button {
                    button: LiveButton::Left,
                    pressed,
                },
                viewport,
            );
        }
    }
    if shell.phase() != Phase::Loading {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "the click did not start loading; state is {:?}",
                shell.phase()
            ),
        ));
    }
    // Two frames: the loading screen, then the load itself.
    let _ = shell.frame(viewport);
    let _ = shell.frame(viewport);
    if shell.phase() != Phase::InGame {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "loading did not reach the game; state is {:?}",
                shell.phase()
            ),
        ));
    }
    Ok(shell)
}

/// Run `ticks` ticks of the running game and report.
pub(super) fn smoke_report(shell: &mut Shell, ticks: u64) -> R<serde_json::Value> {
    let mut ran = 0u64;
    // `--save-at K` without `--reload`: press F5 at tick K and report what it said.
    let mut save_result = None;
    let mut attackers: std::collections::BTreeSet<u16> = std::collections::BTreeSet::new();
    for i in 0..ticks {
        if shell.options.save_at == Some(i) {
            save_result = Some(match shell.quicksave() {
                Ok(path) => serde_json::json!({"ok": path.display().to_string()}),
                Err(e) => serde_json::json!({"error": e.to_string()}),
            });
        }
        if !shell.tick() {
            break;
        }
        ran += 1;
        // Who went for the hero on its own (the battle AI, FIG-JOB-T3/-T5).
        if let Some(g) = shell.game() {
            let hero = g.hero();
            for (slot, f) in g.world_ref().figures() {
                let at_hero = f.job.target.kind == 1 && f.job.target.index == hero;
                if slot != hero && f.owner == 0 && at_hero && matches!(f.job.id.0, 39 | 40) {
                    attackers.insert(slot);
                }
            }
        }
    }
    let (hash, tick, scripts, game_ticks) = shell.game().map_or((0, 0, 0, 0), |g| {
        (
            g.sim_hash(),
            g.tick(),
            g.script().map_or(0, |s| s.effects().len()),
            g.ticks_run(),
        )
    });
    // The dialog pass runs after the plain ticks are measured: it moves the world on.
    let dialog = match shell.options.talk {
        Some(npc) => Some(shell.smoke_talk(npc)?),
        None => None,
    };
    let loot = if shell.options.loot {
        Some(shell.smoke_loot()?)
    } else {
        None
    };
    let feedback = if shell.options.feedback {
        Some(shell.smoke_feedback()?)
    } else {
        None
    };
    let xp = if shell.options.xp {
        Some(shell.smoke_xp()?)
    } else {
        None
    };
    let rts = if shell.options.rts {
        Some(shell.smoke_rts()?)
    } else {
        None
    };
    let cast = if shell.options.cast {
        Some(shell.smoke_cast()?)
    } else {
        None
    };
    let quests = if shell.options.quests {
        Some(shell.smoke_quests()?)
    } else {
        None
    };
    let shots = shell.smoke_hud_shots()?;
    let charwin = if shell.options.charwin.is_some() {
        Some(shell.smoke_charwin()?)
    } else {
        None
    };
    let shot = if shell.options.shot {
        shell.smoke_end_shot()?
    } else {
        None
    };
    let cutscene = if shell.options.cutscene {
        Some(shell.smoke_cutscene()?)
    } else {
        None
    };
    let effects = if shell.options.effects {
        Some(shell.smoke_effects()?)
    } else {
        None
    };
    let stress = if shell.options.stress {
        Some(shell.smoke_stress()?)
    } else {
        None
    };
    let from_save = shell.session.is_some();
    // The avatar's sheet as the HUD would show it (FIG-STAT-T3).
    let hero = shell.game().and_then(|g| {
        let f = g.world_ref().figure(g.hero())?;
        let s = &f.stats;
        Some(serde_json::json!({
            "level": f.level,
            "life": s.life.max(),
            "mana": s.mana.max(),
            "stamina": s.stamina.max(),
            "armor": s.armor.max(),
            "walk": s.walk_speed.max(),
            "equipment": f.equipment,
        }))
    });
    let sound_track = shell.sound.as_ref().and_then(SoundSystem::current_track);
    let transitions: Vec<&str> = shell.transitions().iter().map(|p| p.name()).collect();
    Ok(serde_json::json!({
        "status": "smoke",
        "from_save": from_save,
        "hero": hero,
        "quicksave": save_result,
        "dialog": dialog,
        "loot": loot,
        "feedback": feedback,
        "xp": xp,
        "rts": rts,
        "cast": cast,
        "effects": effects,
        "stress": stress,
        "quests": quests,
        "hud_shots": shots,
        "charwin": charwin,
        "attackers": attackers,
        "shot": shot,
        "cutscene": cutscene,
        "transitions": transitions,
        "ticks_run": ran,
        "game_ticks_run": game_ticks,
        "world_tick": tick,
        "script_effects": scripts,
        "music_track": sound_track,
        "sim_hash": format!("{hash:016x}"),
        // The rules this run had (round 47, second pass): a replay names the mods and their hash.
        "rules_hash": shell
            .game
            .as_deref()
            .map(|g| format!("{:016x}", g.world_ref().rules.hash()))
            .unwrap_or_default(),
        "mods": shell
            .game
            .as_deref()
            .map(|g| g.world_ref().mods.clone())
            .unwrap_or_default(),
        // The mod set's content (round 51): the ids alone cannot tell two builds of one mod apart.
        "mods_hash": shell
            .game
            .as_deref()
            .map(|g| g.world_ref().mods_hash.clone())
            .unwrap_or_default(),
    }))
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The smoke dialog pass.

use super::*;

impl Shell {
    /// The smoke dialog pass (DIALOG-01-08): order the hero to talk to `npc_id` (job 110), run
    /// until the dialog has opened, shown its lines and closed, and report the lines. Offered
    /// answers are picked five ticks after they appear (a click stand-in). The HUD and the dialog
    /// are captured into the run directory.
    pub(in crate::shell) fn smoke_talk(&mut self, npc_id: u32) -> R<serde_json::Value> {
        const MAX_TICKS: u32 = 4000;
        let cwd = std::env::current_dir()
            .map_err(|e| err(ErrorKind::Io, format!("current directory: {e}")))?;
        let root = rundir::run_root(&cwd, self.options.run_dir.as_deref(), "smoke")?;
        std::fs::create_dir_all(&root)
            .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", root.display())))?;
        let mut shots = Vec::new();
        self.smoke_shot(&root, "hud.png", &mut shots);

        // The opening cutscene (it begins at tick 31 on Greyfell) runs over the window and replaces
        // the HUD and the dialog box while it runs (CUTSCENE-01-03). The talk waits for it to end,
        // so the box is on the captures; the sim runs as usual, the shell reports the voices.
        for _ in 0..MAX_TICKS {
            let Some(game) = self.game.as_deref() else {
                break;
            };
            if game.tick() > 40 && !game.in_cutscene() {
                break;
            }
            if !self.tick() {
                break;
            }
        }

        // The smoke stages the hero at T-001's walk start (62,173) so the walk to the Captain
        // reproduces the trace. The opening cutscene's own `Goto{NpcId = 0}` now walks the avatar
        // (the resolver fix, SCRIPT-01-14): in a real game it walks the avatar to the map's
        // campaign start, which is where it already stands, so it is a no-op there; here the hero
        // is staged away from it, so the fixture is (re-)applied once the cutscene is over.
        if let Some(game) = self.game.as_deref_mut() {
            let hero = game.hero();
            let start = sf_game::Cell::new(
                crate::shell::T001_HERO_START.0,
                crate::shell::T001_HERO_START.1,
            );
            if game
                .world_ref()
                .figure(hero)
                .is_some_and(|f| f.cell != start)
            {
                let world = game.world_for_script();
                if let Some(f) = world.figure_mut(hero) {
                    f.cell = start;
                    f.destination = start;
                }
                world.start_idle(hero);
            }
        }

        let cell_json = |c: sf_game::Cell| serde_json::json!([c.x, c.y]);
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "no game to talk in"));
        };
        let hero = game.hero();
        let Some(slot) = game.world_ref().find_npc(npc_id) else {
            return Err(err(
                ErrorKind::Schema,
                format!("no figure with npc id {npc_id} on this map"),
            ));
        };
        let hero_start = game.world_ref().figure(hero).map(|f| f.cell);
        let npc_cell = game.world_ref().figure(slot).map(|f| f.cell);
        game.order_talk(npc_id);
        let flag_mask = figure_flags::HAS_DIALOG
            | figure_flags::IMPORTANT_DIALOG
            | figure_flags::IS_TALKING
            | figure_flags::CUR_ACTIVE_DIALOG;
        let mut flags_log: Vec<serde_json::Value> = Vec::new();
        let mut last_flags = u32::MAX;
        let (mut opened, mut closed) = (None, None);
        let mut hero_at_open = None;
        let (mut choosing_for, mut open_for) = (0u32, 0u32);
        let (mut shot_line, mut shot_choice) = (false, false);
        let mut hero_talking_seen = false;
        for _ in 0..MAX_TICKS {
            if !self.tick() {
                break;
            }
            let Some(game) = self.game.as_deref_mut() else {
                break;
            };
            let tick = game.tick();
            let flags = game
                .world_ref()
                .figure(slot)
                .map_or(0, |f| f.flags & flag_mask);
            if flags != last_flags {
                last_flags = flags;
                flags_log.push(serde_json::json!({"tick": tick, "flags": format!("{flags:#x}")}));
            }
            hero_talking_seen |= game
                .world_ref()
                .figure(hero)
                .is_some_and(|f| f.flags & figure_flags::IS_TALKING != 0);
            let (open, choosing, shown) = game.ui().map_or((false, false, 0), |u| {
                (u.dialog_open(), u.is_choosing(), u.shown_lines().len())
            });
            if open && opened.is_none() {
                opened = Some(tick);
                hero_at_open = game.world_ref().figure(hero).map(|f| f.cell);
            }
            if open {
                open_for += 1;
            }
            if choosing {
                choosing_for += 1;
                if choosing_for == 3 && !shot_choice {
                    shot_choice = true;
                    self.smoke_shot_window(&root, "dialog_choice.png", &mut shots, 1920, 1080);
                }
                if choosing_for >= 5 {
                    choosing_for = 0;
                    if let Some(game) = self.game.as_deref_mut() {
                        game.ui_choose_first();
                    }
                }
            } else {
                choosing_for = 0;
            }
            if open && shown >= 1 && open_for >= 10 && !shot_line {
                shot_line = true;
                self.smoke_shot_window(&root, "dialog.png", &mut shots, 1920, 1080);
            }
            if opened.is_some() && !open && closed.is_none() {
                closed = Some(tick);
            }
            if closed.is_some_and(|c| tick >= c + 20) {
                break;
            }
        }
        let Some(game) = self.game.as_deref() else {
            return Err(err(ErrorKind::Schema, "the game vanished during the talk"));
        };
        let lines: Vec<serde_json::Value> = game
            .ui()
            .map(|u| {
                u.shown_lines()
                    .iter()
                    .map(|l| {
                        serde_json::json!({
                            "speaker": match l.speaker { Speaker::Npc => "npc", Speaker::Hero => "hero" },
                            "tag": l.tag,
                            "text": l.text,
                            "started": l.started,
                            "ticks": l.length,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let npc_flags_end = game
            .world_ref()
            .figure(slot)
            .map_or(0, |f| f.flags & flag_mask);
        Ok(serde_json::json!({
            "npc": npc_id,
            "hero_start": hero_start.map(cell_json),
            "npc_cell": npc_cell.map(cell_json),
            "hero_cell_at_open": hero_at_open.map(cell_json),
            "opened_tick": opened,
            "closed_tick": closed,
            "lines": lines,
            "hero_was_talking": hero_talking_seen,
            "npc_flags": flags_log,
            "npc_flags_end": format!("{npc_flags_end:#x}"),
            "screenshots": shots,
        }))
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The smoke quest-book pass.

use super::*;

impl Shell {
    /// The smoke quest pass (QUEST-01): run until the scripts move a quest, capture the notice,
    /// give the scripts a little longer, then open the inventory window on its quest page with
    /// the first quest chosen and capture it (also the solved tab when a quest was solved).
    /// Reports every change the UI saw and the book as the page lists it.
    pub(in crate::shell) fn smoke_quests(&mut self) -> R<serde_json::Value> {
        const MAX_TICKS: u32 = 6000;
        const AFTER: u32 = 120;
        let cwd = std::env::current_dir()
            .map_err(|e| err(ErrorKind::Io, format!("current directory: {e}")))?;
        let root = rundir::run_root(&cwd, self.options.run_dir.as_deref(), "smoke")?;
        std::fs::create_dir_all(&root)
            .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", root.display())))?;
        let mut shots = Vec::new();
        let mut first = None;
        for _ in 0..MAX_TICKS {
            if !self.tick() {
                break;
            }
            let Some(game) = self.game.as_deref() else {
                break;
            };
            let seen = game.ui().map_or(0, |u| u.quest_log().len());
            let tick = game.tick();
            match first {
                None if seen > 0 => {
                    first = Some(tick);
                    self.smoke_shot(&root, "quest_notice.png", &mut shots);
                }
                Some(t) if tick >= t + u64::from(AFTER) => break,
                _ => {}
            }
        }
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(
                ErrorKind::Schema,
                "the game vanished during the quest pass",
            ));
        };
        if let Some(ui) = game.ui_mut() {
            ui.open_questbook();
            let (main, side) = ui.questbook().top_level(sf_ui::Tab::Active);
            let pick = main.first().or(side.first()).map(|e| e.id);
            ui.choose_quest(pick);
        }
        self.smoke_shot(&root, "questbook.png", &mut shots);
        let solved = self
            .game
            .as_deref()
            .and_then(|g| g.ui())
            .is_some_and(|u| u.questbook().quests.values().any(|q| q.solved != 0));
        if solved {
            if let Some(ui) = self.game.as_deref_mut().and_then(|g| g.ui_mut()) {
                ui.set_quest_tab(sf_ui::Tab::Solved);
            }
            self.smoke_shot(&root, "questbook_solved.png", &mut shots);
        }
        let Some(ui) = self.game.as_deref().and_then(|g| g.ui()) else {
            return Err(err(ErrorKind::Schema, "no UI to report the quests from"));
        };
        let changes: Vec<serde_json::Value> = ui
            .quest_log()
            .iter()
            .map(|e| {
                serde_json::json!({
                    "tick": e.tick, "quest": e.quest, "title": e.title, "from": e.from, "to": e.to
                })
            })
            .collect();
        let book: Vec<serde_json::Value> = ui
            .questbook()
            .quests
            .values()
            .map(|q| {
                serde_json::json!({
                    "quest": q.id, "parent": q.parent, "main": q.main, "title": q.title,
                    "state": q.state, "solved": q.solved, "order": q.order
                })
            })
            .collect();
        Ok(serde_json::json!({
            "first_change_tick": first,
            "changes": changes,
            "book": book,
            "screenshots": shots,
        }))
    }
}

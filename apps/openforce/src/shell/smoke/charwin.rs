// SPDX-License-Identifier: GPL-3.0-or-later
//! The smoke character-window pass.

use super::*;

impl Shell {
    /// The smoke character window pass: every page captured at the window size (`--width`,
    /// `--height`) over the 3D view, into the run directory.
    pub(in crate::shell) fn smoke_charwin(&mut self) -> R<serde_json::Value> {
        let cwd = std::env::current_dir()
            .map_err(|e| err(ErrorKind::Io, format!("current directory: {e}")))?;
        let root = rundir::run_root(&cwd, self.options.run_dir.as_deref(), "smoke")?;
        std::fs::create_dir_all(&root)
            .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", root.display())))?;
        let (w, h) = self.options.charwin.unwrap_or((1920, 1080));
        let mut shots = Vec::new();
        for _ in 0..30 {
            if !self.tick() {
                break;
            }
        }
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "no game for the character window"));
        };
        if let Some(ui) = game.ui_mut() {
            if !ui.inventory_open() {
                ui.toggle_inventory();
            }
        }
        for (page, name) in [
            (sf_ui::Page::Equipment, "charwin_equipment.png"),
            (sf_ui::Page::CharInfo, "charwin_charinfo.png"),
            (sf_ui::Page::Spellbook, "charwin_spellbook.png"),
            (sf_ui::Page::Runeboard, "charwin_runeboard.png"),
            (sf_ui::Page::Plans, "charwin_plans.png"),
            (sf_ui::Page::Questbook, "charwin_questbook.png"),
        ] {
            if let Some(ui) = game.ui_mut() {
                ui.set_window_page(page);
            }
            let frame = game.offscreen(w, h).ok().flatten();
            let path = root.join(name);
            match game.capture_window_png(frame, w, h, false, &path) {
                Ok(()) => shots.push(path.display().to_string()),
                Err(e) => eprintln!("spellforce: note: cannot write {}: {e}", path.display()),
            }
        }
        // The tooltips: over a backpack weapon (compared with the worn one), a backpack armour
        // piece, and the worn dagger.
        let canvas_to_window = |x: i32, y: i32| {
            (
                x as f32 * w as f32 / sf_ui::CANVAS_WIDTH as f32,
                y as f32 * h as f32 / sf_ui::CANVAS_HEIGHT as f32,
            )
        };
        let worn_slot = sf_ui::charwin::doll_area(1).map(|a| (a.0 + 20, a.1 + 30));
        let hovers = [
            ("charwin_tip_backpack_weapon.png", {
                let a = sf_ui::charwin::cell_area(1);
                Some((a.0 + 20, a.1 + 20))
            }),
            ("charwin_tip_backpack_armour.png", {
                let a = sf_ui::charwin::cell_area(5);
                Some((a.0 + 20, a.1 + 20))
            }),
            ("charwin_tip_worn_dagger.png", worn_slot),
        ];
        for (name, at) in hovers {
            if let Some(ui) = game.ui_mut() {
                ui.set_window_page(sf_ui::Page::Equipment);
                ui.pointer_move((w, h), at.map(|(x, y)| canvas_to_window(x, y)));
            }
            let frame = game.offscreen(w, h).ok().flatten();
            let path = root.join(name);
            if game.capture_window_png(frame, w, h, false, &path).is_ok() {
                shots.push(path.display().to_string());
            }
        }
        if let Some(ui) = game.ui_mut() {
            ui.pointer_move((w, h), None);
        }
        // The loot window over a corpse holding three items.
        let hero_id = game.hero();
        let corpse = game
            .world_ref()
            .figures()
            .find(|(i, f)| *i != hero_id && !f.is_free())
            .map(|(i, _)| i);
        if let Some(corpse) = corpse {
            game.world_for_script()
                .loot
                .set_corpse_items(corpse, vec![3197, 2893, 631]);
            if let Some(ui) = game.ui_mut() {
                ui.show_loot(hero_id, corpse);
            }
            let frame = game.offscreen(w, h).ok().flatten();
            let path = root.join("charwin_loot.png");
            if game.capture_window_png(frame, w, h, false, &path).is_ok() {
                shots.push(path.display().to_string());
            }
            game.world_for_script()
                .loot
                .set_corpse_items(corpse, Vec::new());
            if let Some(ui) = game.ui_mut() {
                ui.set_window_page(sf_ui::Page::Equipment);
            }
        }
        // The equip actions: take the helmet off, look, put it back on.
        let hero = game.hero();
        let armor = |g: &Game| {
            g.world_ref().figure(hero).map(|f| {
                (
                    f.stats.armor.max(),
                    f.equipment.first().copied().unwrap_or(0),
                )
            })
        };
        let before = armor(game);
        let mut equip = serde_json::Value::Null;
        game.apply_char_event(sf_ui::CharEvent::Unequip { slot: 0 });
        let off = armor(game);
        let frame = game.offscreen(w, h).ok().flatten();
        let path = root.join("charwin_equipment_helmet_off.png");
        if game.capture_window_png(frame, w, h, false, &path).is_ok() {
            shots.push(path.display().to_string());
        }
        let owner = game.world_ref().figure(hero).map_or(0, |f| f.owner);
        let last = game
            .world_ref()
            .loot
            .inventory(owner)
            .map_or(0, |i| i.entries.len().saturating_sub(1));
        game.apply_char_event(sf_ui::CharEvent::Equip {
            index: last,
            slot: 0,
        });
        let on = armor(game);
        if before.is_some() {
            equip = serde_json::json!({"before": before, "helmet_off": off, "helmet_on": on});
        }
        self.smoke_tip_shots(&root, (w, h), &mut shots);
        Ok(serde_json::json!({ "shots": shots, "equip": equip }))
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The smoke pass of experience and level-up (`--xp`, FIG-STAT-T6): the hero kills a few
//! monsters one after the other, the experience bar under the portrait is captured part filled,
//! then enough experience is handed over for a level-up and the character info page is captured
//! with the points to spend, a stat point is spent through the window's own click path.

use super::*;
use sf_game::experience::XpEvent;
use sf_game::{Cell, World};

const W: u32 = 1920;
const H: u32 = 1080;
/// How many monsters the hero fights.
const KILLS: usize = 6;

impl Shell {
    fn xp_shot(&mut self, root: &Path, name: &str, shots: &mut Vec<String>) {
        let Some(game) = self.game.as_deref_mut() else {
            return;
        };
        let frame = game.offscreen(W, H).ok().flatten();
        let path = root.join(name);
        match game.capture_window_png(frame, W, H, false, &path) {
            Ok(()) => shots.push(path.display().to_string()),
            Err(e) => eprintln!("spellforce: note: cannot write {}: {e}", path.display()),
        }
    }

    /// The hero's progress as the HUD reads it.
    fn xp_now(&self) -> serde_json::Value {
        let Some(game) = self.game.as_deref() else {
            return serde_json::Value::Null;
        };
        let world = game.world_ref();
        let hero = game.hero();
        let level = world.figure(hero).map_or(0, |f| f.level);
        match world.hero_progress_of(hero) {
            Some(p) => serde_json::json!({
                "level": level,
                "xp": p.xp,
                "stat_points": p.stat_points,
                "ability_points": p.ability_points,
                "bar": world.hero_xp_bar(hero),
            }),
            None => serde_json::json!({"level": level, "progress": null}),
        }
    }

    pub(super) fn smoke_xp(&mut self) -> R<serde_json::Value> {
        let cwd = std::env::current_dir()
            .map_err(|e| err(ErrorKind::Io, format!("current directory: {e}")))?;
        let root = rundir::run_root(&cwd, self.options.run_dir.as_deref(), "smoke")?;
        std::fs::create_dir_all(&root)
            .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", root.display())))?;
        let mut shots = Vec::new();
        let mut kills = Vec::new();
        // The opening cutscene covers the HUD; the pass waits for it to end.
        for _ in 0..4000 {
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
        let before = self.xp_now();
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "no game for the experience pass"));
        };
        let hero = game.hero();
        let mut done: Vec<u16> = Vec::new();
        for _ in 0..KILLS {
            let (target, spot) = {
                let Some(game) = self.game.as_deref() else {
                    break;
                };
                let world = game.world_ref();
                let Some(me) = world.figure(hero) else {
                    break;
                };
                let from = me.cell;
                let Some(catalog) = world.xp.catalog.as_ref() else {
                    return Err(err(
                        ErrorKind::Schema,
                        "the experience tables are not loaded",
                    ));
                };
                let target = world
                    .figures()
                    .filter(|(i, f)| {
                        !done.contains(i)
                            && !f.is_free()
                            && !f.has_flag(figure_flags::DEAD)
                            && looting::is_hostile(world, me, f)
                            && catalog.unit(f.unit_id).is_some_and(|u| u.gain > 0)
                    })
                    .min_by_key(|(i, f)| (looting::octile(from, f.cell), *i))
                    .map(|(i, f)| (i, f.cell, f.unit_id));
                let Some((target, cell, _)) = target else {
                    break;
                };
                (target, free_cell_beside(world, cell))
            };
            done.push(target);
            let Some(spot) = spot else {
                continue;
            };
            let Some(game) = self.game.as_deref_mut() else {
                break;
            };
            let unit = game.world_ref().figure(target).map_or(0, |f| f.unit_id);
            if let Some(f) = game.world_for_script().figure_mut(hero) {
                f.cell = spot;
                f.destination = spot;
            }
            // One blow is enough: the monster is nearly dead already.
            if let Some(m) = game.world_for_script().figure_mut(target) {
                m.stats.life.used = m.stats.life.base.saturating_sub(1);
            }
            game.world_for_script().order_attack(hero, target);
            let mut died = false;
            for _ in 0..600 {
                self.tick();
                if self
                    .game
                    .as_deref()
                    .and_then(|g| g.world_ref().figure(target).map(|f| f.flags))
                    .is_some_and(|f| f & figure_flags::DEAD != 0)
                {
                    died = true;
                    break;
                }
            }
            kills.push(serde_json::json!({
                "monster": target,
                "unit": unit,
                "died": died,
                "after": self.xp_now(),
            }));
        }
        let after_kills = self.xp_now();
        // The bar under the portrait, part filled (the hero is selected by default).
        for _ in 0..3 {
            self.tick();
        }
        self.xp_shot(&root, "xp_hud.png", &mut shots);

        // Hand over what the next level needs, with a little more, as a script's TransferXP does.
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "the game vanished"));
        };
        let owner = game.world_ref().figure(hero).map_or(1, |f| f.owner);
        let (needed, level_was) = {
            let world = game.world_ref();
            let p = world.hero_progress_of(hero).unwrap_or_default();
            let next = world
                .xp
                .catalog
                .as_ref()
                .and_then(|c| c.required(p.level + 1))
                .unwrap_or(0);
            (next.saturating_sub(p.xp) + 3, p.level)
        };
        game.world_for_script().award_xp(owner, needed);
        let events = game.world_for_script().xp.take_events();
        let levelled = events.iter().any(|e| matches!(e, XpEvent::LevelUp { .. }));
        let after_level = self.xp_now();

        // The character info page with the points to spend; one stat point is spent through the
        // same event the window's `+` raises.
        if let Some(game) = self.game.as_deref_mut() {
            if let Some(ui) = game.ui_mut() {
                if !ui.inventory_open() {
                    ui.toggle_inventory();
                }
                ui.set_window_page(sf_ui::Page::CharInfo);
            }
        }
        self.xp_shot(&root, "xp_charinfo_levelup.png", &mut shots);
        // The ability `+` waits for the ability's condition (FIG-STAT-11): the pointer sits on the
        // first ability line, whose tooltip lists the attributes still missing in the warning
        // colour, and the raise is refused while they are.
        let row = sf_ui::charwin::ability_row_area(0);
        let at = crate::scenario::probe::canvas_to_window(
            ((row.0 + 40) as f32, (row.1 + (row.3 / 2) as i32) as f32),
            (W, H),
        );
        if let Some(game) = self.game.as_deref_mut() {
            if let Some(ui) = game.ui_mut() {
                ui.pointer_move((W, H), Some(at));
            }
        }
        self.xp_shot(&root, "xp_ability_need.png", &mut shots);
        let ability_tip = self
            .game
            .as_deref()
            .and_then(|g| g.ui())
            .and_then(|u| u.shown_tip())
            .map(|t| serde_json::json!({"title": t.title, "body": t.body, "alerts": t.alerts}));
        if let Some(game) = self.game.as_deref_mut() {
            if let Some(ui) = game.ui_mut() {
                ui.pointer_move((W, H), None);
            }
        }
        // Spend the attributes the condition asks for, then the `+` may raise the slot.
        let ability = {
            let Some(game) = self.game.as_deref_mut() else {
                return Err(err(ErrorKind::Schema, "the game vanished"));
            };
            let hero = game.hero();
            let owner = game.world_ref().figure(hero).map_or(1, |f| f.owner);
            let slot = 0usize;
            let (before, missing) = {
                let world = game.world_ref();
                let r = world.ability_raise(owner, slot);
                (
                    r.as_ref().is_some_and(|r| r.allowed),
                    r.map(|r| r.missing.iter().map(|(id, _, _)| *id).collect::<Vec<_>>())
                        .unwrap_or_default(),
                )
            };
            let world = game.world_for_script();
            for id in missing {
                world.spend_stat_point(owner, id);
            }
            let spent = world.spend_ability_point(owner, slot);
            let after = world.ability_raise(owner, slot);
            serde_json::json!({
                "allowed_before": before,
                "spent": spent,
                "slot": world.xp.abilities(owner).and_then(|s| s.first().copied()),
                "allowed_after": after.as_ref().is_some_and(|r| r.allowed),
                "capped_after": after.as_ref().is_some_and(|r| r.capped),
            })
        };
        if let Some(game) = self.game.as_deref_mut() {
            if let Some(ui) = game.ui_mut() {
                ui.pointer_move((W, H), None);
            }
        }
        let spent = self.game.as_deref_mut().map(|g| {
            let hero = g.hero();
            let owner = g.world_ref().figure(hero).map_or(1, |f| f.owner);
            g.world_for_script()
                .spend_stat_point(owner, sf_game::AttributeId::Strength)
        });
        self.xp_shot(&root, "xp_charinfo_spent.png", &mut shots);
        Ok(serde_json::json!({
            "before": before,
            "kills": kills,
            "after_kills": after_kills,
            "level_before": level_was,
            "xp_handed_over": needed,
            "levelled_up": levelled,
            "after_level": after_level,
            "ability_tip": ability_tip,
            "ability": ability,
            "stat_point_spent": spent,
            "after_spend": self.xp_now(),
            "shots": shots,
        }))
    }
}

/// A passable free cell of the same sector 1..=3 steps from `around`, nearest first.
fn free_cell_beside(world: &World, around: Cell) -> Option<Cell> {
    let sector = world.grid.sector(around);
    let taken: Vec<Cell> = world
        .figures()
        .filter(|(_, f)| !f.is_free())
        .map(|(_, f)| f.cell)
        .collect();
    let mut best: Option<(u32, Cell)> = None;
    for dy in -3i32..=3 {
        for dx in -3i32..=3 {
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(around.x) + dx),
                u16::try_from(i32::from(around.y) + dy),
            ) else {
                continue;
            };
            let c = Cell::new(x, y);
            let d = looting::octile(c, around);
            if !(1..=3).contains(&d)
                || !world.grid.passable(c)
                || world.grid.sector(c) != sector
                || taken.contains(&c)
            {
                continue;
            }
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, c));
            }
        }
    }
    best.map(|b| b.1)
}

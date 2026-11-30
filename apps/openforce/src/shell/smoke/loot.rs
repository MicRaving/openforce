// SPDX-License-Identifier: GPL-3.0-or-later
//! The smoke loot pass.

use super::*;

impl Shell {
    pub(in crate::shell) fn smoke_loot(&mut self) -> R<serde_json::Value> {
        const MAX_TICKS: u32 = 3000;
        if let Some(ui) = self.game.as_deref_mut().and_then(|g| g.ui_mut()) {
            ui.set_auto_loot(true);
        }
        let cwd = std::env::current_dir()
            .map_err(|e| err(ErrorKind::Io, format!("current directory: {e}")))?;
        let root = rundir::run_root(&cwd, self.options.run_dir.as_deref(), "smoke")?;
        std::fs::create_dir_all(&root)
            .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", root.display())))?;
        let cell_json = |c: sf_game::Cell| serde_json::json!([c.x, c.y]);
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "no game to loot in"));
        };
        let hero = game.hero();
        let Some(hero_start) = game.world_ref().figure(hero).map(|f| f.cell) else {
            return Err(err(ErrorKind::Schema, "the hero is gone"));
        };

        // The target: a live monster whose unit has loot rows.
        let target = {
            let world = game.world_ref();
            let Some(catalog) = world.loot.catalog.as_ref() else {
                return Err(err(ErrorKind::Schema, "the loot tables are not loaded"));
            };
            let with_loot: std::collections::BTreeSet<u16> = catalog.units_with_loot().collect();
            let lonely = |index: u16, cell: sf_game::Cell| {
                !world.figures().any(|(i, f)| {
                    i != index
                        && !f.is_free()
                        && !f.has_flag(figure_flags::DEAD)
                        && f.owner == 0
                        && looting::octile(f.cell, cell) < looting::ENEMY_RANGE
                })
            };
            let mut found: Vec<(bool, bool, u32, u16)> = world
                .figures()
                .filter(|(_, f)| {
                    !f.is_free()
                        && f.owner == 0
                        && !f.has_flag(figure_flags::DEAD)
                        && with_loot.contains(&f.unit_id)
                })
                .map(|(i, f)| {
                    let sure = catalog
                        .unit_slots(f.unit_id)
                        .iter()
                        .any(|s| s.first.1 >= 100);
                    (
                        !lonely(i, f.cell),
                        !sure,
                        looting::octile(hero_start, f.cell),
                        i,
                    )
                })
                .collect();
            found.sort_unstable();
            found.first().map(|t| t.3)
        };
        let Some(target) = target else {
            return Err(err(
                ErrorKind::Schema,
                "no monster with a loot table on this map",
            ));
        };
        let (unit, monster_cell) = game
            .world_ref()
            .figure(target)
            .map(|f| (f.unit_id, f.cell))
            .unwrap_or_default();

        // The hero beside it: the nearest free passable cell of the monster's sector two or
        // three steps away.
        let spot = {
            let world = game.world_ref();
            let sector = world.grid.sector(monster_cell);
            let taken: std::collections::BTreeSet<sf_game::Cell> = world
                .figures()
                .filter(|(i, f)| *i != hero && !f.is_free())
                .map(|(_, f)| f.cell)
                .collect();
            let mut best: Option<(u32, sf_game::Cell)> = None;
            for dy in -3i32..=3 {
                for dx in -3i32..=3 {
                    let (Ok(x), Ok(y)) = (
                        u16::try_from(i32::from(monster_cell.x) + dx),
                        u16::try_from(i32::from(monster_cell.y) + dy),
                    ) else {
                        continue;
                    };
                    let c = sf_game::Cell::new(x, y);
                    let d = looting::octile(c, monster_cell);
                    if d < 2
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
        };
        let Some(spot) = spot else {
            return Err(err(ErrorKind::Schema, "no cell beside the monster"));
        };
        {
            let world = game.world_for_script();
            if let Some(h) = world.figure_mut(hero) {
                h.cell = spot;
                h.destination = spot;
            }
            // One hit from death: the monster keeps 1 point of life.
            if let Some(m) = world.figure_mut(target) {
                m.stats.life.used = m.stats.life.base.saturating_sub(1);
            }
            world.order_attack(hero, target);
        }

        let (mut killed, mut loot_flag, mut clicked, mut taken) = (None, None, None, None);
        let mut click_result = serde_json::Value::Null;
        for _ in 0..MAX_TICKS {
            if !self.tick() {
                break;
            }
            let Some(game) = self.game.as_deref_mut() else {
                break;
            };
            let tick = game.tick();
            let flags = game.world_ref().figure(target).map_or(0, |f| f.flags);
            if killed.is_none() && flags & figure_flags::DEAD != 0 {
                killed = Some(tick);
            }
            if loot_flag.is_none() && flags & figure_flags::HAS_LOOT != 0 {
                loot_flag = Some(tick);
                // The click on the corpse, with the original's range and enemy gates.
                clicked = Some(tick);
                click_result = match game.click_corpse(target) {
                    Ok(()) => serde_json::json!("ordered"),
                    Err(why) => serde_json::json!(format!("refused: {why:?}")),
                };
                if click_result != serde_json::json!("ordered") {
                    break;
                }
            }
            if loot_flag.is_some() && taken.is_none() && flags & figure_flags::HAS_LOOT == 0 {
                taken = Some(tick);
            }
            if killed.is_some_and(|k| loot_flag.is_none() && tick > k + 20) {
                // The kill dropped nothing.
                break;
            }
            if taken.is_some_and(|t| tick >= t + 5) {
                break;
            }
        }
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(
                ErrorKind::Schema,
                "the game vanished during the loot pass",
            ));
        };
        if let Some(ui) = game.ui_mut() {
            if !ui.inventory_open() {
                ui.toggle_inventory();
            }
        }
        let path = root.join("inventory.png");
        let frame = game.offscreen(CANVAS_WIDTH, CANVAS_HEIGHT).ok().flatten();
        let shot = match game.capture_hud_png(frame, &path) {
            Ok(()) => Some(path.display().to_string()),
            Err(e) => {
                eprintln!("spellforce: note: cannot write {}: {e}", path.display());
                None
            }
        };
        let game = &*game;
        let ui = game.ui();
        let name = |item: u16| ui.map_or_else(|| item.to_string(), |u| u.item_name(item));
        let owner = game.world_ref().figure(hero).map_or(0, |f| f.owner);
        let loot = &game.world_ref().loot;
        let mut events = Vec::new();
        for e in ui.map(|u| u.loot_log()).unwrap_or_default() {
            events.push(match e {
                sf_game::LootEvent::Coins { owner, copper } => {
                    serde_json::json!({"coins": {"owner": owner, "copper": copper}})
                }
                sf_game::LootEvent::Dropped { corpse, items } => serde_json::json!({
                    "dropped": {"corpse": corpse, "items": items.iter().map(|i| name(*i)).collect::<Vec<_>>()}
                }),
                sf_game::LootEvent::Taken {
                    owner,
                    corpse,
                    items,
                } => serde_json::json!({
                    "taken": {"owner": owner, "corpse": corpse, "items": items.iter().map(|i| name(*i)).collect::<Vec<_>>()}
                }),
            });
        }
        let backpack: Vec<serde_json::Value> = loot
            .inventory(owner)
            .map(|inv| {
                inv.entries
                    .iter()
                    .map(|e| serde_json::json!({"slot": e.slot, "item": e.item, "name": name(e.item), "count": e.count}))
                    .collect()
            })
            .unwrap_or_default();
        let copper = loot.copper(owner);
        let (g, s, c) = sf_game::loot::split_money(copper);
        Ok(serde_json::json!({
            "monster": {"figure": target, "unit": unit, "cell": cell_json(monster_cell)},
            "hero_start": cell_json(hero_start),
            "hero_beside": cell_json(spot),
            "killed_tick": killed,
            "loot_flag_tick": loot_flag,
            "click_tick": clicked,
            "click": click_result,
            "taken_tick": taken,
            "events": events,
            "backpack": backpack,
            "purse": {"copper": copper, "gold": g, "silver": s, "copper_part": c},
            "inventory_png": shot,
        }))
    }
}

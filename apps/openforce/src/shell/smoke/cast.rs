// SPDX-License-Identifier: GPL-3.0-or-later
//! The smoke cast pass.

use super::*;

impl Shell {
    /// The smoke loot pass (LOOT-01): pick a monster with a loot table near the hero (one that
    /// surely drops, with no other enemy close, if there is one), put the hero beside it, leave the
    /// monster one hit from death and order the attack. Once the corpse holds loot the hero
    /// clicks it, as the window's click does, and the pass runs until the loot is taken. Reports
    /// the kill, the drop, the coins, what the backpack and the purse hold and the capture of the
    /// open inventory panel. Deterministic: the sim and the loot stream are seeded.
    pub(in crate::shell) fn smoke_cast(&mut self) -> R<serde_json::Value> {
        const MAX_TICKS: u32 = 1500;
        const MAX_CASTS: usize = 12;
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "no game to cast in"));
        };
        let hero = game.hero();
        let bar = game.hero_spells();
        let Some(&spell) = bar.first() else {
            return Err(err(ErrorKind::Schema, "the hero has no spell"));
        };
        let Some(hero_start) = game.world_ref().figure(hero).map(|f| f.cell) else {
            return Err(err(ErrorKind::Schema, "the hero is gone"));
        };
        // The target: the nearest live monster the hero may cast at.
        let target = {
            let world = game.world_ref();
            world
                .figures()
                .filter(|(i, f)| {
                    *i != hero
                        && !f.is_free()
                        && f.owner == 0
                        && !f.has_flag(figure_flags::DEAD)
                        && world.can_cast(hero, spell, *i).is_ok()
                })
                .min_by_key(|(i, f)| (looting::octile(hero_start, f.cell), *i))
                .map(|(i, f)| (i, f.unit_id, f.cell))
        };
        let Some((target, unit, monster_cell)) = target else {
            return Err(err(ErrorKind::Schema, "no monster to cast at"));
        };
        // The hero eight cells away, within the spell's range, on the monster's sector.
        let spot = {
            let world = game.world_ref();
            let sector = world.grid.sector(monster_cell);
            let mut best: Option<(u32, sf_game::Cell)> = None;
            for dy in -9i32..=9 {
                for dx in -9i32..=9 {
                    let (Ok(x), Ok(y)) = (
                        u16::try_from(i32::from(monster_cell.x) + dx),
                        u16::try_from(i32::from(monster_cell.y) + dy),
                    ) else {
                        continue;
                    };
                    let c = sf_game::Cell::new(x, y);
                    let d = looting::octile(c, monster_cell);
                    let free = !world.figures().any(|(i, f)| i != hero && f.cell == c);
                    if !(6..=9).contains(&d)
                        || !world.grid.passable(c)
                        || world.grid.sector(c) != sector
                        || !free
                    {
                        continue;
                    }
                    let score = d.abs_diff(8);
                    if best.is_none_or(|(b, _)| score < b) {
                        best = Some((score, c));
                    }
                }
            }
            best.map(|b| b.1)
        };
        let Some(spot) = spot else {
            return Err(err(ErrorKind::Schema, "no cell in range of the monster"));
        };
        {
            let world = game.world_for_script();
            if let Some(h) = world.figure_mut(hero) {
                h.cell = spot;
                h.destination = spot;
            }
        }
        // The player selects the avatar before giving it an order (INPUT-01-22): the cast senders
        // walk the selection, so an unselected avatar refuses the cast.
        game.select(Some(hero));
        let vitals = |game: &crate::play::Game| {
            let w = game.world_ref();
            let mana = w.figure(hero).map_or(0, |f| f.stats.mana.current());
            let life = w.figure(target).map_or(0, |f| f.stats.life.current());
            let dead = w
                .figure(target)
                .is_some_and(|f| f.has_flag(figure_flags::DEAD));
            (mana, life, dead)
        };
        let (mana_start, life_start, _) = vitals(game);
        let mut orders = Vec::new();
        let mut killed = None;
        for _ in 0..MAX_TICKS {
            let Some(game) = self.game.as_deref_mut() else {
                break;
            };
            let (_, _, dead) = vitals(game);
            if dead {
                killed.get_or_insert(game.tick());
                break;
            }
            // As a player does: when the hero stands idle, choose the spell on the bar (slot 0)
            // and click the monster with the cast tool.
            let idle = game
                .world_ref()
                .figure(hero)
                .is_some_and(|f| matches!(f.job.id.0, 40 | 42));
            if idle && game.world_ref().recharge_left(hero, spell) == 0 && orders.len() < MAX_CASTS
            {
                game.arm_spell(0);
                let armed = game.armed_spell();
                let result = game.cast_at(target);
                orders.push(serde_json::json!({
                    "tick": game.tick(),
                    "armed": armed,
                    "result": match result {
                        Ok(()) => "ordered".to_string(),
                        Err(why) => format!("{why:?}"),
                    },
                }));
                if result.is_err() {
                    game.disarm();
                    break;
                }
            }
            if !self.tick() {
                break;
            }
        }
        let Some(game) = self.game.as_deref() else {
            return Err(err(ErrorKind::Schema, "the game vanished"));
        };
        let (mana_end, life_end, dead) = vitals(game);
        if dead {
            killed.get_or_insert(game.tick());
        }
        let mut resolved = Vec::new();
        for e in game.ui().map(|u| u.spell_log()).unwrap_or_default() {
            match e {
                sf_game::handlers::GameEvent::ManaPaid { caster, amount } if *caster == hero => {
                    resolved.push(serde_json::json!({"mana_paid": amount}));
                }
                sf_game::handlers::GameEvent::SpellResolved {
                    caster,
                    target: t,
                    spell,
                    resisted,
                    damage,
                } if *caster == hero => {
                    resolved.push(serde_json::json!({
                        "spell": spell, "target": t, "resisted": resisted, "damage": damage
                    }));
                }
                sf_game::handlers::GameEvent::CastRefused { caster, spell } if *caster == hero => {
                    resolved.push(serde_json::json!({"refused": spell}));
                }
                _ => {}
            }
        }
        let report = serde_json::json!({
            "spell": spell,
            "bar": bar,
            "target": target,
            "unit": unit,
            "hero_cell": [spot.x, spot.y],
            "target_cell": [monster_cell.x, monster_cell.y],
            "orders": orders,
            "events": resolved,
            "hero_mana": [mana_start, mana_end],
            "target_life": [life_start, life_end],
            "killed_tick": killed,
        });
        eprintln!("spellforce: cast smoke: {report}");
        Ok(report)
    }
}

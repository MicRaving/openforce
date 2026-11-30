// SPDX-License-Identifier: GPL-3.0-or-later
//! The smoke pass of the M-A L4 feedback features (`--feedback`): the hover health, the selection
//! circle and portrait, the box selection, a fight with bars, numbers and sounds, and the loot
//! window of a corpse and of a chest, each captured as the window shows it. Every click goes
//! through the same input events the live window sends, so it exercises the path a player's
//! mouse takes.

use super::*;
use sf_game::Cell;
use sf_render::marks::Side;

const W: u32 = 1600;
const H: u32 = 900;

/// A passable cell of the same sector as `around`, at least `min` and at most `max` steps from
/// it, not in `avoid`, nearest first.
fn free_cell_near(game: &Game, around: Cell, min: u32, max: u32, avoid: &[Cell]) -> Option<Cell> {
    let world = game.world_ref();
    let sector = world.grid.sector(around);
    let taken: Vec<Cell> = world
        .figures()
        .filter(|(_, f)| !f.is_free())
        .map(|(_, f)| f.cell)
        .collect();
    let mut best: Option<(u32, Cell)> = None;
    let r = i32::try_from(max).unwrap_or(6);
    for dy in -r..=r {
        for dx in -r..=r {
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(around.x) + dx),
                u16::try_from(i32::from(around.y) + dy),
            ) else {
                continue;
            };
            let c = Cell::new(x, y);
            let d = looting::octile(c, around);
            if d < min
                || d > max
                || !world.grid.passable(c)
                || world.grid.sector(c) != sector
                || taken.contains(&c)
                || avoid.contains(&c)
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

/// Every passable cell of the sector of `around` that is `min..=max` steps from it, nearest
/// first.
fn free_cells_near(game: &Game, around: Cell, min: u32, max: u32) -> Vec<Cell> {
    let world = game.world_ref();
    let sector = world.grid.sector(around);
    let mut out = Vec::new();
    let r = i32::try_from(max).unwrap_or(6);
    for dy in -r..=r {
        for dx in -r..=r {
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(around.x) + dx),
                u16::try_from(i32::from(around.y) + dy),
            ) else {
                continue;
            };
            let c = Cell::new(x, y);
            let d = looting::octile(c, around);
            if d >= min && d <= max && world.grid.passable(c) && world.grid.sector(c) == sector {
                out.push((d, y, x));
            }
        }
    }
    out.sort_unstable();
    out.into_iter().map(|(_, y, x)| Cell::new(x, y)).collect()
}

fn teleport(game: &mut Game, slot: u16, to: Cell) {
    if let Some(f) = game.world_for_script().figure_mut(slot) {
        f.cell = to;
        f.destination = to;
    }
}

impl Shell {
    /// Capture the window as the player sees it (the 3D view, the marks, the HUD).
    fn fb_shot(&mut self, root: &Path, name: &str, shots: &mut Vec<String>) {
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

    fn fb_event(&mut self, event: LiveEvent) {
        if let Some(game) = self.game.as_deref_mut() {
            game.event(event, (W, H));
        }
    }

    /// Put the cursor on a figure's body and return where it went.
    fn fb_aim(&mut self, slot: u16) -> Option<(f32, f32)> {
        let game = self.game.as_deref_mut()?;
        // The offscreen render sets the view the projection reads.
        let _ = game.offscreen(W, H);
        let (x, y) = game.screen_of(slot, (W, H))?;
        game.event(LiveEvent::Cursor { x, y }, (W, H));
        Some((x, y))
    }

    fn fb_click(&mut self, button: LiveButton) {
        self.fb_event(LiveEvent::Button {
            button,
            pressed: true,
        });
        self.fb_event(LiveEvent::Button {
            button,
            pressed: false,
        });
    }

    /// A monster whose unit has a sure drop is killed; its corpse is then opened with a right
    /// click at its place on the screen, as the player does it.
    fn fb_corpse(&mut self, root: &Path, shots: &mut Vec<String>) -> R<serde_json::Value> {
        // The opening cutscene (tick 31 on Greyfell) takes over the screen: let it play out.
        for _ in 0..6000 {
            if self
                .game
                .as_deref()
                .is_some_and(|g| g.tick() > 40 && !g.in_cutscene())
            {
                break;
            }
            self.tick();
        }
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "the game vanished"));
        };
        let hero = game.hero();
        let hero_cell = game
            .world_ref()
            .figure(hero)
            .map(|f| f.cell)
            .unwrap_or_default();
        let target = {
            let world = game.world_ref();
            let Some(catalog) = world.loot.catalog.as_ref() else {
                return Err(err(ErrorKind::Schema, "the loot tables are not loaded"));
            };
            let with_loot: std::collections::BTreeSet<u16> = catalog.units_with_loot().collect();
            let mut found: Vec<(bool, u32, u16)> = world
                .figures()
                .filter(|(i, f)| {
                    f.owner == 0
                        && !f.is_free()
                        && !f.has_flag(figure_flags::DEAD)
                        && with_loot.contains(&f.unit_id)
                        && game.can_mark(*i)
                })
                .map(|(i, f)| {
                    let sure = catalog
                        .unit_slots(f.unit_id)
                        .iter()
                        .any(|s| s.first.1 >= 100);
                    (!sure, looting::octile(hero_cell, f.cell), i)
                })
                .collect();
            found.sort_unstable();
            found.first().map(|t| t.2)
        };
        let Some(target) = target else {
            return Ok(serde_json::json!({"error": "no monster with a drop table"}));
        };
        let cell = game
            .world_ref()
            .figure(target)
            .map(|f| f.cell)
            .unwrap_or_default();
        let spot = free_cell_near(game, cell, 2, 3, &[])
            .ok_or_else(|| err(ErrorKind::Schema, "no cell beside the monster"))?;
        teleport(game, hero, spot);
        if let Some(m) = game.world_for_script().figure_mut(target) {
            m.stats.life.used = m.stats.life.base.saturating_sub(1);
        }
        game.world_for_script().order_attack(hero, target);
        game.select(None);
        let mut has_loot = false;
        for n in 0..600 {
            self.tick();
            if n == 150 {
                // The hero's blows did not land in time (a level 1 hero against a tough unit):
                // the finishing blow comes from the world.
                if let Some(game) = self.game.as_deref_mut() {
                    game.world_for_script().deal_damage(hero, target, 500);
                }
            }
            let flags = self
                .game
                .as_deref()
                .and_then(|g| g.world_ref().figure(target).map(|f| f.flags))
                .unwrap_or(0);
            if flags & figure_flags::HAS_LOOT != 0 {
                has_loot = true;
                break;
            }
        }
        if !has_loot {
            let flags = self
                .game
                .as_deref()
                .and_then(|g| g.world_ref().figure(target).map(|f| f.flags));
            return Ok(
                serde_json::json!({"error": "the kill dropped nothing", "target": target, "flags": flags}),
            );
        }
        // The corpse shimmers while it holds loot (LOOT-01-10): a few frames.
        for (n, name) in ["a", "b", "c"].iter().enumerate() {
            for _ in 0..(3 + n * 2) {
                self.tick();
            }
            self.fb_shot(root, &format!("feedback_shimmer_{name}.png"), shots);
        }
        // The hero stands idle beside the corpse; the player right-clicks the body.
        let aimed = self.fb_aim(target);
        self.fb_click(LiveButton::Right);
        let mut opened_after = None;
        for n in 0..200 {
            self.tick();
            if self
                .game
                .as_deref()
                .and_then(Game::ui)
                .is_some_and(GameUi::loot_open)
            {
                opened_after = Some(n);
                break;
            }
        }
        self.fb_shot(root, "feedback_loot_corpse.png", shots);
        // Emptied: the shimmer is gone.
        if let Some(game) = self.game.as_deref_mut() {
            let _ = game.world_for_script().take_loot(hero, target);
        }
        for _ in 0..4 {
            self.tick();
        }
        self.fb_shot(root, "feedback_corpse_emptied.png", shots);
        let items = self
            .game
            .as_deref()
            .map(|g| g.world_ref().loot.corpse_items(target).to_vec())
            .unwrap_or_default();
        Ok(serde_json::json!({
            "target": target,
            "aimed_at": aimed,
            "window_opened_after_ticks": opened_after,
            "items_on_corpse": items,
        }))
    }

    /// A chest opened with a right click from a few steps away: the hero walks up, the window
    /// opens, and one click on the first slot takes its item.
    fn fb_chest(&mut self, root: &Path, shots: &mut Vec<String>) -> R<serde_json::Value> {
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "the game vanished"));
        };
        let hero = game.hero();
        let Some(chests) = game.ui().map(|u| u.chests().to_vec()) else {
            return Ok(serde_json::json!({"error": "no UI"}));
        };
        // The nearest chest to the hero; the hero is put 5 to 8 steps from it, and a start the
        // path planner cannot lead out of (a ledge) is replaced by the next one.
        let here = game
            .world_ref()
            .figure(hero)
            .map(|f| f.cell)
            .unwrap_or_default();
        let mut order: Vec<usize> = (0..chests.len()).collect();
        order.sort_by_key(|i| {
            chests
                .get(*i)
                .map_or(u32::MAX, |c| looting::octile(here, c.cell))
        });
        let Some((index, chest_cell)) = order
            .first()
            .and_then(|i| chests.get(*i).map(|c| (*i, c.cell)))
        else {
            return Ok(serde_json::json!({"error": "no chest on this map"}));
        };
        let anchor = crate::feedback::spread(game.world_ref(), chest_cell, 1)
            .first()
            .copied()
            .unwrap_or(chest_cell);
        let starts = free_cells_near(game, anchor, 5, 8);
        let mut spot = chest_cell;
        let mut at = None;
        let mut opened_after = None;
        for start in starts.iter().step_by(7).take(8) {
            spot = *start;
            if let Some(game) = self.game.as_deref_mut() {
                teleport(game, hero, spot);
            }
            for _ in 0..3 {
                self.tick();
            }
            let _ = self.game.as_deref_mut().map(|g| g.offscreen(W, H));
            at = self
                .game
                .as_deref()
                .and_then(|g| g.chest_screen(index, (W, H)));
            if let Some((x, y)) = at {
                self.fb_event(LiveEvent::Cursor { x, y });
            }
            self.fb_click(LiveButton::Right);
            for n in 0..200 {
                self.tick();
                if self
                    .game
                    .as_deref()
                    .and_then(Game::ui)
                    .is_some_and(GameUi::loot_open)
                {
                    opened_after = Some(n);
                    break;
                }
            }
            if opened_after.is_some() {
                break;
            }
        }
        self.fb_shot(root, "feedback_loot_chest.png", shots);
        let items: Vec<u16> = self
            .game
            .as_deref()
            .and_then(Game::ui)
            .and_then(|u| u.chests().get(index).map(|c| c.items.clone()))
            .unwrap_or_default();
        // One click on the first slot (canvas 31, 189 of the 1024 x 768 layout).
        let slot = (31.0 * W as f32 / 1024.0, 189.0 * H as f32 / 768.0);
        self.fb_event(LiveEvent::Cursor {
            x: slot.0,
            y: slot.1,
        });
        self.fb_click(LiveButton::Left);
        self.fb_shot(root, "feedback_loot_chest_taken.png", shots);
        // The hover ring on the chest, the hero at its side (green) and far off (red).
        for (name, near) in [("green", true), ("red", false)] {
            if let Some(game) = self.game.as_deref_mut() {
                // Beside the chest (within reach) or well off it, never in front of it.
                let to = if near {
                    free_cell_near(game, anchor, 1, 2, &[])
                        .or_else(|| free_cell_near(game, anchor, 0, 3, &[]))
                } else {
                    // Out of the hero's reach, still on the screen (the view follows the hero).
                    free_cell_near(game, anchor, 6, 6, &[])
                        .or_else(|| free_cell_near(game, anchor, 5, 9, &[]))
                };
                game.select(None);
                if let Some(to) = to {
                    teleport(game, hero, to);
                }
            }
            for _ in 0..3 {
                self.tick();
            }
            let _ = self.game.as_deref_mut().map(|g| g.offscreen(W, H));
            if let Some((x, y)) = self
                .game
                .as_deref()
                .and_then(|g| g.chest_screen(index, (W, H)))
            {
                self.fb_event(LiveEvent::Cursor { x, y });
            }
            self.tick();
            self.fb_shot(root, &format!("feedback_chest_ring_{name}.png"), shots);
        }
        let left: Vec<u16> = self
            .game
            .as_deref()
            .and_then(Game::ui)
            .and_then(|u| u.chests().get(index).map(|c| c.items.clone()))
            .unwrap_or_default();
        let owner = self
            .game
            .as_deref()
            .and_then(|g| g.world_ref().figure(hero).map(|f| f.owner))
            .unwrap_or(1);
        let backpack = self
            .game
            .as_deref()
            .and_then(|g| g.world_ref().loot.inventory(owner).map(|i| i.entries.len()))
            .unwrap_or(0);
        Ok(serde_json::json!({
            "chest": index,
            "object": chests.get(index).map(|c| c.object),
            "cell": chests.get(index).map(|c| [c.cell.x, c.cell.y]),
            "aimed": at,
            "hero_start": [spot.x, spot.y],
            "hero_end": self.game.as_deref().and_then(|g| g.world_ref().figure(hero).map(|f| [f.cell.x, f.cell.y])),
            "window_opened_after_ticks": opened_after,
            "items_rolled": items,
            "items_left_after_one_click": left,
            "backpack_entries": backpack,
        }))
    }

    pub(super) fn smoke_feedback(&mut self) -> R<serde_json::Value> {
        let cwd = std::env::current_dir()
            .map_err(|e| err(ErrorKind::Io, format!("current directory: {e}")))?;
        let root = rundir::run_root(&cwd, self.options.run_dir.as_deref(), "smoke")?;
        std::fs::create_dir_all(&root)
            .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", root.display())))?;
        let mut shots = Vec::new();
        let mut report = serde_json::Map::new();
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "no game for the feedback pass"));
        };
        let hero = game.hero();
        let hero_cell = game
            .world_ref()
            .figure(hero)
            .map(|f| f.cell)
            .ok_or_else(|| err(ErrorKind::Schema, "the hero is gone"))?;
        // A hostile live figure with a model near the hero: the beetle of the shots.
        let monster = {
            let world = game.world_ref();
            let me = world.figure(hero);
            world
                .figures()
                .filter(|(i, f)| {
                    *i != hero
                        && !f.is_free()
                        && !f.has_flag(figure_flags::DEAD)
                        && me.is_some_and(|me| looting::is_hostile(world, me, f))
                        && game.can_mark(*i)
                })
                .min_by_key(|(i, f)| (looting::octile(hero_cell, f.cell), *i))
                .map(|(i, f)| (i, f.cell, f.unit_id))
        };
        let Some((monster, monster_cell, monster_unit)) = monster else {
            return Err(err(ErrorKind::Schema, "no hostile figure on this map"));
        };
        report.insert(
            "monster".into(),
            serde_json::json!({"figure": monster, "unit": monster_unit, "cell": [monster_cell.x, monster_cell.y]}),
        );
        // The hero a few steps from it.
        let spot = free_cell_near(game, monster_cell, 5, 9, &[])
            .ok_or_else(|| err(ErrorKind::Schema, "no cell near the monster"))?;
        teleport(game, hero, spot);
        for _ in 0..3 {
            self.tick();
        }

        // 1. Hover: the cursor on the monster shows its marker and health.
        let aimed = self.fb_aim(monster).is_some();
        self.fb_shot(&root, "feedback_hover.png", &mut shots);
        let hovered = self.game.as_deref().and_then(Game::hovered);
        report.insert(
            "hover".into(),
            serde_json::json!({"aimed": aimed, "hovered_is_monster": hovered == Some(monster)}),
        );

        // 1b. Click the monster: its circle, its portrait and its name in the bottom panel.
        self.fb_aim(monster);
        self.fb_click(LiveButton::Left);
        self.fb_shot(&root, "feedback_selected_monster.png", &mut shots);
        report.insert(
            "select_monster".into(),
            serde_json::json!({"selection": self.game.as_deref().map(|g| g.selection().to_vec())}),
        );

        // 2. Click the hero: the circle and the portrait.
        self.fb_aim(hero);
        self.fb_click(LiveButton::Left);
        self.fb_shot(&root, "feedback_selected.png", &mut shots);
        report.insert(
            "select".into(),
            serde_json::json!({"selection": self.game.as_deref().map(|g| g.selection().to_vec())}),
        );

        // 3. A rectangle over the hero and two more own units.
        let (a, b) = {
            let Some(game) = self.game.as_deref_mut() else {
                return Err(err(ErrorKind::Schema, "the game vanished"));
            };
            let world = game.world_ref();
            let mut others: Vec<(u32, u16)> = world
                .figures()
                .filter(|(i, f)| {
                    *i != hero
                        && *i != monster
                        && !f.is_free()
                        && !f.has_flag(figure_flags::DEAD)
                        && f.owner == 0
                        && game.can_mark(*i)
                })
                .map(|(i, f)| (looting::octile(spot, f.cell), i))
                .collect();
            others.sort_unstable();
            let mut pair = others.into_iter().map(|o| o.1);
            (pair.next(), pair.next())
        };
        let (Some(a), Some(b)) = (a, b) else {
            return Err(err(ErrorKind::Schema, "no two figures to box"));
        };
        {
            let Some(game) = self.game.as_deref_mut() else {
                return Err(err(ErrorKind::Schema, "the game vanished"));
            };
            for (n, slot) in [a, b].into_iter().enumerate() {
                let near = free_cell_near(game, spot, 2 + n as u32 * 2, 7, &[])
                    .ok_or_else(|| err(ErrorKind::Schema, "no cell beside the hero"))?;
                teleport(game, slot, near);
                // The player's own units for this pass (they stand where the box is).
                if let Some(f) = game.world_for_script().figure_mut(slot) {
                    f.owner = 1;
                }
            }
        }
        for _ in 0..2 {
            self.tick();
        }
        let _ = self.game.as_deref_mut().map(|g| g.offscreen(W, H));
        let pts: Vec<(f32, f32)> = [hero, a, b]
            .iter()
            .filter_map(|s| self.game.as_deref().and_then(|g| g.screen_of(*s, (W, H))))
            .collect();
        let (x0, y0) = pts
            .iter()
            .fold((f32::MAX, f32::MAX), |m, p| (m.0.min(p.0), m.1.min(p.1)));
        let (x1, y1) = pts
            .iter()
            .fold((f32::MIN, f32::MIN), |m, p| (m.0.max(p.0), m.1.max(p.1)));
        self.fb_event(LiveEvent::Cursor {
            x: x0 - 70.0,
            y: y0 - 90.0,
        });
        self.fb_event(LiveEvent::Button {
            button: LiveButton::Left,
            pressed: true,
        });
        self.fb_event(LiveEvent::Cursor {
            x: x1 + 70.0,
            y: y1 + 70.0,
        });
        self.fb_shot(&root, "feedback_box_drag.png", &mut shots);
        self.fb_event(LiveEvent::Button {
            button: LiveButton::Left,
            pressed: false,
        });
        self.fb_shot(&root, "feedback_box_selected.png", &mut shots);
        report.insert(
            "box".into(),
            serde_json::json!({"expected": [hero, a, b], "selection": self.game.as_deref().map(|g| g.selection().to_vec())}),
        );

        // 4. A fight: the hero and the monster side by side.
        {
            let Some(game) = self.game.as_deref_mut() else {
                return Err(err(ErrorKind::Schema, "the game vanished"));
            };
            let near = free_cell_near(game, monster_cell, 2, 4, &[])
                .ok_or_else(|| err(ErrorKind::Schema, "no cell to fight on"))?;
            teleport(game, hero, near);
            // Strong enough to stand a few blows; the monster too (a long fight is a good shot).
            if let Some(m) = game.world_for_script().figure_mut(monster) {
                m.stats.life.used = 0;
            }
            game.select(Some(monster));
            game.world_for_script().order_attack(hero, monster);
        }
        let played_before = self.battle_played.len();
        let mut fight_shot = false;
        let mut max_floaters = 0usize;
        let mut voices_peak = 0usize;
        for _ in 0..400 {
            self.tick();
            voices_peak = voices_peak.max(self.sound.as_ref().map_or(0, SoundSystem::voice_count));
            let Some(floating) = self.game.as_deref().map(Game::floaters) else {
                break;
            };
            max_floaters = max_floaters.max(floating);
            if !fight_shot && floating > 0 {
                fight_shot = true;
                self.fb_shot(&root, "feedback_fight.png", &mut shots);
            }
            let Some(game) = self.game.as_deref() else {
                break;
            };
            let dead = game
                .world_ref()
                .figure(monster)
                .is_none_or(|f| f.has_flag(figure_flags::DEAD));
            if dead {
                break;
            }
        }
        let played: Vec<String> = self
            .battle_played
            .get(played_before..)
            .unwrap_or_default()
            .to_vec();
        report.insert(
            "fight".into(),
            serde_json::json!({
                "shot": fight_shot,
                "max_floaters": max_floaters,
                "sounds_played": played.len(),
                "sounds": played,
                "cues_known": self.battle_cues.len(),
                "voices_peak": voices_peak,
            }),
        );
        let _ = Side::Own;
        let corpse = self.fb_corpse(&root, &mut shots)?;
        report.insert("corpse".into(), corpse);
        let chest = self.fb_chest(&root, &mut shots)?;
        report.insert("chest".into(), chest);
        report.insert("shots".into(), serde_json::json!(shots));
        Ok(serde_json::Value::Object(report))
    }
}

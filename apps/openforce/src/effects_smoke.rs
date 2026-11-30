// SPDX-License-Identifier: GPL-3.0-or-later
//! The smoke pass of the visual effects (`--effects`, EFFECT-01): frame sequences of the
//! Greyfell effects, captured as the offscreen view draws them.
//!
//! 1. The opening: the monument's glow and the hero's materialisation at the start monument
//!    (ticks 44..120), then Rohen's dematerialisation at the end of the cutscene.
//! 2. Pain and Fire Burst cast by the hero at the nearest monster.
//! 3. The Dark One's freeze of the avatar: the avatar is put next to Dark Rohen (npc 2994), whose
//!    cutscene casts Freeze (spell 280) and sets `IcePack` and the freeze flag on the avatar.
//!
//! Each phase writes `fx_<phase>_<tick>.png` into the run directory and reports what the sim and
//! the scripts published at each shot.

use super::*;
use sf_game::figure::figure_flags;
use sf_game::Cell;

/// The shots' size.
const W: u32 = 1280;
const H: u32 = 960;

impl Shell {
    pub(super) fn effects_shot(
        &mut self,
        root: &std::path::Path,
        name: &str,
        shots: &mut Vec<serde_json::Value>,
    ) {
        let Some(game) = self.game.as_deref_mut() else {
            return;
        };
        let tick = game.tick();
        let records = game.world_ref().visual_effects.len();
        let scripted = game.script().map_or(0, |s| {
            let c = s.cutscene();
            c.effects.values().map(Vec::len).sum::<usize>()
                + c.object_effects.values().map(Vec::len).sum::<usize>()
                + c.world_effects.values().map(Vec::len).sum::<usize>()
        });
        let frame = game.offscreen(W, H).ok().flatten();
        let path = root.join(name);
        match game.capture_window_png(frame, W, H, false, &path) {
            Ok(()) => shots.push(serde_json::json!({
                "file": path.display().to_string(),
                "tick": tick,
                "records": records,
                "script_effects": scripted,
            })),
            Err(e) => eprintln!("spellforce: note: cannot write {}: {e}", path.display()),
        }
    }

    /// The slot of npc `npc` and whether it carries the script effect `name` now.
    fn script_effect_on(&self, npc: u32, name: &str) -> bool {
        let Some(game) = self.game.as_deref() else {
            return false;
        };
        let world = game.world_ref();
        let slot = if npc == 0 {
            Some(game.hero())
        } else {
            world.find_npc(npc)
        };
        let (Some(slot), Some(script)) = (slot, game.script()) else {
            return false;
        };
        script.cutscene().has_effect(slot, name, world.tick)
    }

    pub(super) fn smoke_effects(&mut self) -> R<serde_json::Value> {
        let cwd = std::env::current_dir()
            .map_err(|e| err(ErrorKind::Io, format!("current directory: {e}")))?;
        let root = rundir::run_root(&cwd, self.options.run_dir.as_deref(), "smoke")?;
        std::fs::create_dir_all(&root)
            .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", root.display())))?;

        // `OPENFORCE_FX_PHASES` (e.g. `casts,freeze`) limits the shots to some phases.
        let phases = std::env::var("OPENFORCE_FX_PHASES").unwrap_or_default();
        let wants = |p: &str| phases.is_empty() || phases.split(',').any(|x| x == p);
        // 1. The opening cutscene.
        let mut opening = Vec::new();
        let mut rohen = Vec::new();
        let (mut began, mut ended, mut demat) = (None, None, None);
        for _ in 0..2600 {
            if !self.tick() {
                break;
            }
            let Some(game) = self.game.as_deref() else {
                break;
            };
            let t = game.tick();
            let active = game.in_cutscene();
            if active && began.is_none() {
                began = Some(t);
            }
            if wants("open") && (44..=124).contains(&t) && t % 4 == 0 {
                self.effects_shot(&root, &format!("fx_open_{t:05}.png"), &mut opening);
            }
            if demat.is_none() && self.script_effect_on(3107, "DeMaterialize") {
                demat = Some(t);
            }
            if let Some(d) = demat {
                if wants("rohen") && t <= d + 60 && (t - d) % 3 == 0 {
                    self.effects_shot(&root, &format!("fx_rohen_{t:05}.png"), &mut rohen);
                }
            }
            if began.is_some() && !active {
                ended = Some(t);
                break;
            }
        }

        // 2. Pain and Fire Burst at the nearest monster.
        let casts = self.effects_casts(&root, wants("casts"))?;

        // 3. The Dark One's freeze.
        let freeze = self.effects_freeze(&root, wants("freeze"))?;

        // 4. The spell proof (SPELL-01-T3): four spells no trace recorded.
        let spells = if wants("spells") {
            Some(self.effects_spells(&root, true)?)
        } else {
            None
        };

        Ok(serde_json::json!({
            "opening": {"began": began, "ended": ended, "dematerialize": demat,
                        "shots": opening, "rohen_shots": rohen},
            "casts": casts,
            "freeze": freeze,
            "spells": spells,
        }))
    }

    fn effects_casts(&mut self, root: &std::path::Path, shoot: bool) -> R<serde_json::Value> {
        const PAIN: u16 = 14;
        const FIRE_BURST: u16 = 1;
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "no game to cast in"));
        };
        let hero = game.hero();
        let hero_cell = game
            .world_ref()
            .figure(hero)
            .map_or(Cell::new(0, 0), |f| f.cell);
        {
            let world = game.world_for_script();
            world.set_spellbook(hero, vec![PAIN, FIRE_BURST]);
            world.handlers.no_mana = true;
        }
        let target = {
            let world = game.world_ref();
            world
                .figures()
                .filter(|(i, f)| {
                    *i != hero
                        && !f.is_free()
                        && f.owner == 0
                        && f.unit_id != 0
                        && !f.has_flag(figure_flags::DEAD)
                        && game.has_model(*i)
                        && world.can_cast(hero, PAIN, *i).is_ok()
                })
                .min_by_key(|(i, f)| (looting::octile(hero_cell, f.cell), *i))
                .map(|(i, f)| (i, f.cell))
        };
        let Some((target, at)) = target else {
            return Ok(serde_json::json!({"error": "no monster"}));
        };
        // The hero three to five cells from it on its sector; the monster made a bystander so it does not
        // fight back while the shots are taken.
        let spot = {
            let world = game.world_ref();
            let sector = world.grid.sector(at);
            (3..=5u16)
                .flat_map(|d| [0i32, 1, -1].into_iter().map(move |side| (d, side)))
                .find_map(|(d, side)| {
                    let x = at.x.checked_sub(d)?;
                    let y = u16::try_from(i32::from(at.y) + side).ok()?;
                    let c = Cell::new(x, y);
                    (world.grid.passable(c) && world.grid.sector(c) == sector).then_some(c)
                })
        };
        let Some(spot) = spot else {
            return Ok(serde_json::json!({"error": "no cell by the monster"}));
        };
        {
            let world = game.world_for_script();
            if let Some(h) = world.figure_mut(hero) {
                h.cell = spot;
                h.destination = spot;
            }
            if let Some(m) = world.figure_mut(target) {
                m.flags |= figure_flags::VIP;
                // Enough life for both spells.
                m.stats.life.base = m.stats.life.base.max(200);
            }
        }
        game.set_zoom_step(1);
        let mut out = serde_json::Map::new();
        for (name, spell, ticks) in [("pain", PAIN, 44u32), ("fireburst", FIRE_BURST, 90)] {
            let ordered = self
                .game
                .as_deref_mut()
                .map(|g| g.world_for_script().try_order_cast(hero, spell, target));
            let mut shots = Vec::new();
            let start = self.game.as_deref().map_or(0, Game::tick);
            for k in 0..ticks {
                if !self.tick() {
                    break;
                }
                let every = if k < 50 { 2 } else { 8 };
                if shoot && k % every == 0 {
                    let t = start + u64::from(k) + 1;
                    self.effects_shot(root, &format!("fx_{name}_{t:05}.png"), &mut shots);
                }
            }
            out.insert(
                name.to_string(),
                serde_json::json!({
                    "spell": spell,
                    "ordered": format!("{ordered:?}"),
                    "target": target,
                    "hero_cell": [spot.x, spot.y],
                    "shots": shots,
                }),
            );
        }
        if let Some(g) = self.game.as_deref_mut() {
            let world = g.world_for_script();
            world.handlers.no_mana = false;
            if let Some(m) = world.figure_mut(target) {
                m.flags &= !figure_flags::VIP;
            }
        }
        Ok(serde_json::Value::Object(out))
    }

    fn effects_freeze(&mut self, root: &std::path::Path, shoot: bool) -> R<serde_json::Value> {
        const DARK_ROHEN: u32 = 2994;
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "no game"));
        };
        let hero = game.hero();
        let Some((slot, at)) = game
            .world_ref()
            .find_npc(DARK_ROHEN)
            .and_then(|s| game.world_ref().figure(s).map(|f| (s, f.cell)))
        else {
            return Ok(serde_json::json!({"error": "Dark Rohen is not on the map"}));
        };
        // The avatar six cells from him (the cutscene begins within 20).
        let spot = {
            let world = game.world_ref();
            let sector = world.grid.sector(at);
            (4..=10u16).find_map(|d| {
                let c = Cell::new(at.x.saturating_sub(d), at.y);
                (world.grid.passable(c) && world.grid.sector(c) == sector).then_some(c)
            })
        };
        if let Some(spot) = spot {
            let world = game.world_for_script();
            if let Some(h) = world.figure_mut(hero) {
                h.cell = spot;
                h.destination = spot;
            }
        }
        game.set_zoom_step(1);
        let mut shots = Vec::new();
        let (mut began, mut ended) = (None, None);
        // Each stretch the avatar is frozen: (from, to); `held` is the current one's start and cell.
        let mut spans: Vec<(u64, u64)> = Vec::new();
        let mut held: Option<(u64, Cell)> = None;
        let mut moved_while_frozen = false;
        for _ in 0..1600 {
            if !self.tick() {
                break;
            }
            let Some(game) = self.game.as_deref_mut() else {
                break;
            };
            let t = game.tick();
            let active = game.in_cutscene();
            if active && began.is_none() {
                began = Some(t);
            }
            let (is_frozen, cell) = game
                .world_ref()
                .figure(hero)
                .map_or((false, Cell::new(0, 0)), |f| {
                    (f.has_flag(figure_flags::FREEZED), f.cell)
                });
            match (is_frozen, held) {
                (true, None) => {
                    held = Some((t, cell));
                    // A walk order while frozen: the avatar must not move.
                    game.world_for_script()
                        .order_walk(hero, Cell::new(cell.x + 3, cell.y), true);
                }
                (true, Some((_, at))) => moved_while_frozen |= at != cell,
                (false, Some((from, _))) => {
                    spans.push((from, t));
                    held = None;
                }
                (false, None) => {}
            }
            if let Some(b) = began {
                let k = t - b;
                let take = (k <= 200 && k % 8 == 0) || (k > 200 && k % 40 == 0);
                if shoot && take {
                    self.effects_shot(root, &format!("fx_freeze_{t:05}.png"), &mut shots);
                }
                if !active {
                    ended = Some(t);
                    break;
                }
            }
        }
        Ok(serde_json::json!({
            "dark_rohen": {"slot": slot, "cell": [at.x, at.y]},
            "began": began, "ended": ended, "frozen_spans": spans,
            "moved_while_frozen": moved_while_frozen,
            "shots": shots,
        }))
    }
}

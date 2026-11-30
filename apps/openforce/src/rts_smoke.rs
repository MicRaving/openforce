// SPDX-License-Identifier: GPL-3.0-or-later
//! The smoke pass of the RTS part (`--rts`, RTS-01): the hero walks to Greyfell's human monument
//! and claims it, the monument makes workers, half cut trees and half crush stones for some
//! minutes, a woodcutter's hut is placed from its plan and built. Reports the goods once a minute
//! and captures the RTS panel for the monument, the workers, the placement and the building.

use super::*;
use sf_game::rts::{good, Resource, RtsEvent};
use sf_game::Cell;
use sf_ui::rtspanel::RtsAction;

const W: u32 = 1920;
const H: u32 = 1080;
/// Greyfell's human monument (T-001: claimed at tick ~6510).
const MONUMENT: Cell = Cell::new(194, 293);
/// How many workers the monument makes (T-001: seven at the first click burst).
const WORKERS: usize = 7;
/// How long they gather before the hut is placed.
const GATHER_MINUTES: u32 = 6;
/// The woodcutter's hut.
const HUT: u8 = 4;

impl Shell {
    fn rts_shot(&mut self, root: &Path, name: &str, shots: &mut Vec<String>) {
        let Some(game) = self.game.as_deref_mut() else {
            return;
        };
        // The panel follows the selection on the tick; draw it once more before the capture.
        game.refresh_rts();
        let frame = game.offscreen(W, H).ok().flatten();
        let path = root.join(name);
        match game.capture_window_png(frame, W, H, false, &path) {
            Ok(()) => shots.push(path.display().to_string()),
            Err(e) => eprintln!("spellforce: note: cannot write {}: {e}", path.display()),
        }
    }

    /// A capture with the pointer over command button `i`: its tooltip (UI-01-44).
    fn rts_tip_shot(&mut self, root: &Path, name: &str, i: usize, shots: &mut Vec<String>) {
        let Some(game) = self.game.as_deref_mut() else {
            return;
        };
        let (x, y, bw, bh) = sf_ui::rtspanel::button_area(i);
        let at = (
            (x + bw as i32 / 2) as f32 * W as f32 / CANVAS_WIDTH as f32,
            (y + bh as i32 / 2) as f32 * H as f32 / CANVAS_HEIGHT as f32,
        );
        if let Some(ui) = game.ui_mut() {
            ui.pointer_move((W, H), Some(at));
        }
        self.rts_shot(root, name, shots);
        if let Some(ui) = self.game.as_deref_mut().and_then(|g| g.ui_mut()) {
            ui.pointer_move((W, H), None);
        }
    }

    /// A left click on a ground cell through the window's own event path, at the reference size.
    fn rts_click(&mut self, cell: Cell) -> Option<(f32, f32)> {
        let viewport = (CANVAS_WIDTH, CANVAS_HEIGHT);
        let game = self.game.as_deref_mut()?;
        // The view as a frame would set it (centred on the hero).
        let _ = game.offscreen(64, 48);
        let at = game.screen_of_cell(cell, viewport)?;
        self.event(LiveEvent::Cursor { x: at.0, y: at.1 }, viewport);
        for pressed in [true, false] {
            self.event(
                LiveEvent::Button {
                    button: LiveButton::Left,
                    pressed,
                },
                viewport,
            );
        }
        Some(at)
    }

    fn rts_goods(&self) -> serde_json::Value {
        let Some(game) = self.game.as_deref() else {
            return serde_json::Value::Null;
        };
        let w = game.world_ref();
        let s = w.rts.stocks.get(1);
        serde_json::json!({
            "tick": w.tick,
            "wood": s.amount(0, good::WOOD),
            "stone": s.amount(0, good::STONE),
            "iron": s.amount(0, good::IRON),
            "food": s.amount(0, good::FOOD),
        })
    }

    pub(super) fn smoke_rts(&mut self) -> R<serde_json::Value> {
        let cwd = std::env::current_dir()
            .map_err(|e| err(ErrorKind::Io, format!("current directory: {e}")))?;
        let root = rundir::run_root(&cwd, self.options.run_dir.as_deref(), "smoke")?;
        std::fs::create_dir_all(&root)
            .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", root.display())))?;
        let mut shots = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "no game for the RTS pass"));
        };
        let Some(monument) = game.world_ref().rts.monument_at(MONUMENT) else {
            return Err(err(
                ErrorKind::Schema,
                "Greyfell's human monument is not in the world",
            ));
        };
        let hero = game.hero();
        let start = game.tick();

        // 1. The hero walks to the monument and claims it.
        game.order_claim(monument);
        let mut claimed_at = None;
        for _ in 0..4000 {
            if !self.tick() {
                break;
            }
            let Some(game) = self.game.as_deref_mut() else {
                break;
            };
            let events = game.world_for_script().rts.take_events();
            if events.iter().any(|e| matches!(e, RtsEvent::Claimed { .. })) {
                claimed_at = Some(game.tick());
                break;
            }
            // A walk that stalls (a fight on the way) is renewed.
            let idle = game
                .world_ref()
                .figure(hero)
                .is_some_and(|f| f.job.id.0 == 42);
            if idle && game.tick() % 50 == 0 {
                game.order_claim(monument);
            }
        }
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "the game ended"));
        };
        if claimed_at.is_none() {
            // The walk did not get there (fights, a blocked way): stand the hero beside it.
            notes.push("the hero did not reach the monument; placed beside it".into());
            let spot = game.world_ref().stand_near(hero, MONUMENT);
            if let Some(f) = game.world_for_script().figure_mut(hero) {
                f.cell = spot;
                f.destination = spot;
            }
            match game.world_for_script().claim_monument(1, monument) {
                Ok(()) => claimed_at = Some(game.tick()),
                Err(e) => notes.push(format!("claim refused: {e:?}")),
            }
        }
        let hero_at = game.world_ref().figure(hero).map(|f| [f.cell.x, f.cell.y]);

        // 2. The monument selected by a left click on it through the window's event path, its
        //    panel, then seven workers.
        let clicked = self.rts_click(MONUMENT);
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "the game ended"));
        };
        let monument_clicked = game.rts_selected().0 == Some(monument);
        if !monument_clicked {
            notes.push(format!(
                "the click at {clicked:?} did not select the monument"
            ));
        }
        game.select_monument(Some(monument));
        self.rts_shot(&root, "rts_monument.png", &mut shots);
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "the game ended"));
        };
        for _ in 0..WORKERS {
            game.rts_action(RtsAction::QueueWorker);
        }
        self.rts_shot(&root, "rts_monument_queue.png", &mut shots);
        let queued_at = self.game.as_deref().map_or(0, Game::tick);
        let mut produced = Vec::new();
        for _ in 0..600 {
            if !self.tick() {
                break;
            }
            let Some(game) = self.game.as_deref_mut() else {
                break;
            };
            for e in game.world_for_script().rts.take_events() {
                if let RtsEvent::Produced { figure, .. } = e {
                    produced.push((figure, game.tick() - queued_at));
                }
            }
            if produced.len() >= WORKERS {
                break;
            }
        }
        let workers: Vec<u16> = produced.iter().map(|(f, _)| *f).collect();

        // 3. The workers selected: their plans; half to the trees, half to the stones.
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "the game ended"));
        };
        game.select_monument(None);
        game.select_many(workers.clone());
        self.rts_shot(&root, "rts_workers.png", &mut shots);
        self.rts_tip_shot(&root, "tip_rts_building_plan.png", 0, &mut shots);
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "the game ended"));
        };
        let nearest = |w: &sf_game::World, kind: Resource| {
            w.rts
                .objects
                .resources
                .iter()
                .filter(|(_, o)| Resource::of_type(o.kind) == Some(kind))
                .min_by_key(|(_, o)| sf_game::buildings::engine_distance(o.cell, MONUMENT))
                .map(|(i, o)| (*i, o.cell))
        };
        let tree = nearest(game.world_ref(), Resource::Tree);
        let stone = nearest(game.world_ref(), Resource::Stone);
        for (k, w) in workers.iter().enumerate() {
            let target = if k % 2 == 0 { tree } else { stone };
            if let Some((object, _)) = target {
                game.world_for_script().order_gather(*w, object);
            }
        }
        let mut goods = vec![self.rts_goods()];
        for _ in 0..GATHER_MINUTES {
            for _ in 0..600 {
                if !self.tick() {
                    break;
                }
            }
            goods.push(self.rts_goods());
        }

        // 4. The hut's plan chosen and placed by the monument; the gatherers build it.
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "the game ended"));
        };
        game.select_many(workers.clone());
        game.rts_action(RtsAction::Place(HUT));
        self.rts_shot(&root, "rts_placing.png", &mut shots);
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "the game ended"));
        };
        let mut site = None;
        'find: for r in 4..20i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    let at = Cell::new(
                        (i32::from(MONUMENT.x) + dx) as u16,
                        (i32::from(MONUMENT.y) - 12 + dy) as u16,
                    );
                    if game.world_ref().site_free(HUT, at, 0) {
                        site = Some(at);
                        break 'find;
                    }
                }
            }
        }
        let placed_ok = site.is_some_and(|at| game.place_chosen(at));
        // The captures centre on the hero: it walks over to watch the building go up.
        if let Some(at) = site {
            let spot = game
                .world_ref()
                .stand_near(hero, Cell::new(at.x + 6, at.y + 6));
            game.world_for_script().order_walk(hero, spot, true);
        }
        let building = game
            .world_ref()
            .rts
            .records
            .iter()
            .filter(|(_, r)| r.owner == 1 && r.kind == HUT)
            .map(|(i, _)| *i)
            .max();
        let placed_at = game.tick();
        let mut completed_at = None;
        for _ in 0..3000 {
            if !self.tick() {
                break;
            }
            let Some(game) = self.game.as_deref() else {
                break;
            };
            if building
                .and_then(|b| game.world_ref().rts.records.get(&b))
                .is_some_and(|r| r.is_complete())
            {
                completed_at = Some(game.tick());
                break;
            }
            if game.tick() == placed_at + 60 {
                // Half-built: the building selected, its progress.
                if let Some(g) = self.game.as_deref_mut() {
                    g.select_building(building);
                }
                self.rts_shot(&root, "rts_building_site.png", &mut shots);
            }
        }
        for _ in 0..600 {
            if !self.tick() {
                break;
            }
        }
        goods.push(self.rts_goods());
        // The building selected by a left click on it.
        let anchor = building.and_then(|b| {
            self.game
                .as_deref()
                .and_then(|g| g.world_ref().rts.records.get(&b).map(|r| r.cell))
        });
        let mut building_clicked = false;
        if let Some(at) = anchor {
            let clicked = self.rts_click(at);
            building_clicked = self
                .game
                .as_deref()
                .is_some_and(|g| g.rts_selected().1 == building);
            if !building_clicked {
                notes.push(format!(
                    "the click at {clicked:?} did not select the building"
                ));
                if let Some(g) = self.game.as_deref_mut() {
                    g.select_building(building);
                }
            }
        }
        self.rts_shot(&root, "rts_building.png", &mut shots);
        let game = self.game.as_deref();
        let record = game.and_then(|g| building.and_then(|b| g.world_ref().rts.records.get(&b)));
        Ok(serde_json::json!({
            "monument": monument,
            "claimed_at": claimed_at.map(|t| t - start),
            "hero_at_claim": hero_at,
            "workers_out_after": produced.iter().map(|(_, t)| t).collect::<Vec<_>>(),
            "goods": goods,
            "site": site.map(|c| [c.x, c.y]),
            "placed": placed_ok,
            "building": building,
            "built_in_ticks": completed_at.map(|t| t - placed_at),
            "building_workers": record.map(|r| r.workers),
            "building_life": record.map(|r| [r.health, r.life_max]),
            "monument_clicked": monument_clicked,
            "building_clicked": building_clicked,
            "shots": shots,
            "notes": notes,
        }))
    }
}

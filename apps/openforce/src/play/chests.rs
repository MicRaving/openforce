// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpses and chests: looting orders and the chest hover box.

use super::*;
use sf_game::Command;

/// The half side and the height of a chest's hover box, world units (draft).
pub(super) const CHEST_BOX_HALF: f32 = 0.5;

pub(super) const CHEST_BOX_HEIGHT: f32 = 1.1;

/// How long the hero may walk to a chest before the order is given up (ticks).
pub(super) const CHEST_WALK_TICKS: u64 = 600;

impl Game {
    /// A click on a corpse with loot (the figure-loot behaviour, LOOT-01-7): when the original
    /// would allow it, order the hero to take the loot, else say why not.
    pub fn click_corpse(&mut self, corpse: u16) -> Result<(), looting::Refusal> {
        self.corpse_order = None;
        match looting::check(&self.world, self.hero, corpse) {
            // Any live figure of the player within the reach loots at once, nothing walks
            // (LOOT-01-17).
            Ok(()) => {
                let figure =
                    looting::looter_for(&self.world, self.hero, corpse).unwrap_or(self.hero);
                self.queue(Command::LootNow { figure, corpse });
                Ok(())
            }
            // None of the player's figures is in reach: the nearest SELECTED figure walks up and
            // the loot opens on its arrival (LOOT-01-20, owner 2026-11-22, O5-28), the chest's
            // shape (`click_chest`). An enemy near the corpse refuses the click up front.
            Err(looting::Refusal::TooFar) => self.walk_to_corpse(corpse),
            Err(why) => {
                self.notice(looting::refusal_text(why));
                Err(why)
            }
        }
    }

    /// The nearest selected figure (`order_group`, INPUT-01-03/04) walks to a corpse out of every
    /// own figure's reach; [`Self::corpse_walk`] opens the loot when it gets there. With no
    /// selection the "too far" notice stays.
    fn walk_to_corpse(&mut self, corpse: u16) -> Result<(), looting::Refusal> {
        use looting::Refusal;
        let Some(cell) = self.figure(corpse).map(|f| f.cell) else {
            return Err(Refusal::NoLoot);
        };
        if looting::enemies_near(&self.world, self.hero, corpse) {
            self.notice(looting::refusal_text(Refusal::EnemiesNear));
            return Err(Refusal::EnemiesNear);
        }
        let walker = self
            .order_group()
            .into_iter()
            .filter_map(|s| Some((s, self.figure(s)?.cell)))
            .min_by_key(|(s, at)| (looting::octile(*at, cell), *s))
            .map(|(s, _)| s);
        let Some(walker) = walker else {
            self.notice(looting::refusal_text(Refusal::TooFar));
            return Err(Refusal::TooFar);
        };
        let spot = feedback::spread(&self.world, cell, 1)
            .first()
            .copied()
            .unwrap_or(cell);
        self.queue(Command::Walk {
            figure: walker,
            to: spot,
            run: true,
        });
        self.corpse_order = Some((corpse, self.sim_tick() + CHEST_WALK_TICKS, walker));
        Ok(())
    }

    /// The walk to a corpse ends: the loot opens for the walker on arrival (within
    /// [`looting::CHEST_REACH`] steps, the chest's arrival), given up after a while or when the
    /// corpse or the walker is gone. An enemy that came near on the way refuses the opening.
    pub(super) fn corpse_walk(&mut self) {
        let Some((corpse, deadline, walker)) = self.corpse_order else {
            return;
        };
        let at = self
            .figure(corpse)
            .filter(|f| {
                f.has_flag(sf_game::figure::figure_flags::DEAD)
                    && f.has_flag(sf_game::figure::figure_flags::HAS_LOOT)
            })
            .map(|f| f.cell);
        let here = self
            .figure(walker)
            .filter(|f| !f.has_flag(sf_game::figure::figure_flags::DEAD))
            .map(|f| f.cell);
        match (at, here) {
            (Some(at), Some(here)) if looting::octile(here, at) < looting::CHEST_REACH => {
                self.corpse_order = None;
                match looting::check(&self.world, self.hero, corpse) {
                    Ok(()) => self.queue(Command::LootNow {
                        figure: walker,
                        corpse,
                    }),
                    Err(looting::Refusal::NoLoot) => {}
                    Err(why) => self.notice(looting::refusal_text(why)),
                }
            }
            (Some(_), Some(_)) if self.sim_tick() < deadline => {}
            _ => self.corpse_order = None,
        }
    }

    /// The map's chests, for the shell to hand over after the UI is attached.
    pub fn set_chests(&mut self, chests: Vec<looting::Chest>) {
        self.chest_boxes = chests.iter().map(|c| self.drawn_chest_box(c)).collect();
        if let Some(ui) = self.ui.as_mut() {
            ui.set_chests(chests);
        }
    }

    /// Whether a chest still holds something: the world's loot store decides (a chest is rolled
    /// when the map is built). An emptied chest is no object: not picked, hovered or opened. A
    /// chest not rolled yet (no loot tables) stays an object.
    pub(super) fn chest_has_loot(&self, chest: &looting::Chest) -> bool {
        self.world
            .loot
            .chest_items(chest.handle)
            .is_none_or(|items| !items.is_empty())
    }

    /// The bounds of the chest's drawn mesh in game space (min, max): the mesh's own box carried
    /// through the node's transform (the object's place and turn), so the hit volume and the ring
    /// are where the model stands.
    fn drawn_chest_box(&self, chest: &looting::Chest) -> Option<([f32; 3], [f32; 3])> {
        let label = sf_render::objects::object_label(chest.object, chest.cell);
        let node = self.live.scene.nodes.iter().find(|n| n.label == label)?;
        let (lo, hi) = self.live.scene.meshes.get(node.mesh)?.bounds()?;
        let (mut min, mut max) = (
            Vec3::new(f32::MAX, f32::MAX, f32::MAX),
            Vec3::new(f32::MIN, f32::MIN, f32::MIN),
        );
        for corner in 0..8u8 {
            let p = Vec3::new(
                if corner & 1 == 0 { lo.x } else { hi.x },
                if corner & 2 == 0 { lo.y } else { hi.y },
                if corner & 4 == 0 { lo.z } else { hi.z },
            );
            let w = node.transform.transform_point(p);
            // Renderer x is game x, renderer z is game y, renderer y is up.
            let game = Vec3::new(w.x, w.z, w.y);
            min = min.min(game);
            max = max.max(game);
        }
        (min.x < max.x).then_some(([min.x, min.y, min.z], [max.x, max.y, max.z]))
    }
    /// The chest the ray through a window pixel meets first, whatever else it meets (the orders'
    /// pick: a right click). An empty chest is not picked (its hover box and its click are gone
    /// with its loot).
    pub(super) fn chest_under(&self, at: (f32, f32), viewport: (u32, u32)) -> Option<usize> {
        match pickrule::nearest(&self.chest_hits(at, viewport))?.what {
            pickrule::Picked::Chest(i) => Some(i),
            _ => None,
        }
    }

    /// The chest's hit volume and ring place: the bounds of its drawn mesh in game space
    /// ([`Game::set_chests`]); a chest whose mesh the scene does not hold keeps a plain box on
    /// its cell.
    pub(super) fn chest_box(&self, index: usize, cell: Cell) -> ([f32; 3], [f32; 3]) {
        use sf_render::std_camera::CELL_SIZE;
        self.chest_boxes
            .get(index)
            .copied()
            .flatten()
            .unwrap_or_else(|| {
                let (x, y) = (f32::from(cell.x) * CELL_SIZE, f32::from(cell.y) * CELL_SIZE);
                let ground = self.live.heights.world_height(x, y);
                (
                    [x - CHEST_BOX_HALF, y - CHEST_BOX_HALF, ground],
                    [
                        x + CHEST_BOX_HALF,
                        y + CHEST_BOX_HALF,
                        ground + CHEST_BOX_HEIGHT,
                    ],
                )
            })
    }
    /// Whether the chest's lid has opened (SCRIPT-02-13): the scenario's window proof.
    pub fn lid_open(&self, cell: Cell) -> bool {
        self.live.lid_open(cell)
    }

    /// Make a chest read as "rolled nothing at load" (SCRIPT-02-13, item 3): its store is empty
    /// **and** it was never seen holding loot, so its lid must stay shut. The harness fixture for
    /// the load-state rule.
    pub fn cold_empty_chest(&mut self, handle: u16) {
        self.world.loot.set_chest_items(handle, Vec::new());
        self.sync.forget_chest_loot(handle);
    }

    /// Whether the pick at the chest's **own** place on the screen returns that chest: the
    /// exactly-what-a-click-does test (the scenario harness reads it, `chests` probe).
    pub fn chest_clickable(&self, index: usize, viewport: (u32, u32)) -> bool {
        let Some(at) = self.chest_screen(index, viewport) else {
            return false;
        };
        self.chest_under(at, viewport) == Some(index)
    }

    /// Where a chest is on a window of `viewport` pixels.
    pub fn chest_screen(&self, index: usize, viewport: (u32, u32)) -> Option<(f32, f32)> {
        let c = self.ui.as_ref()?.chests().get(index)?;
        let (min, max) = self.chest_box(index, c.cell);
        let middle = Vec3::new(
            (min[0] + max[0]) * 0.5,
            (min[1] + max[1]) * 0.5,
            (min[2] + max[2]) * 0.5,
        );
        self.view.project(middle, viewport.0, viewport.1)
    }

    /// A click on a chest: open it when the hero is within [`looting::CHEST_REACH`], else walk
    /// up to it first and open it on arrival (draft: LOOT-01-9).
    pub fn click_chest(&mut self, index: usize) {
        let Some(cell) = self
            .ui
            .as_ref()
            .and_then(|ui| ui.chests().get(index).map(|c| c.cell))
        else {
            return;
        };
        // A chest whose script holds a dialog (Liannon's locked chest n2494) is talked to, like
        // any scripted object (INPUT-01-07); its script drops the dialog once the chest is
        // unlocked, and only then does a click loot it.
        if let Some(object) = self.chest_dialog_object(index) {
            eprintln!("spellforce: hero talks to chest object {object}");
            self.ui_sound(sf_sound::UiCue::TalkSuccess);
            self.chest_order = None;
            self.queue(Command::TalkObject {
                figure: self.hero,
                object,
            });
            return;
        }
        eprintln!(
            "spellforce: hero goes to the chest at ({}, {})",
            cell.x, cell.y
        );
        // The corpse rule: an enemy near the chest refuses the click, out of reach or not.
        if looting::enemies_near_cell(&self.world, self.hero, cell) {
            self.chest_order = None;
            self.ui_sound(sf_sound::UiCue::LootFailed);
            self.notice(looting::refusal_text(looting::Refusal::EnemiesNear));
            return;
        }
        // Any live figure of the player within reach opens it, the avatar selected or not
        // (the corpse rule, LOOT-01-17; O5-28).
        if looting::chest_taker(&self.world, self.hero, cell).is_some() {
            self.chest_order = None;
            self.ui_sound(sf_sound::UiCue::LootSuccess);
            let hero = self.hero;
            if let Some(ui) = self.ui.as_mut() {
                ui.open_chest(&self.world, hero, index);
            }
            self.drain_ui_commands();
            return;
        }
        // Out of every figure's reach: the nearest SELECTED figure walks up (the selection is
        // what an order goes to, INPUT-01-03/04), the avatar only when it is the selected one.
        let walker = self
            .order_group()
            .into_iter()
            .filter_map(|s| Some((s, self.figure(s)?.cell)))
            .min_by_key(|(s, at)| (looting::octile(*at, cell), *s))
            .map(|(s, _)| s);
        let Some(walker) = walker else {
            self.chest_order = None;
            self.ui_sound(sf_sound::UiCue::LootFailed);
            self.notice(looting::refusal_text(looting::Refusal::TooFar));
            return;
        };
        self.ui_sound(sf_sound::UiCue::LootSuccess);
        let spot = feedback::spread(&self.world, cell, 1)
            .first()
            .copied()
            .unwrap_or(cell);
        self.queue(Command::Walk {
            figure: walker,
            to: spot,
            run: true,
        });
        self.chest_order = Some((index, self.sim_tick() + CHEST_WALK_TICKS, walker));
    }

    /// The walk to a chest ends: open it on arrival, give up after a while.
    pub(super) fn chest_walk(&mut self) {
        let Some((index, deadline, walker)) = self.chest_order else {
            return;
        };
        let cell = self
            .ui
            .as_ref()
            .and_then(|ui| ui.chests().get(index).map(|c| c.cell));
        let here = self
            .figure(walker)
            .filter(|f| !f.has_flag(sf_game::figure::figure_flags::DEAD))
            .map(|f| f.cell);
        match (cell, here) {
            (Some(cell), Some(here)) if looting::octile(here, cell) < looting::CHEST_REACH => {
                self.chest_order = None;
                // An enemy that came near while the hero walked refuses the opening.
                if looting::enemies_near_cell(&self.world, self.hero, cell) {
                    self.notice(looting::refusal_text(looting::Refusal::EnemiesNear));
                    return;
                }
                let hero = self.hero;
                if let Some(ui) = self.ui.as_mut() {
                    ui.open_chest(&self.world, hero, index);
                }
            }
            (Some(_), Some(_)) if self.sim_tick() < deadline => {}
            _ => self.chest_order = None,
        }
    }

    /// The map object of chest `index` when it still has a dialog the player can open.
    pub fn chest_dialog_object(&self, index: usize) -> Option<u16> {
        let c = self.ui.as_ref()?.chests().get(index)?;
        let o = self.world.map_objects.object_at_kind(c.cell, c.object)?;
        self.world.talk_object(o.id).map(|o| o.id)
    }

    /// The chest under the pointer, when no figure is (a click there opens it, see `select_at`).
    pub(super) fn hovered_chest(&self, viewport: (u32, u32)) -> Option<usize> {
        if self.hover.is_some() || self.right.is_some() || self.middle_down || self.in_cutscene() {
            return None;
        }
        if self.ui.as_ref().is_some_and(GameUi::pointer_over_ui) {
            return None;
        }
        match self.select_pick(self.cursor?, viewport)? {
            pickrule::Picked::Chest(i) => Some(i),
            _ => None,
        }
    }
}

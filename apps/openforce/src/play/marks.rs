// SPDX-License-Identifier: GPL-3.0-or-later
//! The overlay on the figures: hover marks, health bars, damage numbers and battle cues.

use super::*;

/// The HUD face the damage numbers are set in: the plain face the HUD's labels use (draft).
pub(super) const FLOATER_FACE: u8 = 6;

/// The ring around a world object (a monument, deposit or portal): the original's mouse-over
/// effect, radius `max(1, select size) * 0.5` (0x00887F30; the size comes from
/// `sql_object.lua`/`object_resource_init.lua`, [`sf_render::objects::select_ring_radius`]).
fn object_circle(kind: u16, cell: Cell, hover: bool) -> sf_render::marks::Circle {
    use sf_render::std_camera::CELL_SIZE;
    sf_render::marks::Circle {
        at: [f32::from(cell.x) * CELL_SIZE, f32::from(cell.y) * CELL_SIZE],
        radius: sf_render::objects::select_ring_radius(kind),
        side: sf_render::marks::Side::Object,
        hover,
    }
}

impl Game {
    /// The spot every ring and bar of a building stands at, game x/y: the entry position of
    /// 0x0086E740/0x0086ED90 - the anchor cell plus the type's rotation centre turned by the
    /// building's angle, times 1.4 - which is where the drawn mesh's origin stands
    /// ([`sf_render::objects::building_ring_centre`]; the owner's `two_circles` and
    /// `detached_circle`: a centre read off the mesh's lowest vertices, or off the footprint,
    /// can sit beside the building).
    pub(super) fn building_ring_at(&self, kind: u8, cell: sf_game::Cell, angle: u16) -> [f32; 2] {
        sf_render::objects::building_ring_centre(&self.world, kind, cell, angle)
    }

    /// Which side a figure is on, for the colour of its marks.
    pub(super) fn side_of(&self, f: &Figure) -> sf_render::marks::Side {
        use sf_render::marks::Side;
        let Some(hero) = self.figure(self.hero) else {
            return Side::Object;
        };
        if f.owner == hero.owner && f.job.task == sf_game::figure::KIND_PET {
            // A summon (creation task 12, SPELL-01-27) is its caster's creature but not the
            // player's to command: the original dresses it like the messenger on Greyfell, a
            // friendly figure of the player's side, so its circle is the friendly blue
            // (`kUi_csFacAllied` 0x63C6FF), not the player's own green (the owner, 2026-11-20:
            // "summons are friendly, NON-controllable units with the follower AI, like the
            // messenger on Greyfell (blue selection circle)"). The relation the engine reads for
            // it is its master's (0x006DA2C0 through 0x0069B230, SPELL-01-27), never "own".
            return Side::Object;
        }
        if f.owner == hero.owner {
            Side::Own
        } else if looting::is_hostile(&self.world, hero, f) {
            Side::Hostile
        } else {
            // Another owner's figure that is not hostile is category 11, blue (0x009A1D80,
            // UI-01-294).
            Side::Object
        }
    }

    /// Which side a figure's marks are drawn for - the selection circle's colour (the summon test
    /// reads it; [`Game::side_of`]).
    #[cfg(test)]
    pub fn figure_side(&self, slot: u16) -> Option<sf_render::marks::Side> {
        self.figure(slot).map(|f| self.side_of(f))
    }

    /// The ring category of a monument or bindstone under the pointer or selected: category 9,
    /// the steady blue of the `Selectable` cursor behaviour (`0x00A3AA30` answers 9 for a map
    /// object, `0x00A3B4F0` accepts of the map objects only a monument; UI-01-R26-rings29-1,
    /// UI-01-294). The owner's own stone keeps the blue (owner 2026-12-06: "Claimed monuments
    /// and bindstones should still have their blue circle"): its ring is the pointer's, not the
    /// selection list's own-monument category 1 (`0x009A1D80`, whose green we do not draw here).
    /// A stone an owner the player is hostile to holds takes category 5.
    pub(super) fn side_of_monument(&self, owner: u16) -> sf_render::marks::Side {
        use sf_render::marks::Side;
        if owner == 0 {
            return Side::Monument;
        }
        let hero_owner = self.figure(self.hero).map(|f| f.owner);
        if Some(owner) == hero_owner {
            return Side::Monument;
        }
        let race = self.world.player_race(owner).unwrap_or(0);
        match self.side_of_building(owner, race) {
            Side::Hostile => Side::HostileMonument,
            _ => Side::Monument,
        }
    }

    /// Which side a building is on, for the colour of its ring: the player's own, else how the
    /// player regards it (0x00968741 through 0x006DA4F0, [`sf_game::World::standing_of_building`]).
    /// A friendly or neutral building takes the blue the neutral figures take (`side_of`); only a
    /// hostile one is red (UI-01-109).
    pub(super) fn side_of_building(&self, owner: u16, race: u8) -> sf_render::marks::Side {
        use sf_render::marks::Side;
        let Some(hero) = self.figure(self.hero) else {
            return Side::Object;
        };
        if owner == hero.owner {
            return Side::OwnBuilding;
        }
        match self.world.standing_of_building(hero.owner, owner, race) {
            sf_game::Standing::Hostile => Side::Hostile,
            sf_game::Standing::Friendly | sf_game::Standing::Neutral => Side::Object,
        }
    }

    /// The sides of this frame's hover rings, by name (`Own`, `Hostile`, `Object`, ...): the
    /// scenario probe's check of the ring colour under the pointer (UI-01-109).
    pub fn hover_ring_sides(&self) -> Vec<String> {
        let marks = self.build_marks(self.viewport);
        marks
            .rings
            .iter()
            .map(|f| &f.circle)
            .chain(&marks.circles)
            .filter(|c| c.hover)
            .map(|c| c.side.relation_name().to_string())
            .collect()
    }

    /// The talk object whose hover ring this frame draws (its kind and anchor cell; the probe
    /// `rts.hover_object`, UI-01-R26-rings29-1).
    pub fn hovered_map_object(&self) -> Option<(u16, sf_game::Cell)> {
        self.hovered_talk_object(self.viewport)
    }

    /// A map object's or a chest's mouse-over ring: the engine's torus at the entity's own
    /// position, 0.1 above the ground there (0x00887F30, UI-01-299).
    pub(super) fn object_ring_mark(
        &self,
        circle: sf_render::marks::Circle,
    ) -> sf_render::marks::SceneRing {
        self.level_ring(circle, sf_render::effects::ring::RING_LIFT)
    }

    /// A building's: the same torus 0.65 above the ground (the entry's kind byte 2).
    pub(super) fn building_ring_mark(
        &self,
        circle: sf_render::marks::Circle,
    ) -> sf_render::marks::SceneRing {
        self.level_ring(circle, sf_render::effects::ring::BUILDING_RING_LIFT)
    }

    fn level_ring(
        &self,
        circle: sf_render::marks::Circle,
        lift: f32,
    ) -> sf_render::marks::SceneRing {
        sf_render::marks::SceneRing {
            circle,
            ground: self.live.heights.world_height(circle.at[0], circle.at[1]),
            lift,
        }
    }

    /// The figure's drawn select extent for its marks (FIG-STAT-T9, 0x008AC3D0): the body
    /// mesh's select size times the record scale the scene drew it at - the titan 2.0 x 0.90 =
    /// 1.8, a hero's fixed `hero` 1.0 x 1.0. A slot the scene holds no node for falls back to
    /// the library's `default` at its record scale.
    pub(super) fn select_extent(&self, slot: u16, f: &Figure) -> f32 {
        self.live
            .figures
            .iter()
            .find(|v| v.index == slot)
            .map_or_else(
                || {
                    sf_render::objects::FIGURE_SHADOW_DEFAULT
                        * sf_render::live::record_scale(f.scale).unwrap_or(1.0)
                },
                |v| v.select,
            )
    }

    /// The radius of a figure's selection ring (0x00887F30): `max(1, its select extent) * 0.5`
    /// world units - 0.9 for a base titan, 0.5 for a human, 0.5 for a hero.
    pub(super) fn figure_ring_radius(&self, slot: u16, f: &Figure) -> f32 {
        sf_render::objects::figure_select_ring_radius(self.select_extent(slot, f))
    }

    /// The ringed figures of this frame - the selection, the hover and the ones the dragged
    /// rectangle would take - with whether each is a hover ring: the one list the drawn circles
    /// and the scenario probe read (`figure_rings`).
    pub(super) fn ringed_figures(&self, viewport: (u32, u32)) -> Vec<(u16, bool)> {
        let hover = self.hover.filter(|h| !self.selection.contains(h));
        let boxed = self
            .drag_rect(viewport)
            .map(|(start, here)| self.box_candidates(start, here, viewport))
            .unwrap_or_default();
        self.selection
            .iter()
            .map(|s| (*s, false))
            .chain(hover.map(|h| (h, true)))
            .chain(
                boxed
                    .iter()
                    .filter(|s| hover != Some(**s) && !self.selection.contains(*s))
                    .map(|s| (*s, true)),
            )
            .collect()
    }

    /// The figures this frame rings, with the radius of each ring (world units) and whether it
    /// is the hover's: the one list the drawn circles and the scenario probe share (a figure the
    /// marks cannot show is not in it).
    pub(super) fn figure_rings(&self, viewport: (u32, u32)) -> Vec<(u16, f32, bool)> {
        self.ringed_figures(viewport)
            .into_iter()
            .filter_map(|(slot, hover)| {
                let f = self.figure(slot)?;
                self.markable(slot, f)
                    .then(|| (slot, self.figure_ring_radius(slot, f), hover))
            })
            .collect()
    }

    /// The probes of this frame's figure rings, for the scenarios: slot, the drawn select
    /// extent in percent of a cell (a base titan 180, a human 100), the radius in thousandths
    /// of a world unit (900 against 500) and whether it is the hover's.
    pub fn figure_ring_probe(&self) -> Vec<(u16, u16, i64, bool)> {
        self.figure_rings(self.viewport)
            .into_iter()
            .map(|(slot, radius, hover)| {
                let f = self.figure(slot);
                let extent = f.map_or(0.0, |f| self.select_extent(slot, f));
                (
                    slot,
                    (extent * 100.0).round() as u16,
                    (radius * 1000.0).round() as i64,
                    hover,
                )
            })
            .collect()
    }

    /// One figure's life as a bar mark.
    pub(super) fn bar_of(
        &self,
        slot: u16,
        f: &Figure,
        reason: sf_render::marks::BarReason,
    ) -> sf_render::marks::Bar {
        let (x, y, ground) = self.drawn_at(slot, f);
        let life = f.stats.get(sf_game::AttributeId::Life);
        let max = f32::from(life.max()).max(1.0);
        sf_render::marks::Bar {
            at: [x, y, ground + self.head_of(slot) + 0.18],
            ratio: (life.current() as f32 / max).clamp(0.0, 1.0),
            side: self.side_of(f),
            reason,
            half: sf_render::marks::BAR_HALF_FIGURE,
        }
    }

    /// The marks of this frame: selection circles and bars, the hover marker and bar, the bars of
    /// the figures in a fight, the damage numbers and the selection rectangle being dragged.
    pub(super) fn build_marks(&self, viewport: (u32, u32)) -> sf_render::marks::Marks {
        use sf_render::marks::{BarReason, Circle, Floater, Marks, Occluder, SceneRing};
        // The `HealthBars` row (ours, UI-01-43): the level and the reveal key decide which bars
        // are drawn; the bars are still collected, so the gate is the only place one is dropped.
        let mut marks = Marks {
            gate: self.bar_gate(),
            ..Marks::default()
        };
        // Every figure drawn with its mesh can hide the ring behind it. The body's silhouette was
        // measured from the posed mesh when the scene took the figure; it is placed at the smooth
        // point the frame draws the figure at (not the cell it was built on).
        for fig in &self.live.figures {
            let Some(f) = self.figure(fig.index) else {
                continue;
            };
            if !self.markable(fig.index, f) {
                continue;
            }
            let Some(solid) = fig.solid else {
                continue;
            };
            let (x, y, ground) = self.drawn_at(fig.index, f);
            marks.occluders.push(Occluder::from_solid(
                &solid,
                [x + solid.cx, y + solid.cy, ground],
            ));
        }
        let mut with_bar: BTreeSet<u16> = BTreeSet::new();
        for (slot, is_hover) in self.ringed_figures(viewport) {
            let Some(f) = self.figure(slot) else {
                continue;
            };
            if !self.markable(slot, f) {
                continue;
            }
            with_bar.insert(slot);
            let (x, y, ground) = self.drawn_at(slot, f);
            marks.rings.push(SceneRing {
                lift: sf_render::effects::ring::RING_LIFT,
                circle: Circle {
                    at: [x, y],
                    // The ring's radius is the figure's own select size times its record
                    // scale (0x008AC3D0 -> 0x00887F30, `max(1, that) * 0.5`): a base titan
                    // 0.9 units, a human or a hero 0.5 (FIG-STAT-T9).
                    radius: self.figure_ring_radius(slot, f),
                    side: self.side_of(f),
                    hover: is_hover,
                },
                ground,
            });
            marks.bars.push(self.bar_of(slot, f, BarReason::Selected));
        }
        for slot in self.fx.last_fight.keys() {
            if with_bar.contains(slot) {
                continue;
            }
            if let Some(f) = self.figure(*slot).filter(|f| self.markable(*slot, f)) {
                marks.bars.push(self.bar_of(*slot, f, BarReason::Fight));
            }
        }
        // The owner's `When hurt` level: every visible figure whose life is below its maximum
        // (the ones above keep the reason they already have, so a selected figure is not drawn
        // twice).
        for fig in &self.live.figures {
            let slot = fig.index;
            if with_bar.contains(&slot) || self.fx.last_fight.contains_key(&slot) {
                continue;
            }
            let Some(f) = self.figure(slot) else {
                continue;
            };
            if !self.markable(slot, f) {
                continue;
            }
            let life = f.stats.get(sf_game::AttributeId::Life);
            if life.current() >= i32::from(life.max()) {
                continue;
            }
            marks.bars.push(self.bar_of(slot, f, BarReason::Hurt));
        }
        // The injured buildings' bars (the owner's round-47 item 5): the same `HealthBars`
        // setting gates them, the same bar draws - wider, over the building's own base centre
        // and top. The `worldfx` side reads the combat contract's one number
        // (`World::building_health_percent`); the combat rules are combat-r47's.
        for (id, record) in &self.world.rts.records {
            if record.owner == sf_game::buildings::NO_OWNER {
                continue;
            }
            let Some(percent) = self.world.building_health_percent(*id) else {
                continue;
            };
            if percent >= 100 || self.world.building_fallen(*id) {
                continue;
            }
            let (kind, cell) = (u16::from(record.kind), record.cell);
            let label = format!("building {kind} at {},{}", cell.x, cell.y);
            let Some(body) = self
                .live
                .scene
                .nodes
                .iter()
                .find(|n| n.label == label)
                .and_then(|n| sf_render::scene::solid_of_node(&self.live.scene, n))
            else {
                continue;
            };
            let centre = self.building_ring_at(record.kind, cell, record.angle);
            let side = self.side_of_building(record.owner, record.race);
            marks.bars.push(sf_render::marks::Bar {
                at: [centre[0], centre[1], body.base + body.height + 0.2],
                ratio: f32::from(percent) / 100.0,
                side,
                reason: sf_render::marks::BarReason::Hurt,
                half: body
                    .profile
                    .iter()
                    .copied()
                    .fold(0.0f32, f32::max)
                    .max(sf_render::marks::BAR_HALF_FIGURE),
            });
        }
        let now = self.sim_tick();
        let hit_info = self.settings.int("Graphic", "ShowHitInfo", 3);
        for n in &self.fx.floaters {
            let Some(f) = self.figure(n.slot) else {
                continue;
            };
            let struck_hero = self.world.hero_slot_of(n.slot).is_some();
            if !feedback::hit_info_shows(hit_info, n.slot == self.hero, struck_hero) {
                continue;
            }
            let (x, y, ground) = self.drawn_at(n.slot, f);
            marks.floaters.push(Floater {
                at: [x, y, ground + self.head_of(n.slot) + 0.95],
                text: n.text.clone(),
                age: now.saturating_sub(n.born) as f32 / feedback::FLOATER_TICKS as f32,
                colour: feedback::floater_colour(&n.text, n.own_target),
            });
        }
        // One pointer, one hover ring: the original marks the single candidate a cursor
        // behaviour accepted (0x00A3F050, UI-01-R26-rings29-1). A chest under the pointer is that
        // candidate, so no object or building near the ground behind it takes a second ring.
        let chest = self.hovered_chest(viewport);
        if let Some(index) = chest {
            // A chest is a map object: the original's one mouse-over effect rings it at the
            // object's own place, scaled `max(1, select size) * 0.5` (0x00887F30, UI-01-43),
            // the same ring a monument or a portal shows. A chest with a dialog is the talk
            // behaviour's, which is asked before the loot one (the list of 0x00A3C350): the
            // talk blue. Else green when the hero may open it now, red when not.
            if let Some(chest) = self.ui.as_ref().and_then(|ui| ui.chests().get(index)) {
                let side = if self.chest_dialog_object(index).is_some() {
                    sf_render::marks::Side::Object
                } else if looting::chest_openable(&self.world, self.hero, chest.cell) {
                    sf_render::marks::Side::Own
                } else {
                    sf_render::marks::Side::Hostile
                };
                marks
                    .rings
                    .push(self.object_ring_mark(sf_render::marks::Circle {
                        side,
                        ..object_circle(chest.object, chest.cell, true)
                    }));
            }
        }
        // The hovered lootable corpse takes the chest's ring (r63, UNIMPLEMENTED "corpse
        // looting must look like chests: the circle"): the same hover ring, green when the
        // hero may open the corpse now (the figure-loot reach and enemy test, LOOT-01-7) and
        // red when not, sized like a figure's ring from its own body. The glow is already the
        // draw-time `Loot` effect (LOOT-01-10, the engine's flag test 0x008AB0A0), so it needs
        // no mark here.
        if let Some(slot) = self.hover {
            let corpse = self.figure(slot).filter(|f| {
                f.has_flag(sf_game::figure::figure_flags::DEAD)
                    && f.has_flag(sf_game::figure::figure_flags::HAS_LOOT)
                    && self.drawn(slot, f)
            });
            if let Some(f) = corpse {
                let (x, y, ground) = self.drawn_at(slot, f);
                marks.rings.push(SceneRing {
                    lift: sf_render::effects::ring::RING_LIFT,
                    circle: Circle {
                        at: [x, y],
                        radius: self.figure_ring_radius(slot, f),
                        side: if looting::check(&self.world, self.hero, slot).is_ok() {
                            sf_render::marks::Side::Own
                        } else {
                            sf_render::marks::Side::Hostile
                        },
                        hover: true,
                    },
                    ground,
                });
            }
        }
        // The RTS objects: the selected monument, the selected deposit or portal, and the object
        // under the pointer (the original's mouse-over effect, 0x00887F30, sized by the object's
        // select size; UI-01-43, RTS-01-18).
        let mut selected_objects: Vec<SelectedObject> = Vec::new();
        if let Some(m) = self
            .rts
            .monument
            .and_then(|m| self.world.rts.monuments.get(&m).cloned())
        {
            marks
                .rings
                .push(self.object_ring_mark(sf_render::marks::Circle {
                    side: self.side_of_monument(m.owner),
                    ..object_circle(self.world.engine_monument(m.kind), m.cell, false)
                }));
        }
        if let Some(object) = self.rts.object {
            selected_objects.push(object);
            if let Some((kind, cell)) = self.object_kind_cell(object) {
                marks.rings.push(self.object_ring_mark(object_circle(
                    self.world.engine_monument(kind),
                    cell,
                    false,
                )));
            }
        }
        if let Some(object) = self.hovered_object(viewport).filter(|_| chest.is_none()) {
            if !selected_objects.contains(&object) {
                if let Some((kind, cell)) = self.object_kind_cell(object) {
                    marks.rings.push(self.object_ring_mark(object_circle(
                        self.world.engine_monument(kind),
                        cell,
                        true,
                    )));
                }
            }
        }
        // The hovered building takes the same thin ring (the owner's round-47 item 4: in the
        // original a building already shows its circle under the pointer, as a figure does).
        // Its radius is the building's select size, the same rule the click's ring follows
        // (round-61 item 49a): `SetSelectSize(selectionscaling)` and the one mouse-over effect.
        // A building the click already selected keeps that one ring (the owner's round-62
        // `two_circles`): the hover adds nothing on top of it.
        if self.hover.is_none() && chest.is_none() {
            // The one pick rule decides which building is under the pointer (`select_pick`:
            // the nearest body of any kind or side, CAM-01-12); the ground cell under the
            // pointer is only the fallback of a ray that met nothing.
            let building = match self.cursor.and_then(|c| self.select_pick(c, viewport)) {
                Some(super::pickrule::Picked::Building(b)) => Some(b),
                Some(_) => None,
                None => self
                    .cursor
                    .and_then(|c| self.cell_under(c, viewport))
                    .and_then(|cell| self.world.building_at(cell)),
            };
            if let Some(building) = building {
                if self.rts.building == Some(building) {
                    // Its ring is already drawn from the selection.
                } else if let Some(record) = self.world.rts.records.get(&building) {
                    let cell = record.cell;
                    {
                        let at = self.building_ring_at(record.kind, cell, record.angle);
                        let radius = sf_render::objects::building_select_ring_radius(u16::from(
                            self.world.engine_building(record.kind),
                        ));
                        let side = self.side_of_building(record.owner, record.race);
                        marks.rings.push(self.building_ring_mark(Circle {
                            at,
                            radius,
                            side,
                            hover: true,
                        }));
                    }
                }
            } else if let Some((kind, cell, side)) = self.hovered_stone(viewport) {
                marks
                    .rings
                    .push(self.object_ring_mark(sf_render::marks::Circle {
                        side,
                        ..object_circle(kind, cell, true)
                    }));
            } else if let Some((kind, cell)) = self.hovered_talk_object(viewport) {
                marks.rings.push(self.object_ring_mark(object_circle(
                    self.world.engine_monument(kind),
                    cell,
                    true,
                )));
            }
        }
        // The queue place under the pointer in the build menu: its ghost or site wears the
        // building's mouse-over ring (ours, bqueue21).
        if let Some((kind, cell, angle)) = self.queue_hover_target() {
            let at = self.building_ring_at(kind, cell, angle);
            marks.rings.push(self.building_ring_mark(Circle {
                at,
                radius: sf_render::objects::building_select_ring_radius(u16::from(kind)),
                side: sf_render::marks::Side::Own,
                hover: true,
            }));
        }
        marks.rect = self.drag_rect(viewport);
        self.rts_marks(&mut marks);
        self.order_trails(&mut marks);
        marks
    }

    /// The monument or bindstone under the pointer (the click's own pick, `stone_under`), its
    /// kind, anchor cell and ring side, when no figure, deposit, portal or building is (O5-13,
    /// UI-01-171). The original's mouse-over list gives a picked monument (0x301, 0x303..0x309)
    /// its owner's category - 1 the player's own, 5 an owner the player is hostile to, 9 any
    /// other or none (0x009A1D80) - and the ring draw skips only 0 and 12 (0x00887F30), so every
    /// stone shows a ring under the pointer; ours had none. The colour comes from the owner
    /// like a building's ring (`side_of_building`): unclaimed and friendly are the blue.
    fn hovered_stone(
        &self,
        viewport: (u32, u32),
    ) -> Option<(u16, sf_game::Cell, sf_render::marks::Side)> {
        if self.right.is_some() || self.middle_down || self.in_cutscene() {
            return None;
        }
        if self.ui.as_ref().is_some_and(|ui| ui.pointer_over_ui()) {
            return None;
        }
        if self.hovered_object(viewport).is_some() {
            return None;
        }
        let cell = self.cell_under(self.cursor?, viewport)?;
        let id = self.stone_under(cell)?;
        if self.rts.monument == Some(id) {
            // Its ring is already drawn from the selection.
            return None;
        }
        let m = self.world.rts.monuments.get(&id)?;
        if !self.cloak_shows_object(m.cell) {
            return None;
        }
        Some((m.kind, m.cell, self.side_of_monument(m.owner)))
    }

    /// The talk object under the pointer (a gravestone or cave with a script dialog), its kind
    /// and anchor cell, when no figure, chest, deposit, portal or building is. The original rings
    /// under the pointer only a candidate that one of the select tool's cursor behaviours accepts
    /// (the hover consumer 0x00A3F050 over the choose 0x00A3E630); of the map objects that carry
    /// no resource, portal, monument or loot, only the talk behaviour takes one, and it asks the
    /// object's dialog bit (0x0069A020). A fence, a rock or any other prop is accepted by none
    /// and gets no ring (UI-01-R26-rings29-1).
    fn hovered_talk_object(&self, viewport: (u32, u32)) -> Option<(u16, sf_game::Cell)> {
        if self.right.is_some() || self.middle_down || self.in_cutscene() {
            return None;
        }
        if self.ui.as_ref().is_some_and(|ui| ui.pointer_over_ui()) {
            return None;
        }
        if self.hovered_chest(viewport).is_some() || self.hovered_object(viewport).is_some() {
            return None;
        }
        let cell = self.cell_under(self.cursor?, viewport)?;
        let radius = sf_config::u32(sf_config::input::OBJECT_PICK_RADIUS);
        let id = self.world.talk_object_near(cell, radius)?;
        let object = self.world.map_objects.object(id)?;
        if !self.cloak_shows_object(object.cell) {
            return None;
        }
        Some((object.kind, object.cell))
    }

    /// The one ring the selected building draws (the selection ring of `rts_marks`): its kind,
    /// the body centre it stands at and its radius (`building_select_ring_radius`), for the
    /// ring scenario's expects (r63c world).
    pub fn building_ring(&self) -> Option<(u16, [f32; 2], f32)> {
        let building = self.rts.building?;
        let record = self.world.rts.records.get(&building)?;
        let kind = u16::from(record.kind);
        let at = self.building_ring_at(record.kind, record.cell, record.angle);
        Some((
            kind,
            at,
            sf_render::objects::building_select_ring_radius(u16::from(
                self.world.engine_building(record.kind),
            )),
        ))
    }

    /// How far the selected building's ring centre is from the origin of the building node the
    /// scene actually draws, game units (read off the drawn node, not off the ring's own rule):
    /// 0 when the ring stands where the mesh stands (marks-r64; the lowest-vertices centre the
    /// ring once used read 0.28 off on the Forge).
    pub fn building_ring_gap(&self) -> Option<f32> {
        let building = self.rts.building?;
        let record = self.world.rts.records.get(&building)?;
        let at = self.building_ring_at(record.kind, record.cell, record.angle);
        let label = format!(
            "building {} at {},{}",
            record.kind, record.cell.x, record.cell.y
        );
        let node = self.live.scene.nodes.iter().find(|n| n.label == label)?;
        Some((node.transform.0[3][0] - at[0]).hypot(node.transform.0[3][2] - at[1]))
    }

    /// The drawn body of a building as the occluder of its ring: its silhouette in
    /// [`sf_render::scene::BODY_BANDS`] bands measured around the ring's own centre `at` (the
    /// mesh origin), from the ground up - only the part that stands above the ground (a
    /// building still rising is partly sunk). The ring is a world-space mesh the body hides
    /// where it stands in front of it (0x00887F30 queues it with the scene's draws); a
    /// footprint-wide column instead hid the selected ring's whole back half, and the hovered
    /// ring had no occluder at all (marks-r64, fourth report).
    pub(super) fn building_occluder(
        &self,
        kind: u8,
        cell: sf_game::Cell,
        at: [f32; 2],
    ) -> Option<sf_render::marks::Occluder> {
        use sf_render::scene::BODY_BANDS;
        let label = format!("building {kind} at {},{}", cell.x, cell.y);
        let node = self.live.scene.nodes.iter().find(|n| n.label == label)?;
        let mesh = self.live.scene.meshes.get(node.mesh)?;
        let ground = f32::from(self.world.grid.height(cell)) * sf_render::std_camera::HEIGHT_UNIT;
        let right = self.view.right;
        // Only the opaque parts hide the ring: the ground decal (drawn alpha-blended, RENDER-01-02)
        // lies wider than the ring and would hide all of it behind the centre.
        let scene = &self.live.scene;
        let mut solid = vec![false; mesh.vertices.len()];
        for sm in &mesh.submeshes {
            let opaque = scene
                .materials
                .get(sm.material)
                .is_some_and(|m| m.blend != sf_render::scene::Blend::Alpha);
            if !opaque {
                continue;
            }
            let end = sm.first_index.saturating_add(sm.index_count);
            for &i in mesh.indices.get(sm.first_index..end).unwrap_or(&[]) {
                if let Some(slot) = solid.get_mut(i as usize) {
                    *slot = true;
                }
            }
        }
        let points: Vec<sf_render::math::Vec3> = mesh
            .vertices
            .iter()
            .zip(&solid)
            .filter(|(_, keep)| **keep)
            .map(|(v, _)| {
                node.transform
                    .transform_point(sf_render::math::Vec3::from_array(v.position))
            })
            .filter(|p| p.y >= ground)
            .collect();
        let top = points.iter().map(|p| p.y).fold(f32::MIN, f32::max);
        let height = top - ground;
        if !height.is_finite() || height < 0.1 {
            return None;
        }
        let mut profile = [0.0f32; BODY_BANDS];
        for p in &points {
            let t = ((p.y - ground) / height).clamp(0.0, 1.0);
            let band = ((t.sqrt() * BODY_BANDS as f32) as usize).min(BODY_BANDS - 1);
            // The width the band shows on screen: the reach along the camera's right (the
            // occluder test compares screen x); a roof reaching toward the camera adds no
            // width, and measured radially it hid the ring's back where the body is not.
            let d = ((p.x - at[0]) * right.x + (p.z - at[1]) * right.y).abs();
            if let Some(w) = profile.get_mut(band) {
                *w = w.max(d);
            }
        }
        // A band without vertices takes the width below it, so the silhouette has no gap.
        let mut last = profile.iter().copied().find(|w| *w > 0.0).unwrap_or(0.02);
        for w in &mut profile {
            if *w > 0.0 {
                last = *w;
            } else {
                *w = last;
            }
        }
        Some(sf_render::marks::Occluder {
            at: [at[0], at[1], ground],
            height,
            profile,
        })
    }

    /// The selected building's ring occluder at the ground: how far from the ring centre the
    /// body hides the ring there (its lowest band), world units.
    pub fn building_ring_occluder_foot(&self) -> Option<f32> {
        let building = self.rts.building?;
        let record = self.world.rts.records.get(&building)?;
        let at = self.building_ring_at(record.kind, record.cell, record.angle);
        self.building_occluder(record.kind, record.cell, at)
            .and_then(|o| o.profile.first().copied())
    }

    /// Where the selected building's ring stands against what the player sees, game x/y:
    /// `(ring, body, cells)` - the ring centre, the centre of the drawn body mesh's world
    /// bounds (every vertex, x/y only) and the centre of the building's footprint cells.
    /// The ring scenarios compare these (marks-r64, fourth report: rings beside orc buildings).
    #[allow(clippy::type_complexity)]
    pub fn building_ring_probe(
        &self,
    ) -> Option<([f32; 2], Option<[f32; 2]>, [f32; 2], Option<[f32; 2]>)> {
        let building = self.rts.building?;
        let record = self.world.rts.records.get(&building)?;
        let ring = self.building_ring_at(record.kind, record.cell, record.angle);
        let label = format!(
            "building {} at {},{}",
            record.kind, record.cell.x, record.cell.y
        );
        let body = self
            .live
            .scene
            .nodes
            .iter()
            .find(|n| n.label == label)
            .and_then(|node| {
                let mesh = self.live.scene.meshes.get(node.mesh)?;
                let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
                for v in &mesh.vertices {
                    let p = node
                        .transform
                        .transform_point(sf_render::math::Vec3::from_array(v.position));
                    lo = [lo[0].min(p.x), lo[1].min(p.z)];
                    hi = [hi[0].max(p.x), hi[1].max(p.z)];
                }
                (hi[0] >= lo[0]).then(|| [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5])
            });
        let cells = self.world.building_cells(record.kind, record.angle);
        let n = cells.len().max(1) as f32;
        let (sx, sy) = cells.iter().fold((0.0, 0.0), |(x, y), (dx, dy, _)| {
            (x + *dx as f32, y + *dy as f32)
        });
        let size = sf_render::std_camera::CELL_SIZE;
        let cells = [
            (f32::from(record.cell.x) + sx / n) * size,
            (f32::from(record.cell.y) + sy / n) * size,
        ];
        // The rule the ring had before marks-r64 (r62 1ae1426f): the centre of the body's lowest
        // vertices.
        let lowest = self
            .live
            .scene
            .nodes
            .iter()
            .find(|n| n.label == label)
            .and_then(|n| sf_render::scene::solid_of_node(&self.live.scene, n))
            .map(|s| [s.cx, s.cy]);
        Some((ring, body, cells, lowest))
    }

    /// How many damage numbers are in the air.
    pub fn floaters(&self) -> usize {
        self.fx.floaters.len()
    }

    /// The deposit or portal the last click selected (the scenario probes read it).
    pub fn selected_object(&self) -> Option<SelectedObject> {
        self.rts.object
    }

    /// The object ring's data: the object's type, its cell and the ring's radius (world units).
    pub fn object_ring(&self, object: SelectedObject) -> Option<(u16, (u16, u16), f32)> {
        let (kind, cell) = self.object_kind_cell(object)?;
        Some((
            kind,
            (cell.x, cell.y),
            sf_render::objects::select_ring_radius(kind),
        ))
    }

    /// The corpses that still hold loot, with their cell and whether the player may open them
    /// now (the figure-loot rule's reach and enemy test): what the render lane draws its circle
    /// and glow on (r63, item 13; the mark is the state's, so it goes with the loot).
    pub fn lootable_corpses(&self) -> Vec<(u16, Cell, bool)> {
        self.world
            .lootable_corpses()
            .into_iter()
            .map(|(slot, cell)| {
                let openable = looting::check(&self.world, self.hero, slot).is_ok();
                (slot, cell, openable)
            })
            .collect()
    }

    /// The figures showing a dialog/merchant mark and which mark (DIALOG-01-07).
    pub fn talk_marks(&self) -> Vec<(u16, &'static str)> {
        self.world
            .figures()
            .filter_map(|(slot, _)| {
                crate::effects_view::talk_mark_kind(&self.world, slot, self.hero)
                    .map(|kind| (slot, kind))
            })
            .collect()
    }

    /// The `HealthBars` row's level and whether its reveal key is held (ours, UI-01-43): the
    /// level is `Graphic.HealthBars`, the key is the `RevealHealthBars` binding (Alt by default),
    /// read while it is held.
    pub(super) fn bar_gate(&self) -> sf_render::marks::BarGate {
        let level = sf_ui::options_health::HealthBars::from_value(self.settings.int(
            "Graphic",
            "HealthBars",
            1,
        ));
        let reveal_held = self
            .keymap
            .get(sf_ui::Action::RevealHealthBars)
            .iter()
            .any(|b| self.held.is(b.key));
        sf_render::marks::BarGate {
            level: match level {
                sf_ui::options_health::HealthBars::Always => sf_render::marks::HealthBars::Always,
                sf_ui::options_health::HealthBars::WhenHurt => {
                    sf_render::marks::HealthBars::WhenHurt
                }
                sf_ui::options_health::HealthBars::OnKey => sf_render::marks::HealthBars::OnKey,
                sf_ui::options_health::HealthBars::Never => sf_render::marks::HealthBars::Never,
            },
            reveal_held,
        }
    }

    /// The marks drawn into a window-sized overlay; `None` when there is nothing to mark.
    pub(super) fn marks_overlay(
        &mut self,
        viewport: (u32, u32),
    ) -> Option<sf_render::marks::Overlay> {
        self.scene_rings.clear();
        // Nor while a scenario's `view` step pins the capture camera: the marks project with the
        // game's camera (`self.view`), which then no longer draws the frame, so every ring and
        // bar would float where the game camera would show its figure (`collapse_classic_r60`:
        // the squad's rings in the mist, the squad itself drawn elsewhere by the pinned camera).
        if self.in_cutscene() || crate::scenario::view().is_some() {
            return None;
        }
        let marks = self.build_marks(viewport);
        // The figures' rings go into the frame's scene pass (the caller adds them to the
        // effect batch); the overlay draws the rest.
        self.scene_rings = marks.scene_rings();
        crate::perf_probe::lap("marks_build");
        if marks.is_empty() {
            return None;
        }
        let face = self
            .ui
            .as_mut()
            .and_then(|ui| ui.hud_face(viewport.1, FLOATER_FACE));
        let mut overlay = sf_render::marks::Overlay::new(viewport.0, viewport.1);
        crate::perf_probe::lap("marks_new");
        marks.draw(&self.view, &self.live.heights, &mut overlay, face);
        crate::perf_probe::lap("marks_draw");
        Some(overlay)
    }

    /// The sounds the fights since the last call asked for, each with the model name of the
    /// figure whose voice it is (the shell resolves the cue and plays it).
    pub fn take_battle_cues(&mut self) -> Vec<(BattleCue, String)> {
        let cues = self.fx.take_cues();
        cues.into_iter()
            .map(|c| {
                let model = self
                    .live
                    .figures
                    .iter()
                    .find(|f| f.index == c.slot)
                    .and_then(|f| f.model)
                    .and_then(|m| self.live.models.get(m))
                    .map(|m| m.name.clone())
                    .unwrap_or_default();
                (c, model)
            })
            .collect()
    }
}

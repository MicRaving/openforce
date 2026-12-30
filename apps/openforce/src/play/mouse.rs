// SPDX-License-Identifier: GPL-3.0-or-later
//! The mouse buttons: presses, clicks, drags and the held keys.

use super::pickrule::Picked;
use super::*;

// The click and drag slop is `sf_config::input` keys (round 47): `input.click_seconds`,
// `input.click_travel`, `input.select_slack`. The defaults are the values this module shipped with
// (`docs/CONFIG-REFERENCE.md`), and a `tuning.conf` may change them.

/// A right press shorter than `input.click_seconds`, and moved less than `input.click_travel`
/// pixels, is a click, not a drag (CAM-01-06, 0x00A35ED0).
fn click_seconds() -> f32 {
    sf_config::f32(sf_config::input::CLICK_SECONDS)
}

/// The travel (pixels, the larger axis) under which a right press still counts as a click.
fn click_travel() -> f32 {
    sf_config::f32(sf_config::input::CLICK_TRAVEL)
}

/// A left press and release closer than `input.select_slack` (pixels, each axis) is a click select;
/// further is a box (INPUT-01-12): the release selects the player's figures inside it
/// (`selection::box_select`).
pub(super) fn select_slack() -> f32 {
    sf_config::f32(sf_config::input::SELECT_SLACK)
}

/// What a held right button does to the camera (INPUT-01-15).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RightUse {
    /// Standard camera: the mouse travel pans the view.
    Scroll,
    /// Right and left together, or any right press in third person: the mouse travel turns the
    /// view.
    Look,
}

/// A right press in progress.
#[derive(Clone, Copy, Debug)]
pub(super) struct RightPress {
    /// `None` when the HUD owns the press, or `RMBScroll` is off: the release is a plain click.
    pub(super) mode: Option<RightUse>,
    pub(super) at: Instant,
    /// The mouse travel of the scroll mode, per axis: the **signed** sum of the raw counts, as the
    /// engine adds them up (0x00A35CC0); the click test reads its magnitude at the release.
    pub(super) travel: (f32, f32),
    pub(super) moved: bool,
    /// The pointer was warped to the window centre for a look begun by the chord of the left
    /// button (0x00A35AA0): the host holds it there instead of where the press was.
    pub(super) centred: bool,
}

impl RightPress {
    /// Whether the release is a click (an order) rather than the end of a drag (0x00A35ED0): a
    /// press that never moved, or one that was short and small.
    pub(super) fn is_click(&self, seconds: f32) -> bool {
        self.mode.is_none()
            || !self.moved
            || (seconds < click_seconds()
                && self.travel.0.abs().max(self.travel.1.abs()) < click_travel())
    }
}

/// Which keys are held.
#[derive(Default)]
pub(super) struct Held(pub(super) BTreeSet<LiveKey>);

impl Held {
    pub(super) fn set(&mut self, key: LiveKey, down: bool) {
        if down {
            self.0.insert(key);
        } else {
            self.0.remove(&key);
        }
    }

    pub(super) fn is(&self, key: LiveKey) -> bool {
        self.0.contains(&key)
    }

    /// Whether a binding of the key table is held exactly: its key down, its required modifiers
    /// down and no other modifier (INPUT-02-KEYS; the engine's matcher 0x00909cd0).
    pub(super) fn matches(&self, binding: &sf_ui::Binding) -> bool {
        self.is(binding.key)
            && self.is(LiveKey::Shift) == binding.shift
            && self.is(LiveKey::Ctrl) == binding.ctrl
            && self.is(LiveKey::Alt) == binding.alt
    }

    /// The axis of two actions from the binding table: +1 when any key of `plus` is held, -1 for
    /// `minus`. The camera's held keys go through the table, never a hard-coded list.
    pub(super) fn axis_actions(
        &self,
        keymap: &sf_ui::KeyMap,
        plus: sf_ui::Action,
        minus: sf_ui::Action,
    ) -> f32 {
        let any = |a: sf_ui::Action| keymap.get(a).iter().any(|b| self.matches(b));
        f32::from(i8::from(any(plus))) - f32::from(i8::from(any(minus)))
    }
}

/// The engine's placement turn: -0.015 rad per mouse count of the middle drag (0x00A35CC0,
/// the float at 0x00D03D94), in degrees (r63, item 15).
pub(super) const PLACE_TURN_PER_PIXEL: f32 = 0.015 * 180.0 / std::f32::consts::PI;

/// The turn one wheel notch adds while a plan is chosen (ours: the engine turns with the middle
/// drag only, the owner asked for ctrl+wheel; twelve notches make half a turn).
pub(super) const PLACE_TURN_PER_NOTCH: f32 = 15.0;

impl Game {
    /// Where the open rectangle starts on screen: the pinned ground point as the camera shows
    /// it now, else the pixel of the press (the sky, or a point behind the eye).
    pub(super) fn drag_start(&self, viewport: (u32, u32)) -> Option<(f32, f32)> {
        let press = self.left_press?;
        Some(
            self.left_anchor
                .and_then(|p| self.view.project(p, viewport.0, viewport.1))
                .unwrap_or(press),
        )
    }

    /// The open rectangle `(start, pointer)`, once the drag left the click slack. A command
    /// tool or an armed cast owns the left button: its drag is no rectangle.
    pub(super) fn drag_rect(&self, viewport: (u32, u32)) -> Option<((f32, f32), (f32, f32))> {
        if !self.left_dragging || self.command_tool.is_some() || self.armed.is_some() {
            return None;
        }
        Some((self.drag_start(viewport)?, self.cursor?))
    }

    /// Note that the pointer has left the click slack since the press (INPUT-01-12's pixel test;
    /// a camera that moves under a resting pointer makes no rectangle).
    pub(super) fn latch_drag(&mut self) {
        if let (Some(down), Some(here)) = (self.left_press, self.cursor) {
            let slack = select_slack();
            if (here.0 - down.0).abs() >= slack || (here.1 - down.1).abs() >= slack {
                self.left_dragging = true;
            }
        }
    }

    /// The ground point the ray through a window pixel reaches first, `None` for the sky
    /// ([`Game::terrain_along`]).
    pub(super) fn ground_point_at(&self, at: (f32, f32), viewport: (u32, u32)) -> Option<Vec3> {
        let (origin, dir) = self.view.pick_ray(at.0, at.1, viewport.0, viewport.1);
        let along = self.terrain_along(origin, dir)?;
        Some(origin + dir.scale(along))
    }

    /// The left button went down.
    pub(super) fn left_down(&mut self, viewport: (u32, u32)) {
        if let Some(press) = self.right.as_mut() {
            if press.mode == Some(RightUse::Scroll) {
                // Right then left: the view turns instead of scrolling (INPUT-01-15).
                press.mode = Some(RightUse::Look);
                press.moved = true;
                press.centred = true;
                self.left_chord = true;
                return;
            }
        }
        if self.ui_takes_click(true) {
            // The HUD or the dialog took the click: the world does not see it.
            self.left_press = None;
            self.handle_ui_outputs();
        } else {
            self.left_press = self.cursor;
            self.left_anchor = self
                .cursor
                .and_then(|at| self.ground_point_at(at, viewport));
        }
        self.left_dragging = false;
    }

    /// The left button went up.
    pub(super) fn left_up(&mut self, viewport: (u32, u32)) {
        if std::mem::take(&mut self.left_chord) {
            if let Some(press) = self.right.as_mut() {
                if !self.camera.third_person {
                    press.mode = Some(RightUse::Scroll);
                }
            }
            return;
        }
        self.latch_drag();
        // An open rectangle is the world's: its release over a panel, the minimap or a button
        // still closes it there (INPUT-01-37). A menu or a dialog that came up takes it.
        let closes_a_rectangle =
            self.drag_rect(viewport).is_some() && !self.ui.as_ref().is_some_and(GameUi::modal_open);
        if !closes_a_rectangle && self.ui_takes_click(false) {
            self.left_press = None;
            self.handle_ui_outputs();
            return;
        }
        let rect = self.drag_rect(viewport);
        if let (Some(down), Some(up)) = (self.left_press.take(), self.cursor) {
            if self.command_tool.is_some() {
                // A command tool (Move, Attack, Patrol) owns the left button: the click is its
                // target cell; Shift keeps the tool for the next waypoint.
                let cell = self.cell_under(up, viewport);
                if let Some(cell) = cell {
                    self.command_click(cell);
                }
                return;
            }
            if self.armed.is_some() {
                // The cast tool owns the left button (INPUT-01-08, SPELL-01-31): a figure under the
                // cursor is the target; a position spell (`CastType2` 4/5) is cast at the grid cell
                // under the cursor (the engine's kind-4/5 arm, 0x00A369C0 -> 0x009A0840); for a
                // figure spell empty ground orders nothing and the tool stays.
                if let Some(target) = self.figure_under(up, viewport) {
                    let _ = self.cast_at(target);
                } else if let Some(cell) = self.cell_under(up, viewport) {
                    let _ = self.cast_at_ground(cell);
                }
                return;
            }
            let slack = select_slack();
            if let Some((start, end)) = rect {
                self.box_select(
                    start,
                    end,
                    viewport,
                    self.held.is(LiveKey::Shift),
                    self.held.is(LiveKey::Ctrl),
                );
            } else if (up.0 - down.0).abs() < slack && (up.1 - down.1).abs() < slack {
                let cell = self.cell_under(up, viewport);
                let picked = self.select_figure_under(up, viewport);
                if self.rts_left_click(cell, picked, self.held.is(LiveKey::Shift)) {
                    return;
                }
                self.select_at(
                    up,
                    viewport,
                    self.held.is(LiveKey::Shift),
                    self.held.is(LiveKey::Ctrl),
                );
            }
        }
    }

    /// The right button went down: scroll the view (look, in third person), unless the HUD has
    /// the pointer.
    pub(super) fn right_down(&mut self) {
        let over_ui = self.ui.as_ref().is_some_and(GameUi::pointer_over_ui);
        let mode = if over_ui {
            None
        } else if self.camera.third_person {
            Some(RightUse::Look)
        } else {
            self.rmb_scroll.then_some(RightUse::Scroll)
        };
        self.right = Some(RightPress {
            mode,
            at: Instant::now(),
            travel: (0.0, 0.0),
            moved: false,
            centred: false,
        });
    }

    /// The right button went up: a click orders the hero, the end of a drag does not.
    pub(super) fn right_up(&mut self, viewport: (u32, u32)) {
        let Some(press) = self.right.take() else {
            return;
        };
        if !press.is_click(press.at.elapsed().as_secs_f32()) {
            return;
        }
        // A right click on the formation button dissolves the formation (ours, FORMATION-01-10).
        if self
            .ui
            .as_ref()
            .is_some_and(GameUi::formation_button_under_pointer)
        {
            self.dissolve_formation();
            return;
        }
        // A right click on a portrait of the multi-selection centres the view on the group.
        if self.ui.as_mut().is_some_and(GameUi::portrait_right_click) {
            self.handle_ui_outputs();
            return;
        }
        // A right click on a quick-select button (the avatar's, a hero's, a race's) centres the
        // view on its figure and plays `kUiSoundGotoSuccess` (0x009F1B60, UI-01-322; the
        // tutorial's tip names the avatar's).
        if let Some(action) = self
            .ui
            .as_ref()
            .and_then(GameUi::quick_select_under_pointer)
        {
            if self.quick_select_right_click(action) {
                return;
            }
        }
        // A right click on the monument button centres the view on the player's monuments, one
        // after another (0x009EDA40, UI-01-276).
        if self
            .ui
            .as_ref()
            .is_some_and(GameUi::monument_button_under_pointer)
        {
            self.centre_on_next_monument();
            return;
        }
        // A right click on the large portrait centres the view on what it shows (0x00A47C80,
        // UI-01-346).
        if self
            .ui
            .as_ref()
            .is_some_and(GameUi::detail_picture_under_pointer)
            && self.centre_on_detail()
        {
            return;
        }
        // On the minimap a right click walks the hero to that cell (INPUT-01-18).
        if let Some((x, y)) = self
            .ui
            .as_ref()
            .and_then(GameUi::minimap_cell_under_pointer)
        {
            eprintln!("spellforce: selection walks to ({x}, {y}) (minimap)");
            self.order_selection_walk(Cell::new(x, y));
            return;
        }
        // A right click on the inventory window is the window's direct action (the second
        // button of its pick-up model: put on, take off, learn, memorise, take back).
        let window_took = self
            .ui
            .as_mut()
            .is_some_and(|ui| ui.window_right_click(&self.world, self.hero));
        if window_took {
            // The window's world writes apply here (MP-01-17), then the outputs it produced.
            self.drain_ui_commands();
            self.handle_ui_outputs();
            return;
        }
        // A right click on a place of the global build menu's queue row takes that plan back
        // (ours, bqueue21): a waiting plan leaves the queue, a started site is cancelled with the
        // destroy command's refund.
        if let Some(slot) = self.queue_hover_slot() {
            self.cancel_queue_slot(slot);
            return;
        }
        if self.ui.as_ref().is_some_and(GameUi::pointer_over_ui) {
            return;
        }
        // While plans of the global menu wait, a right click in the world only takes the last
        // one back (RTS-01-104, ours): no walk, attack, portal or chest order comes of it.
        if self.queue_takes_right_click() {
            self.player_right_cancel();
            return;
        }
        let Some(at) = self.cursor else {
            return;
        };
        // The orders take the one pick rule too (INPUT-01-34): the nearest body the ray meets is
        // what the right click means, whatever its kind, so a chest or a building **nearer** than
        // a figure behind it is the target - the hover ring and the left click already show the
        // nearer body, and the order used to look for a figure first and a chest only when no
        // figure answered (a nearer chest or building lost to the figure behind it, TST-03). The
        // engine's choose asks the active tool once per candidate in distance order
        // (`0x00A3E630`, CAM-01-12): an openable chest is accepted by the loot behaviour, a
        // figure by the order and a building by the attack/worker behaviour
        // (`CUiMouseBehaviourBuildingAttack`, INPUT-01-04).
        let chosen = self.select_pick(at, viewport);
        if let Some(Picked::Chest(chest)) = chosen {
            self.click_chest(chest);
            return;
        }
        let picked = match chosen {
            Some(Picked::Figure(slot)) => Some(slot),
            _ => None,
        };
        if let Some(cell) = self.click_cell(at, viewport, chosen) {
            if self.drop_command_tool() {
                return;
            }
            if self.armed.take().is_some() {
                // With the cast tool a right click puts it away and is a plain move
                // order (INPUT-01-08).
                self.order_selection_walk(cell);
                return;
            }
            // A hostile building the pick names, or the building of the clicked cell, is what
            // this click means, and it goes before the RTS layer's stone and portal cells: those
            // test a **radius around the clicked ground cell**, and a tall model is drawn above
            // its footprint, so a click on a tower standing beside its monument landed inside the
            // stone's six cells and the hero was ordered to attack the stone (job 8), leaving the
            // tower at full life for 1100+ ticks (pt-free6 F6-3). The engine picks the object
            // under the cursor and the pick chooses the behaviour (CUiMouseBehaviourBuildingAttack,
            // INPUT-01-04), so a building in the pick wins over a cell near another object. A
            // figure in front of the building keeps winning (the pick, the nearer of the two).
            let hostile_building = match chosen {
                Some(Picked::Building(building)) => self.building_attack_click(building),
                _ => {
                    picked.is_none()
                        && self
                            .building_under(at, viewport)
                            .or_else(|| self.world.building_at(cell))
                            .is_some_and(|b| self.building_attack_click(b))
                }
            };
            // A portal under the pointer is used, not walked to (job 102, INPUT-01-07,
            // CAMPAIGN-01-05). One of the player's own figures standing on it does not hide it.
            // A right click anywhere inside the portal's ring orders the walk to it (the owner's
            // rule, r68: the drawn circle, radius from 0x00887F30, UI-01-43, is the click area,
            // the same one the hover ring and the left-click pick use). The original's own cursor
            // pick is unread (0x009A1D80 only categorises an already-picked list), so this may be
            // wider than the original's hit test: PARITY records it. The cell lookup stays as the
            // fallback for an injected click that never moved the pointer.
            if !hostile_building {
                if let Some(portal) = self
                    .portal_under(cell)
                    .or_else(|| self.world.portal_at(cell))
                {
                    let own = picked
                        .and_then(|p| self.figure(p))
                        .is_some_and(|f| f.owner == self.player());
                    if picked.is_none() || own {
                        eprintln!(
                            "spellforce: the avatar walks to the portal at ({}, {})",
                            cell.x, cell.y
                        );
                        self.ui_sound(sf_sound::UiCue::GotoSuccess);
                        self.queue(sf_game::Command::UsePortal {
                            figure: self.hero,
                            portal,
                        });
                        return;
                    }
                }
                if self.rts_right_click(cell, picked) {
                    return;
                }
            }
            self.world_click(cell, picked);
        }
    }

    /// The ground cell a right click acts on: the **building the pick names** another player
    /// holds (its anchor cell, so the click becomes the attack order of INPUT-01-04), else the
    /// ground cell under the cursor. A tall model is drawn above its footprint, so a bare ground
    /// pick lands *behind* the building and ordered a walk: the playtest's hero walked to the
    /// enemy headquarters and never struck it (pt-free5 F5-9). The engine's own cursor pick is
    /// unread; ours is the same pick the left click and the RTS placement use.
    pub(crate) fn click_cell(
        &self,
        at: (f32, f32),
        viewport: (u32, u32),
        picked: Option<Picked>,
    ) -> Option<Cell> {
        // The building the one pick names (`select_pick`, INPUT-01-34); the pixel's own building
        // when the ray met no body at all, so a click the ray missed still reaches the model's
        // footprint (F5-9's case).
        let building = match picked {
            Some(Picked::Building(building)) => Some(building),
            Some(Picked::Figure(_) | Picked::Chest(_)) => None,
            None => self.building_under(at, viewport),
        };
        if let Some(building) = building {
            if self.building_attack_click(building) {
                if let Some(r) = self.world.rts.records.get(&building) {
                    return Some(r.cell);
                }
            }
        }
        self.cell_under(at, viewport)
    }

    /// The plain ground cell under a window pixel (the grid pick, no object): what a right click
    /// orders without the building pick above, for the test that pins F5-9.
    #[cfg(test)]
    pub(crate) fn ground_cell_at(&self, at: (f32, f32), viewport: (u32, u32)) -> Option<Cell> {
        self.cell_under(at, viewport)
    }

    /// How the host holds the real pointer (INPUT-01-24): the engine clips it to one pixel for as    /// long as the scroll tool has the right or the middle button (0x00A35AA0 -> 0x00912BC0), so a
    /// camera drag never moves the cursor. A look begun with the middle button or the chord of
    /// the left button warps it to the window centre first.
    pub(super) fn pointer_lock(&self) -> sf_render::PointerLock {
        use sf_render::PointerLock;
        if self.middle_down || self.right.is_some_and(|press| press.centred) {
            PointerLock::Centre
        } else if self.right.is_some_and(|press| press.mode.is_some()) {
            PointerLock::Pin
        } else {
            PointerLock::Free
        }
    }

    /// The mouse moved by `(dx, dy)`: a drag scrolls or turns the view. The deltas are the raw
    /// counts of the mouse (INPUT-01-24); a host that cannot hold the pointer reports the
    /// pointer's own travel in pixels instead.
    pub(super) fn drag(&mut self, dx: f32, dy: f32) {
        let drag_pan_per_pixel = sf_config::f32(sf_config::camera::DRAG_PAN_PER_PIXEL);
        if self.middle_down {
            // A chosen plan takes the middle drag: it turns the building instead of the view,
            // -0.015 rad per mouse count (0x00A35CC0; r63, item 15).
            if self.rts.placing.is_some() {
                self.turn_placement(-dx * PLACE_TURN_PER_PIXEL);
                return;
            }
            // CAM-01-07: yaw -= 0.005 rad per pixel, pitch += 0.005 (transient).
            self.camera.rotate(-dx, dy, 1.0);
            return;
        }
        let Some(press) = self.right.as_mut() else {
            return;
        };
        match press.mode {
            Some(RightUse::Scroll) => {
                // CAM-01-06: Move(dx * 0.05, 0) and Move(0, dy * -0.05), dt = 1: a fixed pan per
                // count, scaled by the zoom's speed factor; the pointer does not move.
                self.camera
                    .pan(dx * drag_pan_per_pixel, 0.0, 1.0, &self.live.heights);
                self.camera
                    .pan(0.0, dy * -drag_pan_per_pixel, 1.0, &self.live.heights);
                super::camera::clamp_target_to_map(&mut self.camera, self.world.grid.size());
                press.travel.0 += dx;
                press.travel.1 += dy;
                press.moved = true;
            }
            Some(RightUse::Look) => {
                self.camera.rotate(-dx, dy, 1.0);
                // The click test at the release reads the travel in both tools, not only the
                // scroll one: a quick look drag in the close-up counted as a 0 px "click" and
                // sent the hero walking to the pointer (r47 triage, rpg_pick_reach).
                press.travel.0 += dx;
                press.travel.1 += dy;
                press.moved = true;
            }
            None => {}
        }
    }
}

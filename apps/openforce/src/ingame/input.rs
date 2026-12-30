// SPDX-License-Identifier: GPL-3.0-or-later
//! The pointer: moves, presses and the minimap click.

use super::*;

/// The presses the character window has taken (kb-r63c item 2): a scenario's drag sweep compares
/// this with the presses its drags sent (`input.drag_presses_sent`), so a lost press shows as a
/// number, not as an item that silently stayed put.
static CHARWIN_PRESSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The character window's press count since the scenario started.
pub(crate) fn charwin_presses() -> u64 {
    CHARWIN_PRESSES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Start the count over (a scenario's first frame).
pub(crate) fn reset_charwin_presses() {
    CHARWIN_PRESSES.store(0, std::sync::atomic::Ordering::Relaxed);
}

impl GameUi {
    /// The UI samples asked for since the last call, oldest first.
    pub fn take_sounds(&mut self) -> Vec<sf_sound::UiCue> {
        std::mem::take(&mut self.sounds)
    }

    /// Queue one UI sample (a click, a window opening, a refusal).
    pub fn play_sound(&mut self, cue: sf_sound::UiCue) {
        if self.sounds.len() < 32 {
            self.sounds.push(cue);
        }
    }

    /// HUD buttons clicked since the last call.
    pub fn take_actions(&mut self) -> Vec<HudAction> {
        std::mem::take(&mut self.actions)
    }

    /// The mod UI's scripted buttons clicked since the last call (their Lua handler names).
    pub fn take_mod_ui(&mut self) -> Vec<String> {
        std::mem::take(&mut self.mod_ui_actions)
    }

    /// Whether the mod's document replaces the HUD's own picture.
    pub fn mod_ui_replaces(&self) -> bool {
        self.hud.mod_ui_replaces_hud()
    }

    /// The place of an element of the mod's HUD document in the last drawn frame.
    pub fn mod_ui_place(&self, name: &str) -> Option<sf_render::hud::Rect> {
        self.hud.mod_ui_place(name)
    }

    /// A press or release on a mod UI button (`sf_ui::mod_ui`): true when the button took it.
    /// A scripted button's handler name is queued for [`Game::handle_ui_outputs`], which owns
    /// the Lua host; a game command goes the HUD's usual way.
    fn mod_ui_button(&mut self, pressed: bool, x: i32, y: i32) -> bool {
        if pressed {
            if self.hud.mod_ui_pointer_down(x, y) {
                self.mod_ui_pressed = true;
                return true;
            }
            return false;
        }
        if !std::mem::take(&mut self.mod_ui_pressed) {
            return false;
        }
        match self.hud.mod_ui_pointer_up(x, y) {
            Some(sf_ui::mod_ui::Action::Command(command)) => {
                if let Some(action) = hud_action_of(command) {
                    self.actions.push(action);
                    self.play_sound(sf_sound::UiCue::Click);
                }
            }
            Some(sf_ui::mod_ui::Action::Script(name)) => {
                self.mod_ui_actions.push(name);
                self.play_sound(sf_sound::UiCue::Click);
            }
            Some(sf_ui::mod_ui::Action::Ui(ui)) => {
                // A group tab, Idle or Army: the HUD's own action (`UI-MOD-17`).
                if let Some(action) = self.hud.mod_ui_hud_action(ui) {
                    self.actions.push(action);
                    self.play_sound(sf_sound::UiCue::Click);
                }
            }
            Some(sf_ui::mod_ui::Action::None) | None => {
                // A host-drawn element: a multi-selection cell (the portrait panel's own
                // click), the command row's cells, the portrait, the minimap.
                if let Some(i) = self.hud.mod_ui_multi_at(x, y) {
                    self.portrait_clicks.push((i, false));
                    self.play_sound(sf_sound::UiCue::Click);
                } else if let Some(action) = self.hud.mod_ui_host_action(x, y) {
                    self.actions.push(action);
                    self.play_sound(sf_sound::UiCue::Click);
                }
            }
        }
        true
    }

    /// The minimap cell under the pointer, when it is over the map (a right click there is a walk
    /// order, INPUT-01-18).
    pub fn minimap_cell_under_pointer(&self) -> Option<(u16, u16)> {
        let (x, y) = self.pointer?;
        self.hud.minimap_cell_at(x, y)
    }

    /// Whether a menu, a running dialog or the confirm box has every click.
    pub fn modal_open(&self) -> bool {
        self.controller.is_open() || self.menu_open() || self.confirm.is_some()
    }

    /// Whether the pointer is over something the UI owns: a HUD control or panel, the minimap,
    /// the inventory window, or any place while a dialog runs (`UI-01-31`). A click there is
    /// never the world's.
    pub fn pointer_over_ui(&self) -> bool {
        if self.modal_open() {
            return true;
        }
        let Some((x, y)) = self.pointer else {
            return false;
        };
        self.owns_point(x, y)
    }

    /// Whether a canvas point is the UI's: a window, the minimap or panel under it. The
    /// scenario harness asks it while it aims a click at a figure (a pixel the HUD owns is no
    /// click into the world, INPUT-01-12 / UI-01-31).
    pub fn owns_point(&self, x: i32, y: i32) -> bool {
        (self.inventory_open && CharWindow::contains(x, y))
            || self.trade_contains_pointer()
            || self.travel.contains(x, y)
            || self.build_menu_contains(x, y)
            || (self.loot_open() && CharWindow::loot_click(x, y, 0).is_some())
            || self.info_at(x, y).is_some()
            || self.hud.blocks_pointer(x, y)
    }

    pub(crate) fn canvas_of(viewport: (u32, u32), x: f32, y: f32) -> Option<(i32, i32)> {
        Viewport::new(viewport.0.max(1), viewport.1.max(1)).to_canvas(x as i32, y as i32)
    }

    /// The pointer moved (window pixels); `None` when it left the window.
    pub fn pointer_move(&mut self, viewport: (u32, u32), at: Option<(f32, f32)>) {
        let canvas = at.and_then(|(x, y)| Self::canvas_of(viewport, x, y));
        if canvas != self.pointer {
            self.pointer = canvas;
        }
        self.pointer_window = at;
        let (x, y) = canvas.unwrap_or((-1, -1));
        if self.minimap_held && canvas.is_some() {
            // Dragging the camera along the minimap: outside the map the cell clamps to its edge.
            let (mx, my, mw, mh) = sf_ui::hud::MINIMAP_MAP;
            let (cx, cy) = (
                x.clamp(mx, mx + mw as i32 - 1),
                y.clamp(my, my + mh as i32 - 1),
            );
            if let Some(cell) = self.hud.minimap_cell_at(cx, cy) {
                self.centre = Some(cell);
            }
        }
        self.menu_pointer(canvas);
        if self.menu_open() {
            return;
        }
        // A grabbed scroll bar of the bind-point window follows the pointer (round 31).
        self.travel_pointer_move(x, y);
        // A grabbed thumb of the build menu's own bar follows the pointer (round 31).
        if let Some((grab, top0)) = self.build_bar_drag {
            if let Some(m) = self.build_menu.as_mut() {
                let want = m.bar_drag(top0, grab, y);
                m.set_scroll_px(want);
            }
        }
        self.hud.pointer_move(x, y);
        if let Some(w) = self.window.as_mut() {
            w.pointer_move(canvas);
        }
        self.trade_pointer(canvas);
    }

    /// The primary button changed. Returns whether the UI consumed it (the world must not see
    /// it). While a dialog runs every click is the dialog's: on an answer row it chooses, else
    /// it skips the running turn.
    pub fn button(
        &mut self,
        pressed: bool,
        world: &mut World,
        script: &mut Option<ScriptApi>,
        hero: u16,
    ) -> bool {
        if self.menu_open() {
            return self.menu_button(pressed);
        }
        // The confirm box is modal (0x009DE450): every click is its.
        if self.confirm.is_some() {
            let hit = self
                .pointer
                .and_then(|(x, y)| sf_ui::rtspanel::confirm_hit(x, y));
            if let (true, Some(ok)) = (pressed, hit) {
                self.rts_actions
                    .push(sf_ui::rtspanel::RtsAction::Confirm(ok));
                self.play_sound(sf_sound::UiCue::Click);
            }
            return true;
        }
        // The command row's pressed face ends with the button (r65 hud: shown while held). The
        // press is part of the panel's key ([`ZoneKeys::press`], O5-43), so the release repaints
        // the panel's boxes, not the picture.
        if !pressed {
            self.rts_press = None;
        }
        let Some((x, y)) = self.pointer else {
            if !pressed {
                // Released outside the window: the minimap drag ends all the same.
                return std::mem::take(&mut self.minimap_held);
            }
            return false;
        };
        // The info text's box takes its clicks; one that ends by itself goes (0x00939390).
        if let Some(info) = self.info_at(x, y).filter(|_| pressed) {
            self.info_closed |= info.closes;
            return true;
        }
        // The bind-point travel window sits over the HUD and takes its own clicks.
        if self.travel_button(pressed, x, y) {
            if !pressed {
                self.play_sound(sf_sound::UiCue::Click);
            }
            return true;
        }
        // The global build menu sits over the bottom panel (UI-01-52).
        if self.build_menu.is_some() {
            if pressed {
                // The board's own bar (ours): the thumb starts a drag, its strip pages.
                if let Some(hit) = self.build_menu.as_ref().and_then(|m| m.bar_hit(x, y)) {
                    let top0 = self.build_menu.as_ref().map_or(0, |m| m.scroll_px());
                    match hit {
                        sf_ui::buildmenu::BarHit::Thumb => self.build_bar_drag = Some((y, top0)),
                        sf_ui::buildmenu::BarHit::Above | sf_ui::buildmenu::BarHit::Below => {
                            if let Some(m) = self.build_menu.as_mut() {
                                let page = m.bar_page_px();
                                let want = if hit == sf_ui::buildmenu::BarHit::Above {
                                    top0 - page
                                } else {
                                    top0 + page
                                };
                                m.set_scroll_px(want);
                            }
                        }
                    }
                    return true;
                }
                // The pager flips one page of the board (the engine's plan-container pager,
                // UI-01-39; the grid is ours).
                if let Some(dir) = self.build_menu.as_ref().and_then(|m| m.pager_hit(x, y)) {
                    if let Some(m) = self.build_menu.as_mut() {
                        m.flip_page(dir);
                    }
                    self.play_sound(sf_sound::UiCue::Click);
                    return true;
                }
                // A race button shows that race's plans (polish12 hud12 f).
                if let Some(race) = self.build_menu.as_ref().and_then(|m| m.tab_hit(x, y)) {
                    self.actions.push(HudAction::BuildRace(race));
                    self.play_sound(sf_sound::UiCue::Click);
                    return true;
                }
                if let Some(i) = self.build_menu_hit(x, y) {
                    self.build_press = Some(i);
                    return true;
                }
                // A queue place: the release decides (centre on it, or move it onto another).
                if let Some(i) = self.queue_slot_under_pointer() {
                    self.queue_press = Some(i);
                    return true;
                }
                if self.build_menu_contains(x, y) {
                    return true;
                }
                // A click outside goes on to the HUD or the world; the menu stays until its
                // button closes it or a plan is chosen.
            } else if self.build_bar_drag.take().is_some() {
                // The release ends a bar drag: it picks nothing.
                return true;
            } else if let Some(from) = self.queue_press.take() {
                match self.queue_slot_under_pointer() {
                    Some(to) if to == from => self.queue_actions.push(QueueAction::Centre(from)),
                    Some(to) => self.queue_actions.push(QueueAction::Move { from, to }),
                    None => {}
                }
                return true;
            } else if let Some(i) = self.build_press.take() {
                if self.build_menu_hit(x, y) == Some(i) {
                    if let Some(e) = self
                        .build_menu
                        .as_ref()
                        .and_then(|m| m.entries.get(i))
                        .cloned()
                    {
                        self.actions.push(HudAction::BuildPick(e.kind));
                    }
                }
                return true;
            }
        }
        // The plan row's navigator (the building window's arrows, UI-01-127).
        if !self.hud.dialog_mode() && !self.inventory_open && !self.hud.mod_ui_replaces_hud() {
            if let Some(dir) = self.plan_pager_hit(x, y) {
                if pressed && self.flip_plans(dir) {
                    self.play_sound(sf_sound::UiCue::Click);
                }
                return true;
            }
        }
        // The RTS commands sit on the command row while something RTS is selected (UI-01-45).
        if !self.hud.dialog_mode()
            && !self.inventory_open
            && !self.hud.mod_ui_replaces_hud()
            && self.rts_view.takes(x, y)
        {
            if pressed {
                self.rts_press = self.rts_view.hit(x, y);
                if let Some(p) = self.rts_view.press_at(x, y) {
                    if p.enabled {
                        self.rts_actions.push(p.action);
                        self.play_sound(sf_sound::UiCue::Click);
                    } else {
                        // A disabled button's click is the engine's own answer (UI-01-06: the
                        // disabled face ignores the click; UI-01-52/RTS-01-52: its tooltip names
                        // the requirement). Posting that reason is the only feedback the player
                        // gets, and without it the click looked broken (pt-free4 F4-11, F4-15).
                        let reason = p.reason();
                        eprintln!("spellforce: command refused: {reason}");
                        self.play_sound(sf_sound::UiCue::Error);
                        self.set_notice(reason);
                    }
                }
            }
            return true;
        }
        if self.trade_button(pressed, world, hero) {
            return true;
        }
        if let Some(index) = self.chest_open {
            let items = self.chests.get(index).map_or(0, |c| c.items.len());
            if let Some(click) = CharWindow::loot_click(x, y, items) {
                if pressed {
                    match click {
                        sf_ui::LootClick::Take(i) => {
                            if i < items {
                                let taker = self.chest_taker_of(world, hero, index);
                                self.chest_take(world, taker, index, Some(i));
                            }
                            self.play_sound(sf_sound::UiCue::ItemTake);
                        }
                        sf_ui::LootClick::All => {
                            let taker = self.chest_taker_of(world, hero, index);
                            self.chest_take(world, taker, index, None);
                            self.play_sound(sf_sound::UiCue::ItemTake);
                        }
                        sf_ui::LootClick::Close => {
                            self.chest_open = None;
                            self.play_sound(sf_sound::UiCue::MenuClose);
                        }
                        sf_ui::LootClick::Nothing => {}
                    }
                    // The window's rows and its auto-close follow the sim after the drain
                    // (`post_commands_sync`): the take is a command now (MP-01-17).
                    self.touch_windows();
                }
                self.touch_windows();
                return true;
            }
        }
        if let Some((_, corpse)) = self.loot {
            let items = world.loot.corpse_items(corpse).len();
            if let Some(click) = CharWindow::loot_click(x, y, items) {
                if pressed {
                    match click {
                        sf_ui::LootClick::Take(i) => {
                            self.pending.push(sf_game::Command::TakeLootItem {
                                hero,
                                corpse,
                                index: u16::try_from(i).unwrap_or(u16::MAX),
                            });
                            self.play_sound(sf_sound::UiCue::ItemTake);
                        }
                        sf_ui::LootClick::All => {
                            self.pending
                                .push(sf_game::Command::TakeLoot { hero, corpse });
                            self.play_sound(sf_sound::UiCue::ItemTake);
                        }
                        sf_ui::LootClick::Close => {
                            self.loot = None;
                            self.play_sound(sf_sound::UiCue::MenuClose);
                        }
                        sf_ui::LootClick::Nothing => {}
                    }
                    self.touch_windows();
                }
                self.touch_windows();
                return true;
            }
        }
        if self.inventory_open && !pressed && !CharWindow::contains(x, y) {
            // A pick-up released outside the window is dropped.
            let view = self.char_view(world, hero);
            let event = self.window.as_mut().and_then(|w| w.release(x, y, &view));
            // A spell dragged out of the memory row is forgotten, one dropped on the HUD's
            // command row is memorised there (SPELL-01-25); a board rune dragged out of the
            // window posts its place (0x009C3E70, HERO-01-19, `0xFBF`); any other event is the
            // window's.
            if let Some(
                event @ (CharEvent::Memorise { .. }
                | CharEvent::MoveMemory { .. }
                | CharEvent::Forget { .. }
                | CharEvent::UnbindPlace { .. }
                | CharEvent::BoardMessage(_)),
            ) = event
            {
                self.apply_char_event(world, hero, event);
            }
            self.touch_windows();
        }
        if self.inventory_open && !self.controller.is_open() && CharWindow::contains(x, y) {
            // The window owns its area: a click on it never reaches the world; its close button
            // closes it, its toggles and the quest page act on the press.
            if pressed {
                CHARWIN_PRESSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                // The arrows of the spell book and of the plans turn a page (0x009C97A0).
                let turns = self.window.as_ref().is_some_and(|w| w.turns_page(x, y));
                self.play_sound(if turns {
                    sf_sound::UiCue::PagingSpellbook
                } else {
                    sf_sound::UiCue::Click
                });
            }
            let mut close = false;
            let mut delete_quest = None;
            let view = self.char_view(world, hero);
            let mut event = None;
            if let Some(w) = self.window.as_mut() {
                if pressed {
                    match w.press(x, y, &view, &self.quest_data, &self.fonts) {
                        WindowClick::Close => close = true,
                        WindowClick::Delete(id) => delete_quest = Some(id),
                        WindowClick::Outside | WindowClick::Inside => {}
                    }
                } else {
                    event = w.release(x, y, &view);
                }
                self.touch_windows();
            }
            if let Some(id) = delete_quest {
                if self.delete_quest(id) {
                    self.play_sound(sf_sound::UiCue::MenuClose);
                }
            }
            if let Some(event) = event {
                self.apply_char_event(world, hero, event);
            }
            if close {
                self.play_sound(sf_sound::UiCue::MenuClose);
                self.toggle_inventory();
            }
            self.touch_windows();
            return true;
        }
        if self.controller.is_open() {
            if pressed {
                self.play_sound(sf_sound::UiCue::Click);
                let view = self.controller.view();
                // The exit hint ("ESC Exit", bottom right, round 62) closes the conversation
                // like the window's own close; a click on an answer row chooses it; anywhere
                // else skips the running turn. (A step with no answers ends the conversation
                // by itself, DIALOG-01-23; a click never ends it by accident between steps.)
                let cmds = if sf_ui::dialog::esc_row_at(&view, x, y) {
                    self.controller.script_end()
                } else {
                    match sf_ui::dialog::option_at(view.options.len(), x, y)
                        .and_then(|i| view.options.get(i))
                    {
                        Some(option) if self.controller.is_choosing() => {
                            self.controller.choose(option.id)
                        }
                        _ => {
                            self.controller.skip();
                            Vec::new()
                        }
                    }
                };
                self.apply(cmds, world, script, hero);
            }
            return true;
        }
        // The original portrait button is not drawn under a replacing document.
        if !self.hud.mod_ui_replaces_hud() && self.portrait_button(pressed) {
            if !pressed {
                self.play_sound(sf_sound::UiCue::Click);
            }
            return true;
        }
        // A mod UI button (`sf_ui::mod_ui`) is drawn over the HUD: it takes its clicks first.
        if self.mod_ui_button(pressed, x, y) {
            return true;
        }
        if pressed {
            if let Some(cell) = self.hud.minimap_cell_at(x, y) {
                self.centre = Some(cell);
                self.minimap_held = true;
                self.play_sound(sf_sound::UiCue::Click);
                return true;
            }
            if self.hud.blocks_pointer(x, y) {
                self.hud.pointer_down(x, y);
                return true;
            }
            false
        } else {
            if std::mem::take(&mut self.minimap_held) {
                return true;
            }
            let action = self.hud.pointer_up(x, y);
            if let Some(action) = action {
                self.actions.push(action);
                self.play_sound(sf_sound::UiCue::Click);
                return true;
            }
            self.hud.blocks_pointer(x, y)
        }
    }
}

/// The HUD action a document's built-in command is, for a mod UI button.
fn hud_action_of(command: sf_ui::mod_layout::Command) -> Option<HudAction> {
    use sf_ui::mod_layout::Command;
    Some(match command {
        Command::Options => HudAction::Options,
        Command::Monument => HudAction::Monument,
        Command::Formation => HudAction::Formation,
        Command::Inventory => HudAction::Inventory,
        Command::Avatar => HudAction::Avatar,
    })
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The link between the game and its HUD window.

use super::*;

impl Game {
    /// Show a line on the HUD (save and load results); without a HUD it goes to the log only.
    pub fn notice(&mut self, text: &str) {
        eprintln!("spellforce: {text}");
        if let Some(ui) = self.ui.as_mut() {
            ui.set_notice(text);
        }
    }

    /// Queue a line behind the HUD's current one (the engine's message queue, `0x0057FCD0`): the
    /// free-game trigger can post several lines in one pass. Without a HUD it goes to the log.
    pub fn queue_notice(&mut self, text: &str) {
        eprintln!("spellforce: {text}");
        if let Some(ui) = self.ui.as_mut() {
            ui.queue_notice(text);
        }
    }

    /// The HUD picture for a modal window's frozen background: no hover tooltip, no notice.
    pub fn clean_hud_snapshot(&mut self, viewport: (u32, u32)) -> Option<sf_render::HudLayer> {
        let (hero, ui) = (self.hero, self.ui.as_mut()?);
        ui.hud_snapshot_clean(viewport, &self.world, hero)
    }

    /// Queue a UI sample (the shell plays it once the tick's sounds are taken).
    pub(super) fn ui_sound(&mut self, cue: sf_sound::UiCue) {
        #[cfg(test)]
        self.sound_fx.asked.push(cue);
        if let Some(ui) = self.ui.as_mut() {
            ui.play_sound(cue);
        }
    }

    /// Attach the HUD and dialog UI.
    pub fn attach_ui(&mut self, mut ui: GameUi) {
        ui.set_extended_tooltips(self.settings.int("UserInterface", "ExtendedTooltips", 1) != 0);
        self.ui = Some(ui);
    }

    /// The UI, when one is attached.
    pub fn ui(&self) -> Option<&GameUi> {
        self.ui.as_ref()
    }

    /// The UI, mutably (the shell moves speech between it and the sound system).
    pub fn ui_mut(&mut self) -> Option<&mut GameUi> {
        self.ui.as_mut()
    }

    /// Mark the cells within `radius` of `cell` explored (0: the whole map), as a script's
    /// `RevealUnExplored` does.
    pub fn reveal_around(&mut self, cell: Cell, radius: u16) {
        if let Some(ui) = self.ui.as_mut() {
            if radius == 0 {
                ui.reveal_all(&mut self.world);
            } else {
                ui.reveal_around(&mut self.world, cell, radius);
            }
        }
    }

    /// Carry out a character window action on the hero (the smoke run's stand-in for a click).
    /// The UI queues the world writes and the game applies them here, so the caller sees the
    /// world the click made (MP-01-17).
    pub fn apply_char_event(&mut self, event: sf_ui::CharEvent) {
        if let Some(ui) = self.ui.as_mut() {
            ui.apply_char_event(&self.world, self.hero, event);
        }
        self.drain_ui_commands();
    }

    /// Order the hero to talk to the figure with script id `npc_id` (job 110, INPUT-01-05).
    /// Returns false when no such figure exists.
    pub fn order_talk(&mut self, npc_id: u32) -> bool {
        match self.world.find_npc(npc_id) {
            Some(slot) => {
                self.queue(sf_game::Command::Issue {
                    figure: self.hero,
                    order: sf_game::orders::Order::Talk { npc: slot },
                    mode: sf_game::orders::OrderMode::Now,
                });
                true
            }
            None => false,
        }
    }

    /// Pick the first offered dialog answer (the smoke run's stand-in for a click).
    pub fn ui_choose_first(&mut self) -> bool {
        let took = match self.ui.as_mut() {
            Some(ui) => ui.choose_first(&mut self.world, &mut self.script, self.hero),
            None => false,
        };
        self.drain_ui_commands();
        took
    }

    /// Offer a primary-button change to the UI; true when it consumed it. The window writes
    /// the UI queued apply here (MP-01-17).
    pub(super) fn ui_takes_click(&mut self, pressed: bool) -> bool {
        let keys = sf_ui::ClickKeys {
            shift: self.held.is(LiveKey::Shift),
            ctrl: self.held.is(LiveKey::Ctrl),
            alt: self.held.is(LiveKey::Alt),
        };
        let took = match self.ui.as_mut() {
            Some(ui) => {
                ui.set_click_keys(keys);
                ui.button(pressed, &mut self.world, &mut self.script, self.hero)
            }
            None => false,
        };
        self.drain_ui_commands();
        took
    }

    /// Act on what the UI produced: HUD button clicks and minimap requests.
    pub(super) fn handle_ui_outputs(&mut self) {
        let (actions, centre, rts_actions, clicks, travel, queue_actions) = {
            let Some(ui) = self.ui.as_mut() else {
                return;
            };
            (
                ui.take_actions(),
                ui.take_centre_request(),
                ui.take_rts_actions(),
                ui.take_portrait_clicks(),
                ui.take_travel_request(),
                ui.take_queue_actions(),
            )
        };
        for action in queue_actions {
            self.queue_action(action);
        }
        // A mod UI button's Lua handler (`sf_ui::mod_ui`): the document names the function, the
        // mod's script defined it, and the host runs it in the mod's own sandbox.
        let mod_ui = self
            .ui
            .as_mut()
            .map(GameUi::take_mod_ui)
            .unwrap_or_default();
        for name in mod_ui {
            let result = match self.script.as_mut() {
                Some(api) => api.call_ui_handler(&name),
                None => Err(format!("no script host for the mod UI handler '{name}'")),
            };
            match result {
                Ok(line) => {
                    if let Some(line) = line {
                        self.notice(&line);
                    }
                }
                Err(why) => self.notice(&format!("mod UI: {why}")),
            }
        }
        let requested = self.ui.as_mut().and_then(|ui| ui.take_select_request());
        if let Some(figure) = requested {
            // A character button of the inventory: select that character (UI-01-79).
            self.select(Some(figure));
        }
        for a in rts_actions {
            self.rts_action(a);
        }
        for (i, right) in clicks {
            self.portrait_click(i, right);
        }
        if let Some(row) = travel {
            self.travel_to_bind_point(row.platform, row.x, row.y);
            return;
        }
        for action in actions {
            match action {
                sf_ui::HudAction::Avatar => {
                    // Shift toggles, Ctrl takes the party (0x009F1B60, UI-01-322); a plain
                    // click selects the main character; the right click centres (ui157).
                    let shift = self.held.is(LiveKey::Shift);
                    let ctrl = self.held.is(LiveKey::Ctrl);
                    self.avatar_button_click(shift, ctrl);
                }
                sf_ui::HudAction::Inventory => {
                    if let Some(ui) = self.ui.as_mut() {
                        ui.toggle_inventory();
                    }
                }
                sf_ui::HudAction::HeroSlot(place) => {
                    let shift = self.held.is(LiveKey::Shift);
                    let ctrl = self.held.is(LiveKey::Ctrl);
                    self.hero_slot_click(usize::from(place), shift, ctrl);
                }
                sf_ui::HudAction::Command(slot) => self.arm_spell(slot),
                sf_ui::HudAction::QuickSpell(slot) => {
                    // The shown rows close up under a target filter: map back to the memory slot.
                    self.press_quick_cell(0, usize::from(slot));
                }
                sf_ui::HudAction::QuickHeroSpell { column, row } => {
                    self.press_quick_cell(usize::from(column), usize::from(row));
                }
                sf_ui::HudAction::Mode(mode) => self.strip_click(mode),
                sf_ui::HudAction::Stop => self.stop_selection(),
                sf_ui::HudAction::WorkerRace(race) => {
                    // A plain click adds the next available worker; **Ctrl + click selects every
                    // available worker of the race** (the owner's round-35 finding).
                    // Shift adds one more (Ctrl+Shift all), keeping the selection (ui28,
                    // 0x009F1B60).
                    let ctrl = self.held.is(sf_render::LiveKey::Ctrl);
                    if self.held.is(sf_render::LiveKey::Shift) {
                        self.add_race_workers(race, ctrl);
                    } else if ctrl {
                        self.select_all_workers(race);
                    } else {
                        self.select_next_worker(race);
                    }
                }
                sf_ui::HudAction::SelectArmy => self.select_army(),
                sf_ui::HudAction::GroupDefine(slot) => self.control_group_click(slot, true),
                sf_ui::HudAction::GroupSelect(slot) => self.control_group_click(slot, false),
                sf_ui::HudAction::BuildMenu => self.toggle_build_menu(),
                sf_ui::HudAction::BuildPick(kind) => {
                    self.choose_build(kind);
                }
                sf_ui::HudAction::BuildRace(race) => self.choose_build_race(race),
                sf_ui::HudAction::Formation => self.press_formation(),
                sf_ui::HudAction::Monument => self.monument_button(),
                sf_ui::HudAction::Options => {
                    // The "Menu" button of the top bar (UI-01-32).
                    self.open_menu();
                }
            }
        }
        if let Some((x, y)) = centre {
            // The minimap looks elsewhere: the follow camera lets go of the hero (draft).
            self.centre_camera_on(Cell::new(x, y));
        }
    }
}

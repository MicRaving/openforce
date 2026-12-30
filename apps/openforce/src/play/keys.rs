// SPDX-License-Identifier: GPL-3.0-or-later
//! The keyboard's in-game shortcuts (INPUT-02-KEYS).
//!
//! Every action the binding table names is carried out here. The camera's held keys are read per
//! frame (`camera_inputs`); the rest fire on the key press that [`Game::binding_of`] turns into a
//! [`sf_ui::Binding`]. Escape, the control-group digits (which act on the key-up, 0x009A01B0) and
//! the dialog answers keep their own paths in `play.rs`, where the engine has them.

use super::*;

use sf_game::figure::figure_flags;
use sf_ui::{Action, Binding, CommandMode, KeyMap};

/// The blow the kill command deals each figure (0x006FC935, 32000).
const KILL_DAMAGE: u16 = 32_000;

impl Game {
    /// The binding a physical key forms with the modifiers held now (INPUT-02-KEYS).
    pub(super) fn binding_of(&self, key: LiveKey) -> Binding {
        Binding {
            key,
            ctrl: self.held.is(LiveKey::Ctrl),
            shift: self.held.is(LiveKey::Shift),
            alt: self.held.is(LiveKey::Alt),
        }
    }

    /// The speed the player chose (CORE-01-15).
    pub fn chosen_speed(&self) -> f32 {
        self.speed.chosen()
    }

    /// The speed this frame ran at.
    pub fn running_speed(&self) -> f32 {
        self.speed_now
    }

    /// Whether something plays at its own pace and the game runs at 1x meanwhile: a network
    /// game, a cutscene, a dialog, the flight between maps, the death screen.
    pub(super) fn held_at_normal_speed(&self) -> bool {
        self.network_game()
            || self.in_cutscene()
            || self.cloak.is_some()
            || self.post_mortem.is_some()
            || self.ui.as_ref().is_some_and(GameUi::dialog_open)
    }

    /// Hosting or joined, or a free game started as a network game.
    fn network_game(&self) -> bool {
        self.mp.is_some() || self.session
    }

    /// One of the three speed keys. In a network game nothing changes, and the reason is said
    /// once.
    fn change_speed(&mut self, step: fn(&mut speed::GameSpeed)) {
        if self.network_game() {
            if self.speed.explain_network() {
                self.notice(&sf_ui::own_text::tr(sf_ui::game_speed::NETWORK));
            }
            return;
        }
        step(&mut self.speed);
        let text =
            sf_ui::own_text::tr_with(sf_ui::game_speed::LABEL, &speed::label(self.speed.chosen()));
        self.notice(&text);
    }

    /// The seconds the wall-clock animations run on, at the game speed.
    pub(super) fn animation_seconds(&self) -> f32 {
        crate::scenario::animation_seconds(self.started, self.sim_tick(), self.speed.offset())
    }

    /// The key bindings as the settings give them.
    pub fn keymap(&self) -> &KeyMap {
        &self.keymap
    }

    /// Whether the pause key has the sim standing still.
    pub fn paused(&self) -> bool {
        self.paused
    }

    /// The save or load the keyboard asked for, once (the shell owns the files).
    pub fn take_quick_action(&mut self) -> Option<QuickAction> {
        self.quick.take()
    }

    /// Carry out a bound action.
    pub(super) fn key_action(&mut self, action: Action) {
        let key_zoom_input = sf_config::f32(sf_config::camera::KEY_ZOOM_INPUT);
        match action {
            // The camera's held keys are read every frame by `camera_inputs`.
            Action::CameraPanForward
            | Action::CameraPanBack
            | Action::CameraPanLeft
            | Action::CameraPanRight
            | Action::CameraRotateLeft
            | Action::CameraRotateRight => {}
            Action::CameraZoomIn => self.zoom(-key_zoom_input),
            Action::CameraZoomOut => self.zoom(key_zoom_input),
            Action::CameraNorth => self.camera_north(),
            Action::CameraWalkLock => self.toggle_walk_lock(),
            Action::ToggleInventory => {
                if let Some(ui) = self.ui.as_mut() {
                    ui.toggle_inventory();
                }
            }
            Action::ToggleMonument => self.monument_button(),
            Action::SelectionStop => self.stop_selection(),
            Action::SelectionHold => self.strip_click(CommandMode::Hold),
            Action::DissolveFormation => self.dissolve_formation(),
            Action::TogglePause => self.toggle_pause(),
            Action::Quicksave => self.quick = Some(QuickAction::Save),
            Action::Quickload => self.quick = Some(QuickAction::Load),
            Action::OpenSaveMenu => self.quick = Some(QuickAction::OpenSaveMenu),
            Action::OpenLoadMenu => self.quick = Some(QuickAction::OpenLoadMenu),
            Action::SelectAvatar => {
                self.select(Some(self.hero));
                self.centre_on_hero();
            }
            // F1..F6 select the figure alone (0x009EFB20 reads no modifier): no Shift/Ctrl rule.
            // A second press while the hero already is the selection centres on it (ours,
            // UI-01-79; the button's left click no longer does, ui157 - the button centres on a
            // right click).
            Action::SelectHero(place) => {
                let before = self.selection.clone();
                self.hero_slot_click(usize::from(place), false, false);
                if before == self.selection && before.len() == 1 {
                    if let Some(hero) = self.hero_of_place(usize::from(place)) {
                        self.centre_on(hero);
                    }
                }
            }
            Action::SelectStrongestEnemy => self.select_strongest_enemy(true),
            // Space (0x009EFF30) first centres on the newest attack ping (0x00A2EED0); with none
            // it enters the battle-mode watch (the strongest hostile in view, our WatchFight).
            Action::WatchFight => self.watch_fight(),
            Action::MinimapSignal => self.minimap_signal(),
            Action::TogglePlayerList => self.toggle_player_list(),
            Action::KillSelection => self.ask_kill_selection(),
            // The reveal key of the health bars (ours, UI-01-43): held, not pressed - the marks
            // read it every frame (`bar_gate`), nothing happens on the press itself.
            Action::RevealHealthBars => {}
            Action::GroupToggle(slot) => self.group_toggle(usize::from(slot)),
            // HotbarKeys (idea from the mod): the key presses the slot's button, so it takes the
            // click's own path (INPUT-01-08, SPELL-01-30).
            Action::SpellSlot(slot) => self.arm_spell(slot),
            Action::TargetSpell(cell) => {
                // The shown cells close up under the target filter: map back to the memory slot,
                // as a click on the cell does. A cell the column does not show does nothing.
                self.press_quick_cell(0, usize::from(cell));
            }
            // Round 25: the quick bar's hero columns (HUD columns 2..6) press their cell as a
            // click does, with that hero as the caster.
            Action::HeroSpell { place, row } => {
                self.press_quick_cell(usize::from(place) + 1, usize::from(row));
            }
            // UICOMB-4 (ours): the build menu's key follows its button's rule - only while the
            // button is offered (a worker, the `GlobalBuildMenu` row on).
            Action::ToggleBuildMenu => {
                if self.ui.as_ref().is_some_and(|ui| ui.build_button_shown()) {
                    self.toggle_build_menu();
                }
            }
            Action::GameSpeedSlower => self.change_speed(speed::GameSpeed::slower),
            Action::GameSpeedFaster => self.change_speed(speed::GameSpeed::faster),
            Action::GameSpeedNormal => self.change_speed(speed::GameSpeed::normal),
            // The shell writes the file (it knows the folder), the game hands it the text.
            Action::DebugSaveShortcutList => {
                self.quick = Some(QuickAction::ShortcutList);
            }
            // The shell writes the picture (the window's capture path), so the game only asks.
            Action::DebugScreenshot | Action::DebugPrintScreen => {
                self.quick = Some(QuickAction::Screenshot);
            }
            Action::DebugTooltips => {
                let on = self.settings.int("UserInterface", "ExtendedTooltips", 1) != 0;
                self.settings
                    .set("UserInterface", "ExtendedTooltips", i32::from(!on));
                if let Some(ui) = self.ui.as_mut() {
                    ui.set_extended_tooltips(!on);
                }
                self.notice(if on {
                    "extended tooltips off"
                } else {
                    "extended tooltips on"
                });
            }
            Action::DebugTeleportAvatar => {
                let (x, y) = self.camera_cell();
                let owner = self.figure(self.hero).map_or(HERO_OWNER, |f| f.owner);
                if let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) {
                    self.queue(sf_game::Command::Teleport {
                        player: owner,
                        to: Cell::new(x, y),
                    });
                    self.notice("the avatar teleports");
                }
            }
            Action::DebugToggleMode => self.notice("the debug mode is a developer tool"),
        }
    }

    /// Numpad 0 (INPUT-02-07; `CUiGame` key-down 0x0099FEA0, KC 0x51): only in the shoulder view
    /// (camera mode 2) it toggles the sticky forward walk - on: the forward flag is set and the
    /// latch is taken, the zoom-out flag cleared; pressed again: forward is cleared and the
    /// latch released. In any other view the key does nothing.
    /// Stop the selection where it stands: the `C` key (`SelectionStop`) and a mod UI's Stop
    /// button (`UI-MOD-20`).
    pub(super) fn stop_selection(&mut self) {
        let group = self.order_group();
        for slot in &group {
            self.queue(sf_game::Command::Stop { figure: *slot });
        }
        eprintln!("spellforce: {} figure(s) stop", group.len());
    }

    fn toggle_walk_lock(&mut self) {
        if !self.camera.third_person {
            return;
        }
        self.walk_lock = !self.walk_lock;
    }

    /// The shoulder view's forward axis: +1 forward, -1 back, 0 none. A locked walk holds the
    /// forward flag whatever else is held (the camera update lets forward win over back).
    pub(super) fn walk_axis(&self) -> f32 {
        if self.walk_lock {
            return 1.0;
        }
        self.held.axis_actions(
            &self.keymap,
            Action::CameraPanForward,
            Action::CameraPanBack,
        )
    }

    /// A released key lets the walk lock go when it is a forward or back key (key-up 0x009A01B0
    /// clears the latch with W/Up and S/Down).
    pub(super) fn release_walk_lock(&mut self, key: sf_render::LiveKey) {
        if !self.walk_lock {
            return;
        }
        let ends = [Action::CameraPanForward, Action::CameraPanBack]
            .iter()
            .any(|&a| self.keymap.get(a).iter().any(|b| b.key == key));
        if ends {
            self.walk_lock = false;
        }
    }

    /// The text of the debug shortcut list (`Ctrl+Shift+L`, 0x00595580 writes `SHORTCUTS.TXT`):
    /// one line per action with its keys.
    pub fn shortcut_list_text(&self) -> String {
        let mut out = String::new();
        for info in sf_ui::ACTIONS {
            let keys = self
                .keymap
                .get(info.action)
                .iter()
                .map(sf_ui::Binding::text)
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!("{}\t{keys}\n", info.name));
        }
        out
    }

    /// T (or Home): set the view's heading to north (INPUT-02-KEYS; the engine eases it, ours
    /// jumps, draft). The key belongs to the standard camera (`0x0099FEA0` asks the camera's mode
    /// first): in the close-up view, a dialog or a cutscene it does nothing, so it never turns
    /// the walk of the avatar steered over its shoulder.
    fn camera_north(&mut self) {
        if self.camera.third_person
            || self.in_cutscene()
            || self.ui.as_ref().is_some_and(GameUi::dialog_open)
        {
            return;
        }
        self.camera.yaw = 0.0;
        self.camera.rotating = false;
    }

    /// P: stand the sim still, or let it run again. The HUD shows the pause banner while it
    /// stands (`<Cont>PauseDisp`, `ui_oth_border_paused.msb`, FEATURE-004); the notice line says
    /// only that the game runs again.
    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if !self.paused {
            self.notice("running");
        }
    }

    /// Space: centre on the newest kind-0 minimap ping while one is in its 60 s window
    /// (0x009EFF30 -> 0x00A2EED0); with none, take the strongest enemy the view shows (the
    /// battle-mode watch; 0x00910DE0's state 2).
    fn watch_fight(&mut self) {
        let now = self.world.tick;
        if let Some(cell) = self.ui.as_ref().and_then(|ui| ui.last_attack_ping(now)) {
            self.centre_camera_on(cell);
            return;
        }
        self.select_strongest_enemy(false);
    }

    /// Tab and Space: the strongest enemy the view shows. Space takes it (or centres on the
    /// avatar when nothing is in view, what the old Space did); Tab steps on to the next one
    /// (the manual's "repeated clicking allows you to click through all of them").
    fn select_strongest_enemy(&mut self, cycle: bool) {
        let list = self.visible_hostiles();
        if list.is_empty() {
            if !cycle {
                self.centre_on_hero();
            }
            return;
        }
        let index = if cycle {
            let current = self.selection.first().copied();
            current
                .and_then(|c| list.iter().position(|s| *s == c))
                .map_or(0, |i| (i + 1) % list.len())
        } else {
            0
        };
        let Some(&slot) = list.get(index) else {
            return;
        };
        self.select(Some(slot));
        self.centre_on(slot);
    }

    /// The hostile, living figures the view shows, strongest first (by level, then maximum life).
    fn visible_hostiles(&self) -> Vec<u16> {
        let Some(hero) = self.figure(self.hero) else {
            return Vec::new();
        };
        let (w, h) = (self.viewport.0 as f32, self.viewport.1 as f32);
        let mut out: Vec<(u16, u16, u16)> = Vec::new();
        for (slot, f) in self.figures() {
            if f.is_free()
                || f.has_flag(figure_flags::DEAD)
                || f.has_flag(figure_flags::TOWER)
                || !crate::looting::is_hostile(&self.world, hero, f)
                || !self.seen_by_player(slot)
            {
                continue;
            }
            let Some((px, py)) = self.screen_of(slot, self.viewport) else {
                continue;
            };
            if px < 0.0 || py < 0.0 || px >= w || py >= h {
                continue;
            }
            out.push((slot, u16::from(f.level), f.stats.life.max()));
        }
        out.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)).then(a.0.cmp(&b.0)));
        out.into_iter().map(|(slot, _, _)| slot).collect()
    }

    /// X: a signal on the minimap at the cell the view is centred on (the engine's "minimap
    /// signal", `CUiMain` 0x009e7550; the port rings it as a map alert).
    fn minimap_signal(&mut self) {
        let (x, y) = self.camera_cell();
        if let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) {
            if let Some(ui) = self.ui.as_mut() {
                ui.add_map_alert(Cell::new(x, y), sf_ui::alert_colour::NOTIFY);
            }
        }
    }

    /// K: ask before the player's own selection is destroyed (the engine's "kill selection",
    /// 0x009E7550 -> 0x009EF000): kind 10 for a building, kind 7 for figures. The avatar alone
    /// and a selection that is not the player's ask nothing.
    fn ask_kill_selection(&mut self) {
        if let Some(building) = self.rts.building {
            let own = self
                .world
                .rts
                .records
                .get(&building)
                .is_some_and(|r| r.owner == self.player() && r.health > 0);
            if own {
                self.ask(rtsplay::Asked::Destroy(building));
            }
            return;
        }
        if !kill_group(self.order_group(), self.hero).is_empty() {
            self.ask(rtsplay::Asked::KillFigures);
        }
    }

    /// The kill question's OK (command `0xFDF`): every living figure of the selection that is the
    /// player's takes the blow, the avatar excepted (0x006FC935 passes over kind 10), and the
    /// selection is cleared (0x009F03A0 -> 0x00A27990). A selected summon dies with it, which
    /// ends its upkeep (SPELL-01-27).
    pub(super) fn kill_selected_figures(&mut self) {
        let group = kill_group(self.order_group(), self.hero);
        for slot in &group {
            self.queue(sf_game::Command::Kill {
                figure: *slot,
                amount: KILL_DAMAGE,
            });
        }
        eprintln!("spellforce: {} own figure(s) destroyed", group.len());
        self.select(None);
    }

    /// Shift + n: add the group to the selection, or take it out when it is already all in it
    /// (the engine's "add/remove group from selection", `CUiMain` 0x009e7550 with the modifier
    /// matcher 0x00909cd0, where `kMnu_kmSHIFT` 3 means either shift key).
    fn group_toggle(&mut self, slot: usize) {
        let stored = self.ctrl_groups.get(slot).cloned().unwrap_or_default();
        let live: Vec<u16> = stored
            .into_iter()
            .filter(|s| {
                self.world
                    .figure(*s)
                    .is_some_and(|f| !f.is_free() && !f.has_flag(figure_flags::DEAD))
            })
            .collect();
        if live.is_empty() {
            return;
        }
        let all_in = live.iter().all(|s| self.selection.contains(s));
        let mut selection = self.selection.clone();
        if all_in {
            selection.retain(|s| !live.contains(s));
        } else {
            for s in live {
                if !selection.contains(&s) {
                    selection.push(s);
                }
            }
        }
        self.select_many(selection);
        self.last_group_key = Some((
            slot,
            if all_in {
                ctrlgroups::GroupKeyEffect::Untoggled
            } else {
                ctrlgroups::GroupKeyEffect::Toggled
            },
        ));
        self.refresh_control_groups();
    }

    /// Put the view on a figure's cell.
    fn centre_on(&mut self, slot: u16) {
        if let Some(f) = self.figure(slot) {
            self.camera.target = [
                f32::from(f.cell.x) * sf_render::std_camera::CELL_SIZE,
                f32::from(f.cell.y) * sf_render::std_camera::CELL_SIZE,
            ];
        }
    }
}

/// The figures the K key destroys: the player's selected figures without the avatar
/// (0x009EF000 refuses the avatar alone; ours leaves it out of a mixed selection too).
fn kill_group(selected: Vec<u16>, avatar: u16) -> Vec<u16> {
    selected.into_iter().filter(|s| *s != avatar).collect()
}

#[cfg(test)]
mod kill_tests {
    use super::kill_group;

    /// K on the avatar alone destroys nothing; on the avatar and its summon, the summon only.
    /// Base: the avatar was in the kill list (it died to its own K).
    #[test]
    fn k_never_destroys_the_avatar() {
        assert!(kill_group(vec![5], 5).is_empty());
        assert_eq!(kill_group(vec![5, 9], 5), vec![9]);
        assert_eq!(kill_group(vec![9, 12], 5), vec![9, 12]);
    }
}

/// The monument the button and the M key step to (O5-19, 0x009E6E30): the one after `current` in `own` (object order),
/// wrapping round; the first when none of them is selected; nothing when there is none.
pub(super) fn next_monument(own: &[u16], current: Option<u16>) -> Option<u16> {
    let at = current.and_then(|c| own.iter().position(|&m| m == c));
    match at {
        Some(i) => own.get((i + 1) % own.len()).copied(),
        None => own.first().copied(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod monument_key_tests {
    use super::next_monument;

    #[test]
    fn repeated_presses_cycle_through_the_claimed_monuments() {
        let own = [1285, 1290, 1301];
        let mut now = None;
        let mut seen = Vec::new();
        for _ in 0..5 {
            now = next_monument(&own, now);
            seen.push(now.unwrap());
        }
        assert_eq!(seen, [1285, 1290, 1301, 1285, 1290]);
    }

    #[test]
    fn a_selection_elsewhere_starts_at_the_first_and_none_stays_none() {
        assert_eq!(next_monument(&[5, 9], Some(77)), Some(5));
        assert_eq!(next_monument(&[], Some(5)), None);
        assert_eq!(next_monument(&[5], Some(5)), Some(5));
    }
}

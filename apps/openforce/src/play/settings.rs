// SPDX-License-Identifier: GPL-3.0-or-later
//! What the options dialog changes in the running game: the camera and the input (INPUT-01-16,
//! CAM-01). The sound settings are the shell's.

use super::*;

impl Game {
    /// Apply the settings the game reads: `BorderScroll`, `BorderScrollSpeed`, `RMBScroll`,
    /// `AutoNorth`, `InvertZoomKey` and `InvertMouselook`. Border scrolling also needs the
    /// command line to allow it (a headless or scenario run turns it off for good).
    ///
    /// `tuning` is the rules the run resolved from its mods (`Shell::tuning_rules`): a row never
    /// overrides a rule a mod forced (the two switches below OR it in).
    pub fn apply_settings(&mut self, s: &sf_ui::Settings, tuning: &sf_game::Rules) {
        self.settings = s.clone();
        // The key bindings (INPUT-02-KEYS): every shortcut is looked up here, never matched
        // against a hard-coded key.
        self.keymap = sf_ui::KeyMap::from_settings(s);
        let extended = s.int("UserInterface", "ExtendedTooltips", 1) != 0;
        if let Some(ui) = self.ui.as_mut() {
            ui.set_extended_tooltips(extended);
        }
        let on = |key: &str, default: i32| s.int("UserInterface", key, default) != 0;
        self.border_scroll = self.border_scroll_allowed && on("BorderScroll", 1);
        self.border_speed = s.int("UserInterface", "BorderScrollSpeed", 1000) as f32;
        self.rmb_scroll = on("RMBScroll", 1);
        self.camera.auto_north = on("AutoNorth", 1);
        self.camera.invert_zoom = on("InvertZoomKey", 0);
        self.camera.invert_look = on("InvertMouselook", 0);
        // The shine-through of the owned units behind trees and buildings (ours, UI-01).
        self.shine_through = s.int("Graphic", "ShowUnitsBehind", 1) != 0;
        // The global building menu button (ours, D13).
        let global_build = on("GlobalBuildMenu", 1);
        // The command bar above the portrait (ours, hud-r50): shown unless switched off.
        let command_bar = on("CommandBar", 1);
        // The extended status icons (ours, icons-r70, UI-01-81b): off unless asked for.
        let status_icons = sf_ui::options_statusicons::enabled(s);
        if let Some(ui) = self.ui.as_mut() {
            ui.set_global_build_menu(global_build);
            ui.set_command_bar(command_bar);
            ui.set_extended_status(status_icons);
        }
        // Ragdoll corpses (ours, H9): off unless asked for; the sim never reads it.
        self.ragdolls = s.int("Graphic", "Ragdolls", 0) != 0;
        // Facial animation (ours, FACE-01 / FACE-02-05): 0 off, 1 basic (FACE-01's procedural
        // face), 2 full (a modelled head asset up close where one exists). Default full.
        self.face.set_mode(s.int("Graphic", "FacialAnimation", 2));
        // HD models (ours, ASSETS-03-9): the shell switches the renderer; the game only keeps
        // the value for the probe. The sim never reads it. The Model quality row (r70; an old
        // file's `HDModels` key is migrated into it), on for High and Extreme.
        self.hd_models = sf_ui::options_levels::Graphics::of(s).hd_models;
        // Cloth physics (ours, figure-r41): capes and robe skirts swing; off unless asked for.
        sf_render::cloth::set_enabled(sf_ui::options_levels::Graphics::of(s).cloth);
        // The variety of figures (ours, IMPROVE-C2): shades, sizes, second deaths, the troll's
        // gestures; off unless asked for.
        self.set_figure_variety(sf_ui::options_variety::enabled(s));
        // The cut birds (restored content, BIRDS-01-10): off unless asked for; the sim never
        // reads it.
        sf_render::birds::set_enabled(sf_ui::options_birds::enabled(s));
        // The ground traces (ours, TRACES-01-9): drawing only.
        sf_render::ground_marks::set_enabled(sf_ui::options_traces::enabled(s));
        // Varied sounds (ours, SOUND-01-47..-52): what is heard only; the sim never reads it.
        self.sound_fx.varied = sf_ui::options_sound::enabled(s);
        // The wind's ambient particles (ours, RENDER-04 V-07) have no setting any more (owner
        // 2026-12-09, "it doesn't look good"): the effect is never switched on by the game.
        // The Expert page's rows (ours, `sf_ui::options_expert`): the Extreme light's numbers.
        sf_ui::options_expert::apply(s);
        // Dynamic buildings (ours, DESTRUCT-01): put together in parts and broken into them (the
        // default), or the engine's rise and sink.
        sf_render::collapse::set_pieces(sf_ui::options_collapse::enabled(s));
        // The HD textures switch (ours, ASSETS-02-CURATED): the art this game draws from prefers
        // the curated folder's upscaled textures. The art is shared with the scene, so the switch
        // takes effect on the next texture the art loads (the dialog's own art is not this one).
        let hd = crate::shell::hdtextures::enabled(s);
        if let Some(art) = self.figure_art() {
            // Through the shell's reader, so a scenario's `set hdtextures off` holds here too.
            art.set_hd_textures(hd);
        }
        // Texture quality acts in play (texswap36): Low and Medium differ in the sampler's lowest
        // mip, Medium and High in the files the scene's textures are made of. A change after the
        // first call makes the next scene hand-over re-shape the textures
        // ([`Game::drive_retier`]); the old renderer keeps drawing until the new one is ready.
        let tier = (hd, sf_ui::options_levels::Graphics::of(s).texture_low);
        if let Some(before) = self.texture_tier.filter(|before| *before != tier) {
            crate::shell::hdtextures::note(s);
            self.retier_due = true;
            // The ground's pictures are other files only when the HD tier moved.
            self.retier_ground |= before.0 != tier.0;
            self.scene_changed = Some(0);
        }
        self.texture_tier = Some(tier);
        // The dialog countershot camera (ours, dialog-r44; round 47: on by default, hard cuts).
        dialog_cam::set_countershot(s.int("Graphic", "DialogCamera", 1) != 0);
        // What the computer players know of the enemy (ours, AI-01-17b, owner decision 11-09
        // night): `Game.AiKnowledge` = 0 fair (its own fog, the default) or 1 faithful (the
        // engine's global influence layer). It changes what a seat knows, so the effective value
        // rides in the world's rules and thus in the rules hash a save records; a mod's
        // `sim.ai_knowledge` (rules scope) forces faithful over the player's row. Set, not ORed:
        // the row's off has to act at once.
        let knowledge = sf_ai::Knowledge::from_value(s.int("Game", "AiKnowledge", 0));
        self.ai_knowledge = knowledge;
        self.world.rules.ai_knowledge =
            tuning.ai_knowledge || knowledge == sf_ai::Knowledge::Faithful;
        if let Some(ai) = self.computer.as_mut() {
            ai.set_knowledge(knowledge);
        }
        // The campaign's difficulty (ours, owner 2026-11-15, docs/PARITY.md): the Game page's
        // first row becomes the world's difficulty byte - at the start, on a load (this runs
        // after both) and when the row changes. A free game keeps its lobby's level.
        if !self.world.is_free_game() {
            self.world
                .set_difficulty(sf_game::combat::campaign_difficulty(s.int(
                    "UserInterface",
                    "GameMode",
                    0,
                )));
        }
        // Auto-attack (ours, owner 2026-11-15, docs/PARITY.md): what the avatar and the heroes
        // start on their own - 0 off, 1 attack only, 2 attack and cast (defaults 0 and 2: the
        // avatar stands as the engine's does - owner 2026-11-21, O3-1 - the hero's is the original's).
        // **A networked session plays the avatar's OFF whatever this player's row says** (owner
        // 2026-11-28): the byte is hashed world state, so a session must not differ by a peer's
        // row - the install pins it at the attach too (`tie_settings_to_game`). A single game
        // keeps the row. The hero's byte stays the player's on every path.
        let mode = |key: &str, default: i32| {
            u8::try_from(s.int("Game", key, default).clamp(0, 2)).unwrap_or(0)
        };
        let avatar = if self.in_session() {
            0
        } else {
            mode("AvatarAutoAttack", 0)
        };
        self.queue(sf_game::Command::SetAutoAttack {
            avatar,
            hero: mode("HeroAutoAttack", 2),
        });
        // Our rule beyond the engine's: the avatar also walks at a shooter out of reach whenever
        // its mode is on (PARITY "Auto-attack"); the world itself defaults to the engine's.
        self.queue(sf_game::Command::SetAvatarChase { on: avatar >= 1 });
        // Friendly auras on allies (ours, r70, the AllyAuras mod by Somka; docs/PARITY.md): a
        // friendly aura also reaches the caster's friends, not only its owner's figures. Off by
        // default (the engine's pick, 0x0072FD40). It changes the sim, so the value rides in the
        // world's rules, in the save's tuning record (a loaded game keeps the rule it was saved
        // with - `Game::keep_allied_auras`, until the player moves this row) and in the rules
        // hash; a mod's `sim.allied_auras` forces it on over the row. Set, not ORed: turning the
        // row off acts at once.
        let row = s.int("Game", "AlliedAuras", 0);
        let kept = self
            .loaded_allied_auras
            .filter(|(then, _)| *then == row)
            .map(|(_, stored)| stored);
        self.world.rules.allied_auras = tuning.allied_auras || kept.unwrap_or(row != 0);
        // The staggered group-order planning (ours, PERF-01-STAGGER-18; owner 11-24): off is the
        // engine's rule, so a single game takes this row as it stands. A multiplayer game plays
        // the HOST's value, kept in `order_stagger_host` (a peer's row never moves a session);
        // the install set both. It changes the sim and is world state, not a global: the world
        // keeps the value, a save carries it and the world hash folds it while it is on. A setting
        // still travels as a command, like every other world write (MP-01-17): a single game
        // applies it here, a session at the tick every peer applies it.
        let stagger = self
            .order_stagger_host
            .unwrap_or_else(|| s.int("Game", "OrderStagger", 0) != 0);
        self.queue(sf_game::Command::SetOrderStagger { on: stagger });
        // "Formations fight on the way" (ours, FORMATION-01-11): off by default; world state, so it
        // travels as a command, and a session plays the host's value.
        let fight = self
            .formation_fight_host
            .unwrap_or_else(|| s.int("Game", "FormationFight", 0) != 0);
        self.queue(sf_game::Command::SetFormationFight { on: fight });
        // The remaining Game-page settings are kept in `self.settings` for the HUD and the
        // scenario probes; their consumers are not decoded yet (see docs/spec/UI-01.md).
    }

    /// What the camera and input settings are now, for the scenario probes.
    pub fn settings_probe(&self) -> serde_json::Value {
        let hd_figures = sf_render::hd_models::loaded_matching(|stem| {
            sf_meshhd::Category::of_name(stem) == sf_meshhd::Category::Figure
        });
        serde_json::json!({
            "border_scroll": self.border_scroll,
            "border_speed": self.border_speed,
            "rmb_scroll": self.rmb_scroll,
            "auto_north": self.camera.auto_north,
            "invert_zoom": self.camera.invert_zoom,
            "invert_look": self.camera.invert_look,
            "extended_tooltips": self.settings.int("UserInterface", "ExtendedTooltips", 1) != 0,
            "show_hit_info": self.settings.int("Graphic", "ShowHitInfo", 3),
            "health_bars": self.settings.int("Graphic", "HealthBars", 1),
            "health_bars_level": sf_ui::options_health::HealthBars::from_value(
                self.settings.int("Graphic", "HealthBars", 1),
            )
            .name(),
            "health_bars_shown": self.bar_gate().level
                != sf_render::marks::HealthBars::Never
                && (self.bar_gate().level != sf_render::marks::HealthBars::OnKey
                    || self.bar_gate().reveal_held),
            "health_reveal_held": self.bar_gate().reveal_held,
            // The bars this frame's marks draw (the gate applied to the collected bars): 0 when
            // the level or the key hides them all.
            "health_bars_drawn": self
                .build_marks(self.viewport)
                .bars
                .iter()
                .filter(|b| self.bar_gate().shows(b))
                .count(),
            // The drawn bars of figures at full life: `When hurt` draws none, `Always` every one.
            "health_bars_full_drawn": self
                .build_marks(self.viewport)
                .bars
                .iter()
                .filter(|b| b.ratio >= 1.0 && self.bar_gate().shows(b))
                .count(),
            "weather_effects": self.settings.int("Graphic", "WeatherEffects", 1),
            "show_units_behind": self.settings.int("Graphic", "ShowUnitsBehind", 1),
            "global_build_menu": self.settings.int("UserInterface", "GlobalBuildMenu", 1),
            "command_bar": self.settings.int("UserInterface", "CommandBar", 1),
            "command_bar_shown": self.ui.as_ref().is_some_and(GameUi::command_bar),
            "extended_status_icons": self.ui.as_ref().is_some_and(GameUi::extended_status),
            "ragdolls": self.ragdolls,
            "figure_variety": sf_render::figure_look::enabled(),
            // The avatars' and heroes' own behaviour the Game page's two rows steer (ours, owner
            // 2026-11-15, PARITY "Auto-attack"): the world's modes, i.e. what the sim does now,
            // not only what the file holds - a load that skipped `apply_settings` read 0/2 here
            // while the file said 2 (settingsload20).
            "avatar_auto_attack": self.world.auto_attack.avatar,
            "hero_auto_attack": self.world.auto_attack.hero,
            "avatar_chase": self.world.avatar_chase,
            "scout_voices": self.scout_voices_on(),
            "attack_voices": self.attack_voices_on(),
            // The renderer's switches as the process holds them: the graphics rows, applied at the
            // start and on an Accept (`Shell::apply_render_settings`). A probe that wants "in
            // effect" rather than "in the file" reads these.
            "cloth": sf_render::cloth::enabled(),
            "collapse_pieces": sf_render::collapse::pieces(),
            "hd_textures_setting": self
                .figure_art()
                .is_some_and(|art| art.has_hd_texture_setting()),
            "hd_models_setting": sf_render::hd_models::hd_models_enabled(),
            // The last in-play Texture quality switch (texswap36): the scene's textures that
            // changed file shape, their estimated GPU MiB before and after, and the CPU time.
            "retier_busy": self.retier_busy(),
            "retier": self.last_retier.as_ref().map(|r| serde_json::json!({
                "textures": r.textures,
                "mib_before": r.bytes_before as f64 / 1048576.0,
                "mib_after": r.bytes_after as f64 / 1048576.0,
                "ground": r.ground,
                "ms": r.ms,
            })),
            "scene_textures_max_side": self
                .live
                .scene
                .textures
                .iter()
                .map(|t| t.width.max(t.height))
                .max()
                .unwrap_or(0),
            // O5-42: the refined figure files in use, their triangles, and the segments per edge
            // the game folder's figures have (0: unknown).
            "hd_figures_loaded": hd_figures.0,
            "hd_figure_triangles": hd_figures.1,
            // The fewest segments installed (the set High draws; 0: unknown) and whether the
            // 4-segment figures of Extreme are there too.
            "figure_segments_installed":
                sf_ui::options_levels::installed_figure_segments().first().copied().unwrap_or(0),
            "figure_segments_extreme": sf_ui::options_levels::extreme_available(),
            "texture_low": sf_render::quality::texture_min_lod() > 0.0,
            "shadows": match sf_render::quality::shadows() {
                sf_render::quality::Shadows::Simple => "simple",
                sf_render::quality::Shadows::Normal => "normal",
                sf_render::quality::Shadows::High => "high",
            },
            "modern_light": sf_render::quality::light_override(),
            "modern_point_lights": sf_render::quality::modern_point_lights(),
            "extreme_lights": sf_render::quality::extreme_lights(),
            "mirror_off": sf_render::quality::mirror_off(),
            "mirror_half": sf_render::mirror_half(),
            "anisotropy": sf_render::anisotropy_in_effect(),
            // RND-10: the engine row the renderer reads, as the process holds it.
            "adorn_mode": sf_render::objects::adorn_mode(),
            "classic_water": sf_render::classic::classic().water,
            "classic_sky": sf_render::classic::classic().sky,
            "classic_light": sf_render::classic::classic().light,
            "facial_animation": self.face.mode,
            "face": self.face_probe(),
            "hd_models": self.hd_models,
            "game_mode": self.settings.int("UserInterface", "GameMode", 0),
            "ai_knowledge": self.ai_knowledge.name(),
            "allied_auras": self.world.rules.allied_auras,
            "order_stagger": self.world.order_stagger(),
            "formation_fight": self.world.formation_fight(),
            "menu_paused_ticks": self.menu_paused_ticks,
            "paused": self.paused(),
            // The renderer's point between two ticks: it must stand still while the game is held.
            "tick_alpha": self.fixed.alpha(),
            "keys_default": self.keymap().is_default(),
            "drop_point": self.drop_point_on(),
            "drop_cells": self.drop_point_cells().iter().map(|(c, s)| serde_json::json!([c.x, c.y, format!("{s:?}")])).collect::<Vec<_>>(),
        })
    }

    /// The allied-auras rule the world was built with - a loaded save's stored value or the rule
    /// a map change keeps - and the row value at that moment: `apply_settings` keeps the rule
    /// until the player moves the row (`docs/PARITY.md` "Allied auras"). A fresh game calls
    /// nothing and starts on the row.
    pub fn keep_allied_auras(&mut self, row: i32, stored: bool) {
        self.loaded_allied_auras = Some((row, stored));
    }

    /// The order-stagger value a multiplayer world plays (ours, PERF-01-STAGGER-18, owner 11-24),
    /// kept against the peer's own `Game.OrderStagger` row: `Some` for a session (the host's value
    /// at a fresh start, the save's own at a checkpoint), `None` for a single game, where the row
    /// decides. Set by the install, before [`Game::apply_settings`] runs.
    pub fn keep_order_stagger(&mut self, host: Option<bool>) {
        self.order_stagger_host = host;
    }

    /// The "Formations fight on the way" value a multiplayer world plays (ours, FORMATION-01-11),
    /// kept against the peer's own row, like [`Game::keep_order_stagger`].
    pub fn keep_formation_fight(&mut self, host: Option<bool>) {
        self.formation_fight_host = host;
    }

    /// Whether the game menu or the options dialog is up (the game pauses).
    pub fn menu_open(&self) -> bool {
        self.ui.as_ref().is_some_and(GameUi::menu_open)
    }

    /// Open the game menu (Escape, or the HUD's "Menu" button, INPUT-01-14). False without a HUD
    /// or the dialog's art.
    /// `view` is the window's size in pixels: the dialog's resolution box shows it when the stored
    /// size is another (S-010a).
    pub fn open_menu_now(&mut self, view: (u32, u32)) -> bool {
        let settings = self.settings.clone().with_live_window(view);
        // Let go of what the pointer was doing: the menu takes the buttons.
        self.right = None;
        self.middle_down = false;
        self.raw_motion = false;
        self.left_chord = false;
        self.left_press = None;
        self.ui.as_mut().is_some_and(|ui| ui.open_menu(&settings))
    }

    /// The HUD's "Menu" button: the menu opens once the shell has read the view back for the save
    /// screenshot (r66 shell-r66; Escape and the save keys already wait, `shell/thumb.rs`).
    pub fn open_menu(&mut self) -> bool {
        self.ui.as_mut().is_some_and(GameUi::request_menu)
    }

    /// Whether a requested menu waits for the shell (see [`Game::open_menu`]).
    pub fn menu_requested(&self) -> bool {
        self.ui.as_ref().is_some_and(GameUi::menu_requested)
    }

    /// What the menu reported since the last call (the shell acts on it).
    pub fn take_menu_events(&mut self) -> Vec<sf_ui::OptionsEvent> {
        self.ui
            .as_mut()
            .map(GameUi::take_menu_events)
            .unwrap_or_default()
    }

    /// One input event while the menu is up: the pointer, the left button and Escape are the
    /// dialog's, the other keys only keep the modifier state.
    pub(super) fn menu_event(&mut self, event: LiveEvent, viewport: (u32, u32)) {
        let Some(ui) = self.ui.as_mut() else {
            return;
        };
        match event {
            LiveEvent::Cursor { x, y } => {
                self.cursor = Some((x, y));
                ui.pointer_move(viewport, Some((x, y)));
            }
            LiveEvent::CursorLeft => {
                self.cursor = None;
                ui.pointer_move(viewport, None);
            }
            LiveEvent::Button {
                button: LiveButton::Left,
                pressed,
            } => {
                ui.button(pressed, &mut self.world, &mut self.script, self.hero);
            }
            LiveEvent::Key {
                key: LiveKey::Escape,
                pressed: true,
            } => ui.menu_escape(),
            LiveEvent::Key { key, pressed } => {
                // The Controls page captures the key for a rebind (INPUT-02-KEYS); any other key
                // only keeps the modifier state for the game.
                if !ui.menu_key_event(key, pressed) {
                    self.held.set(key, pressed);
                }
            }
            LiveEvent::Focus(focused) => self.focused = focused,
            // The Mods tab's list scrolls under the wheel in a game as it does in the main menu.
            LiveEvent::Wheel(notches) => {
                ui.wheel(notches);
            }
            _ => {}
        }
    }
}

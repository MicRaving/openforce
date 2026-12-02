// SPDX-License-Identifier: GPL-3.0-or-later
//! The main menu: its screen image and the pointer.

use super::*;

/// The pending-update banner (owner 2026-11-28): one strip over the menu or the free-game
/// panel, with the release's tag and the two buttons the player can press. It is a layer over
/// the screen's picture, like the travel bar, so the menu's kept picture is never rebuilt for it.
/// The caller keeps the picture (one per window size and text): the window uploads it once.
pub(super) fn banner_frame(
    fonts: &FontSet,
    viewport: (u32, u32),
    text: &str,
) -> Option<std::sync::Arc<sf_render::gpu::Frame>> {
    let width = viewport.0.max(1);
    let height = viewport.1.max(1);
    let mut surface = sf_render::hud::Surface::new(width, height).ok()?;
    surface.fill([0, 0, 0, 0]);
    let layout = crate::pending::BannerLayout::for_width(width);
    surface.fill_rect(
        sf_render::hud::Rect::new(0, 0, width, layout.height),
        [10, 12, 16, 214],
    );
    surface.fill_rect(
        sf_render::hud::Rect::new(0, layout.height as i32 - 1, width, 1),
        [208, 184, 104, 190],
    );
    let face = fonts.get(6)?;
    let top = 9;
    face.draw_text_tinted(&mut surface, 16, top, text, [244, 236, 208]);
    face.draw_text_tinted(&mut surface, layout.later.0, top, "Later", [255, 246, 121]);
    face.draw_text_tinted(
        &mut surface,
        layout.details.0,
        top,
        "Details",
        [255, 246, 121],
    );
    Some(std::sync::Arc::new(surface.into_frame()))
}

/// The main menu: its screen and the faces it draws with.
pub(super) struct MenuUi {
    /// The screen's widget tree and its kept window-sized picture (UI-TREE-08).
    pub(super) kept: sf_ui::tree::Kept<MenuAction>,
}

impl MenuUi {
    pub(super) fn new(tree: sf_ui::tree::Tree<MenuAction>) -> Self {
        Self {
            kept: sf_ui::tree::Kept::new(tree),
        }
    }

    /// Whether the Quickload button is hidden now.
    pub(super) fn quickload_hidden(&self) -> bool {
        let tree = self.kept.tree();
        tree.id(&main_menu::button_path(main_menu::QUICKLOAD_TAG))
            .and_then(|id| tree.node(id))
            .is_none_or(|n| n.is_hidden())
    }

    /// Hide or show Quickload: a setter, the damage is that one button's area.
    pub(super) fn set_quickload_hidden(&mut self, hidden: bool) {
        let path = main_menu::button_path(main_menu::QUICKLOAD_TAG);
        if let Some(id) = self.kept.tree().id(&path) {
            self.kept.tree_mut().set_hidden(id, hidden);
        }
    }
}

impl Shell {
    /// Draw the current screen as a window-sized image. The 1024x768 layouts fill the whole
    /// window, each axis on its own (`UI-01-02`, widescreen rule); menus, character creation and
    /// the loading screen are drawn at window resolution.
    pub(super) fn screen_image(
        &mut self,
        viewport: (u32, u32),
    ) -> R<std::sync::Arc<sf_render::gpu::Frame>> {
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        self.image_patch = None;
        self.fonts_for(view.height)?;
        let Some((_, fonts)) = self.ui_fonts.as_ref() else {
            return Err(err(ErrorKind::Schema, "no screen fonts"));
        };
        match self.phase {
            Phase::MainMenu => {
                // The Custom Campaigns screen is up over the menu (MOD-02-17).
                if let Some(ui) = self.custom_ui.as_mut() {
                    return ui.screen.image(fonts, view);
                }
                let Some(menu) = self.menu.as_mut() else {
                    return Err(err(ErrorKind::Schema, "no menu"));
                };
                let began = std::time::Instant::now();
                let frame = menu.kept.image(fonts, view)?;
                if crate::perf_probe::profiling()
                    && menu.kept.last_painted() != Some(sf_ui::tree::Painted::Reused)
                {
                    eprintln!(
                        "profile: main menu picture ({:?}) in {:.1} ms",
                        menu.kept.last_painted(),
                        began.elapsed().as_secs_f64() * 1000.0
                    );
                }
                Ok(frame)
            }
            Phase::Options => self.options_image(view),
            Phase::PreGame => self.pregame_image(view),
            Phase::FreeGame => self.free_game_image(view),
            Phase::Statistics => self.statistics_image(view),
            Phase::Mods => self.mods_image(view),
            Phase::CharCreate => {
                // On the predefined panel the preview shows the picked template's hero (P4).
                let picked = self.picked_predefined_preview();
                let Some(ui) = self.creator.as_mut() else {
                    return Err(err(ErrorKind::Schema, "no creation screen"));
                };
                // The kept picture with what changed repainted in it; the text-dependent offsets
                // follow the fonts of this window (UI-TREE-14).
                let began = std::time::Instant::now();
                let frame = ui.screen.image(fonts, view)?;
                if crate::perf_probe::profiling()
                    && ui.screen.last_painted() != Some(sf_ui::tree::Painted::Reused)
                {
                    eprintln!(
                        "profile: creation screen picture ({:?}) in {:.1} ms",
                        ui.screen.last_painted(),
                        began.elapsed().as_secs_f64() * 1000.0
                    );
                }
                // The 3-D hero goes over the panel, every frame (it is idle-animated).
                if let (Some(preview), Some(boot)) = (ui.preview.as_mut(), self.boot.as_ref()) {
                    // Face chosen: the face and shoulders - on the create **and** the predefined
                    // panel (PLAY-01-20/-21; pt-bow3 Y1).
                    preview.face_close_up = super::creation::preview_face_close_up(&ui.screen);
                    let dressed = match picked {
                        Some((key, figure, choice)) => {
                            if preview.shown == Some(key) {
                                Ok(())
                            } else {
                                preview.show(key, Some(figure), &choice)
                            }
                        }
                        None => preview.update(ui.screen.choice(), &boot.catalogs, None),
                    };
                    let shown = dressed.and_then(|()| {
                        preview.draw_patch(&frame, view, sf_ui::charcreate::preview_rect())
                    });
                    match shown {
                        Ok(patch) => self.image_patch = patch,
                        Err(e) => {
                            eprintln!("spellforce: note: hero preview failed: {e}");
                            ui.preview = None;
                        }
                    }
                }
                Ok(frame)
            }
            _ => {
                if self.loading_ui.is_none() {
                    let mut loader =
                        ui_loader(&self.options.install, self.options.corpus.as_deref());
                    // The screen's picture is the slot's (UI-01-22): the base campaign's for
                    // slot 0 and free game, the addon ones for slots 1 and 2. A map change
                    // draws the frozen world with the thin bar instead and never reaches this
                    // screen. A mod that names this map in its `sfsf/screens.json` gives the
                    // mesh the screen draws instead (DOC-05, SFSF's `createSplashScreen`).
                    let backdrop = self.mod_loading_screen();
                    let screen = sf_ui::loading::build_with_backdrop(
                        &mut loader,
                        self.game_type.loading_index(),
                        backdrop.as_deref(),
                        sf_ui::loading::LoadStep::InitializingPlatform.text(),
                    )?;
                    self.loading_ui = Some(LoadingUi {
                        screen,
                        cache: None,
                    });
                }
                let Some(ui) = self.loading_ui.as_mut() else {
                    return Err(err(ErrorKind::Schema, "no loading screen"));
                };
                if let Some((v, frame)) = &ui.cache {
                    if *v == view {
                        return Ok(frame.clone());
                    }
                }
                let (surface, _) =
                    sf_ui::render_filling(&ui.screen, fonts, view.width, view.height)?;
                let frame = surface.into_frame();
                let frame = std::sync::Arc::new(frame);
                ui.cache = Some((view, std::sync::Arc::clone(&frame)));
                Ok(frame)
            }
        }
    }

    pub(super) fn menu_pointer(&mut self, viewport: (u32, u32), pressed: Option<bool>) {
        if self.custom_ui.is_some() {
            self.custom_pointer(viewport, pressed);
            return;
        }
        if pressed.is_some() && self.pending_banner_press() {
            return;
        }
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let at = view.to_canvas(self.cursor.0 as i32, self.cursor.1 as i32);
        let (x, y) = at.unwrap_or((-1, -1));
        let mut action = None;
        if let Some(menu) = self.menu.as_mut() {
            // One route through the tree: a move over a button with no hover skin damages
            // nothing (`UI-01-06`: the menus pass no hover mesh), a press or a release damages
            // the buttons whose skin changes, and `Kept::image` repaints exactly those
            // (perf2-r39; UI-TREE-04).
            action = menu.kept.pointer(x, y, pressed);
        }
        if let Some(action) = action {
            self.menu_action(action);
        }
    }

    /// A scenario fixture: the pending-update marker the background check would have written
    /// (`setup pending_update TAG`), in the run's own temporary folder.
    pub(crate) fn pending_fixture(&mut self, tag: &str) -> Result<(), String> {
        self.pending.fixture(tag, None)
    }

    /// A scenario fixture: the automatic-update setting a real start reads from the install's
    /// settings file (`setup pending_automatic on|off`).
    pub(crate) fn pending_set_automatic(&mut self, on: bool) {
        self.pending.set_automatic(on);
    }

    /// The tag the pending banner names, for the scenario probe (`update.tag`).
    pub(crate) fn pending_tag(&self) -> Option<&str> {
        self.pending.tag()
    }

    /// The banner's line, for the scenario probe (`update.banner`).
    pub(crate) fn pending_banner(&self) -> Option<String> {
        self.pending.banner()
    }

    /// A press on the pending-update banner: Later hides it for this session, Details opens the
    /// launcher, the strip's text does nothing. `true` when the press belongs to the banner (so
    /// the menu beneath it never sees it).
    pub(super) fn pending_banner_press(&mut self) -> bool {
        if self.pending.banner().is_none() {
            return false;
        }
        let layout = crate::pending::BannerLayout::for_width(self.last_viewport.0);
        match layout.hit(self.cursor.0 as i32, self.cursor.1 as i32) {
            None => false,
            Some(crate::pending::BannerButton::None) => true,
            Some(crate::pending::BannerButton::Later) => {
                self.pending.dismiss();
                self.note("update: banner dismissed for this session".to_string());
                true
            }
            Some(crate::pending::BannerButton::Details) => {
                if let Err(e) = self.pending.open_launcher() {
                    self.note(format!("update details: {e}"));
                }
                true
            }
        }
    }

    pub(super) fn menu_action(&mut self, action: MenuAction) {
        match action {
            MenuAction::StartCampaign(campaign) => {
                // The tag is the slot (PLAY-01-01): it selects the start map, the starter kit,
                // the save folder, the loading picture and the slot's intro/extro.
                let slot = match campaign {
                    sf_ui::Campaign::OrderOfDawn => 0,
                    sf_ui::Campaign::BreathOfWinter => 1,
                    sf_ui::Campaign::ShadowOfThePhoenix => 2,
                };
                self.note(format!("menu: Campaign slot {slot}"));
                self.game_type = GameType::from_campaign(campaign);
                self.sotp_side = false;
                self.sotp_template = None;
                self.imported = false;
                // The start-flow timeline's anchor (campload-r46): every milestone's profile
                // line counts from this click, to the first frame with the avatar drawn.
                self.campaign_started_at = Some(Instant::now());
                self.profile_campaign_start("campaign button clicked");
                // The intro converts in the background from here, so the character screen's own
                // time pays for it (VID-1, video21).
                self.prefetch_intro();
                // The tutorial is the slot-0 flow: the engine's skip getter returns "skip" for
                // the addon slots whatever the box says (PLAY-01-06).
                if slot != 0 {
                    self.tutorial = false;
                }
                if self.options.load.is_some() {
                    // A save carries its own hero: no character is created.
                    self.start_loading();
                } else if let Err(e) = self.open_pregame() {
                    self.note(format!("cannot open the pre-game screen: {e}"));
                }
            }
            MenuAction::FreeGame => {
                // Free game is not a slot (PLAY-01-01): it reuses slot 0's folder, plays no
                // campaign movie and names its saves after the map. The engine opens the
                // pre-load screen's free-game panel here; OpenForce's map/template panel is
                // PP-5a, so a start needs the map given another way.
                self.game_type = GameType::FreeGame;
                self.tutorial = false;
                self.imported = false;
                self.sotp_template = None;
                // A launch with `--map` starts that map directly (the scenarios' fixture);
                // otherwise the free-game screen picks the map, the players and the hero.
                match self.launch_map.clone() {
                    Some(map) => {
                        self.note(format!(
                            "menu: Free game on {} (no starter kit, the save names the map)",
                            map.display()
                        ));
                        self.free_start = None;
                        self.start_loading();
                    }
                    None => {
                        // The hero comes first (UI-01-66): the creation screen in the free
                        // game's mode, then the lobby.
                        // r60: the character screen is the campaign's pre-load screen in the
                        // free-game mode (create / saved / predefined), then the lobby.
                        self.note("menu: Free game");
                        self.free_start = None;
                        self.free_predefined_first = false;
                        if let Err(e) = self.open_pregame() {
                            self.note(format!("cannot open the hero step: {e}"));
                        }
                    }
                }
            }
            MenuAction::CustomCampaigns => {
                // OpenForce's replacement for Multiplayer's slot (MOD-02-16): the list of the
                // SFSF-format campaigns found on disk.
                self.open_custom_campaigns();
            }
            MenuAction::Credits => {
                // The credits movie (PLAY-01-12): videos\credits, and back to the menu.
                self.note("menu: Credits");
                self.play_video("credits", VideoNext::Menu);
            }
            MenuAction::Quit => {
                self.note("menu: Exit");
                self.exit = true;
                self.enter(Phase::Quit);
            }
            MenuAction::Options => {
                self.note("menu: Options");
                self.open_options_screen();
            }
            MenuAction::Quickload => self.menu_quickload(),
        }
    }
}

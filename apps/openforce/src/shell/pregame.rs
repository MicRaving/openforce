// SPDX-License-Identifier: GPL-3.0-or-later
//! The pre-game screen (`CUiMenuPreLoad`, UI-01-21 / UI-01-65): the campaign's entry screen.
//!
//! The menu's campaign buttons open this screen (the engine's `CAppMenu::ProcessState`,
//! UI-01-14). Its left panel holds the character choices, its right panel the saved-games list
//! (round 41's campaign layout, `Screenshots/campaign.png`). The list is a [`sf_ui::SaveLoadWindow`]
//! in the pregame style, kept in `Shell::saveload` while the screen is up, so the load and delete
//! paths of the save/load window serve it unchanged (`saving.rs`).

use super::*;

/// The pre-game screen: its widget tree, the picture kept of it and the overlays painted over it
/// (the saved-games list, the import panel, the question box; UI-TREE-14). The screen is built
/// once per campaign slot and reused (`J6`: the build loads the frame's art, 200 ms on the
/// window thread).
pub(super) struct PregameUi {
    pub(super) screen: sf_ui::Pregame,
    /// The slot the screen was built for (its background, title and first choice).
    pub(super) slot: Option<u8>,
    /// The save list's header (`MOD-02-43`): the slot's own string, or a custom
    /// campaign's. Part of the screen's identity, so a vanilla slot-0 screen is not reused for a
    /// custom campaign (which shares the slot but names its own header).
    pub(super) title: sf_ui::PreTitle,
}

impl Shell {
    /// MainMenu -> PreGame: the campaign's pre-game screen (PLAY-01-01's slot selects the
    /// background, the title and the first choice). Entering the screen builds its saved-games
    /// list (`Shell::enter` -> `ensure_pregame_list`).
    pub(super) fn open_pregame(&mut self) -> R<()> {
        // Already on its way: the screen is installed (or lent to the worker for its picture) and
        // the phase switches when the frame comes back (perf-r48). A click that asks again - the
        // harness re-issues it until the phase changes - must not start a second build.
        if self.pending_pregame_picture || self.pending_pregame_ready {
            return Ok(());
        }
        let slot = self.game_type.campaign_slot();
        // The save list's header (`MOD-02-43`): a custom campaign names its own, so a
        // screen built for the vanilla slot is not the same screen.
        let title = self.pregame_title();
        let custom_start = matches!(title, sf_ui::PreTitle::Campaign { .. });
        // The screen is static per slot: reuse the built one (`J6`; rebuilding it cost ~200 ms
        // of art loading on the window thread for every Campaign click).
        if self
            .pregame
            .as_ref()
            .is_some_and(|ui| ui.slot == slot && ui.title == title)
        {
            // The screen comes back as it was left: the pointer is off its buttons, so its
            // kept picture (which shows none hovered) still holds, apart from what the tree's
            // damage reports (menuperf-r59).
            if let Some(ui) = self.pregame.as_mut() {
                ui.screen.pointer(-1, -1, None);
            }
            self.finish_pregame_open();
            return Ok(());
        }
        // The warmer may have built and rendered it already (J6): then the click costs nothing.
        // A custom campaign's screen carries its own header, which the warmed slot screen (built
        // before the campaign was chosen) does not, so that one is built here.
        let view = Viewport::new(self.last_viewport.0.max(1), self.last_viewport.1.max(1));
        let warm_began = std::time::Instant::now();
        if !custom_start && self.take_warm_pregame(slot, view) {
            if crate::perf_probe::profiling() {
                eprintln!(
                    "profile: pre-game click: warm screen taken in {:.1} ms",
                    warm_began.elapsed().as_secs_f64() * 1000.0
                );
            }
            self.finish_pregame_open();
            return Ok(());
        }
        // Not ready: ask the worker and stay on this screen until it is (`next_frame` switches).
        // The click never blocks the window thread.
        if self.warmer.is_some() && !custom_start {
            // The screen is out for its hero (`prepare_warm_hero`): it comes back by itself.
            let coming = self.hero_prep.get(&slot) == Some(&false);
            if crate::perf_probe::profiling() {
                eprintln!(
                    "profile: pre-game click: screen not warm, waiting for the worker{}",
                    if coming { " (hero repaint)" } else { "" }
                );
            }
            if !coming {
                self.request_screen(super::warm::WarmRequest::Pregame(slot));
            }
            self.pending_pregame = Some(slot);
            self.note("pre-game: the screen is being built");
            return Ok(());
        }
        let screen = {
            self.note_window_build();
            let Some(boot) = self.boot.as_ref() else {
                return Err(err(
                    ErrorKind::Schema,
                    "the pre-game screen opens after boot",
                ));
            };
            let mut loader = self.asset_loader();
            sf_ui::Pregame::new_with_title(
                &mut loader,
                &boot.strings,
                boot.addons,
                slot,
                title.clone(),
            )?
        };
        self.pregame = Some(PregameUi {
            screen,
            slot,
            title,
        });
        self.finish_pregame_open();
        Ok(())
    }

    /// [`Self::open_pregame`]'s header: a custom campaign's manifest names it, the vanilla slot
    /// its own string (`MOD-02-43`).
    fn pregame_title(&self) -> sf_ui::PreTitle {
        match &self.custom {
            Some(custom) => sf_ui::PreTitle::Campaign {
                id: custom.title_id,
                name: custom.name.clone(),
            },
            None => sf_ui::PreTitle::Slot(self.game_type.campaign_slot()),
        }
    }

    /// The save list's header text the pre-game screen currently names (the probe's
    /// `custom.title`), `None` before the screen is built.
    pub(crate) fn pregame_title_text(&self) -> Option<String> {
        let ui = self.pregame.as_ref()?;
        let strings = &self.boot.as_ref()?.strings;
        Some(ui.title.resolve(strings))
    }

    /// The screen is installed: ask for its saved-games rows and switch to the screen. The
    /// original paints the screen with its list already filled; an empty list (and an empty
    /// character panel) that pops in a few frames later looks broken (the owner's round-47
    /// finding). So while the rows are still on the worker the phase stays MainMenu and
    /// [`Shell::resolve_pending_screens`] switches once they are in.
    pub(super) fn finish_pregame_open(&mut self) {
        // Parse this slot's save rows off the window thread (J6): the list would otherwise read
        // and parse every save on the window thread (~1.5 s).
        self.request_save_rows();
        // The Shadow of the Phoenix's import list reads the base campaign's saves: parse them on
        // the worker now, so the Import Character click finds them ready (UI-01-84, hud-r50).
        if self.pregame.as_ref().is_some_and(|ui| ui.slot == Some(2)) {
            self.request_import_rows();
        }
        if self.warmer.is_some() && !self.warm_rows.contains_key(&self.save_list_dirs()) {
            self.pending_pregame_rows = true;
            return;
        }
        if self.warmer.is_none() {
            // No worker: the click does the whole open itself, as it always has (a headless run's
            // steps stay exactly as they were).
            let view = Viewport::new(self.last_viewport.0.max(1), self.last_viewport.1.max(1));
            self.open_pregame_ready(view);
            return;
        }
        // Installed on the next frame, not here: the click's event handler must not carry the
        // list's install and the picture's hand-over (`resolve_pending_screens`).
        self.pending_pregame_ready = true;
    }

    /// The screen, its list and its rows are ready: have the window picture drawn off the window
    /// thread and switch to the screen when it comes back (perf-r48). The picture is the frame,
    /// the panels and the saved-games list drawn over the whole window - 550-600 ms of CPU
    /// rasterising at 1280x720 - and it used to run in the first PreGame frame. Without a warm
    /// worker (a headless run, the warm-up not started) the window thread draws it as before.
    pub(super) fn open_pregame_ready(&mut self, view: Viewport) {
        // Install the list and its rows exactly as `enter(Phase::PreGame)` does, so the picture
        // holds them (the owner's round-47 rule: no list that pops in later).
        let began = std::time::Instant::now();
        if let Err(e) = self.ensure_pregame_list() {
            self.note(format!("pre-game list: {e}"));
        }
        let list_ms = began.elapsed().as_secs_f64() * 1000.0;
        self.sync_hero_widgets();
        if crate::perf_probe::profiling() {
            eprintln!(
                "profile: pre-game open: list {list_ms:.1} ms, hero widgets {:.1} ms",
                began.elapsed().as_secs_f64() * 1000.0 - list_ms
            );
        }
        if self.lend_pregame(view) {
            self.pending_pregame_picture = true;
            return;
        }
        self.pregame_up = true;
        self.enter(Phase::PreGame);
    }

    /// Hand the screen and its list to the warm worker for one picture. `false` when there is no
    /// worker (or it is gone): the caller draws the picture itself.
    fn lend_pregame(&mut self, view: Viewport) -> bool {
        let Some(fast) = self.warmer.as_ref().map(|w| w.fast.clone()) else {
            return false;
        };
        let Some(mut ui) = self.pregame.take() else {
            return false;
        };
        let Some(list) = self.saveload.take() else {
            self.pregame = Some(ui);
            return false;
        };
        // What changed on the screen since its picture (the hero's name and arrows, the list that
        // comes in) is measured here with the window's fonts: the worker repaints exactly those
        // areas in the kept picture and draws the list's rows in them (menuperf-r59).
        let _ = self.fonts_for(view.height);
        if let Some((_, fonts)) = self.ui_fonts.as_ref() {
            let shown = Some(&list.window).filter(|w| w.style() == sf_ui::ListStyle::Pregame);
            ui.screen.prepare(fonts, view, shown);
        }
        let lend = super::warm::PregameLend {
            slot: ui.slot,
            title: ui.title,
            screen: ui.screen,
            list,
            view,
        };
        match fast.send(super::warm::WarmRequest::PregamePicture(Box::new(lend))) {
            Ok(()) => true,
            Err(std::sync::mpsc::SendError(req)) => {
                // The worker stopped between the check and the send: take them back.
                if let super::warm::WarmRequest::PregamePicture(boxed) = req {
                    let lend = *boxed;
                    self.pregame = Some(PregameUi {
                        screen: lend.screen,
                        slot: lend.slot,
                        title: lend.title,
                    });
                    self.saveload = Some(lend.list);
                }
                false
            }
        }
    }

    /// The window picture of the pre-game screen: the screen, with the saved-games list over
    /// its right panel.
    pub(super) fn pregame_image(
        &mut self,
        view: Viewport,
    ) -> R<std::sync::Arc<sf_render::gpu::Frame>> {
        let began = std::time::Instant::now();
        self.fonts_for(view.height)?;
        let fonts_ms = began.elapsed().as_secs_f64() * 1000.0;
        let rows_pending = self.saveload.as_ref().is_some_and(|ui| !ui.rows_ready);
        if rows_pending {
            self.sync_pregame_rows();
        }
        let rows_ms = began.elapsed().as_secs_f64() * 1000.0 - fonts_ms;
        self.sync_hero_widgets();
        let hero_ms = began.elapsed().as_secs_f64() * 1000.0 - fonts_ms - rows_ms;
        if crate::perf_probe::profiling() {
            eprintln!(
                "profile: pregame image fonts {fonts_ms:.1} ms, rows {rows_ms:.1} ms (pending {rows_pending}), hero widgets {hero_ms:.1} ms"
            );
        }
        let list = self
            .saveload
            .as_ref()
            .map(|u| &u.window)
            .filter(|w| w.style() == sf_ui::ListStyle::Pregame);
        let (Some(ui), Some((_, fonts))) = (self.pregame.as_mut(), self.ui_fonts.as_ref()) else {
            return Err(err(ErrorKind::Schema, "no pre-game screen"));
        };
        // The kept picture with what changed repainted in it (UI-TREE-14).
        let frame = ui.screen.image(fonts, view, list)?;
        if crate::perf_probe::profiling()
            && ui.screen.last_painted() != Some(sf_ui::tree::Painted::Reused)
        {
            eprintln!(
                "profile: pregame picture ({:?}) in {:.1} ms",
                ui.screen.last_painted(),
                began.elapsed().as_secs_f64() * 1000.0
            );
        }
        self.image_patch = self.hero_preview_patch(&frame, view);
        Ok(frame)
    }

    /// The pre-game screen's pointer: move, press or release at the cursor. A point over a
    /// button goes to the screen; any other point on the screen goes to the saved-games list
    /// (its rows and its info), so a press there changes the list's selection.
    pub(super) fn pregame_pointer(&mut self, viewport: (u32, u32), pressed: Option<bool>) {
        self.last_viewport = viewport;
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let at = view.to_canvas(self.cursor.0 as i32, self.cursor.1 as i32);
        let (x, y) = at.unwrap_or((-1, -1));
        let mut action = None;
        let mut list_event = None;
        let over_button = self
            .pregame
            .as_ref()
            .is_some_and(|m| m.screen.tree().hit(x, y).is_some());
        let confirming = self
            .pregame
            .as_ref()
            .is_some_and(|m| m.screen.confirm_open());
        // The saved-game list is the load panel's: hidden (and deaf) under the import panel.
        let importing = self
            .pregame
            .as_ref()
            .is_some_and(|m| m.screen.import_open());
        let list_here = !over_button
            && !confirming
            && !importing
            && self
                .saveload
                .as_ref()
                .is_some_and(|u| u.window.style() == sf_ui::ListStyle::Pregame);
        if let Some(ui) = self.pregame.as_mut() {
            // One route through the tree: a press or a release damages the buttons it touched
            // (perf2-r39) and the import panel's own changes (a row's highlight, the Back that
            // closes it); the saved-games list below reports its own (UI-TREE-14).
            action = ui.screen.pointer(x, y, pressed);
            if pressed.is_some() && list_here {
                ui.screen.touch_list();
            }
        }
        if list_here {
            if let Some(ui) = self.saveload.as_mut() {
                match pressed {
                    None => ui.window.pointer_move(x, y),
                    Some(true) => ui.window.pointer_down(x, y),
                    Some(false) => list_event = ui.window.pointer_up(x, y),
                }
            }
        }
        if let Some(action) = action {
            self.pregame_action(action);
        }
        if let Some(ev) = list_event {
            self.save_load_outcome(ev);
        }
    }

    /// What a pre-game control does. The engine's start paths are `0x00A06990` (the choice) and
    /// `0x00A06620` (Accept); OpenForce routes each control to the flow it already has.
    pub(super) fn pregame_action(&mut self, action: sf_ui::PregameAction) {
        use sf_ui::PregameAction;
        // An action may change the saved-games list (a delete's question, a hero stepped): its
        // area repaints. The screen's own nodes and overlays report their changes themselves.
        if !matches!(action, PregameAction::NewCharacter) {
            if let Some(ui) = self.pregame.as_mut() {
                ui.screen.touch_list();
            }
        }
        // The left-hand buttons stay live under the import panel (P1): choosing the predefined
        // heroes or a new character replaces it.
        if matches!(
            action,
            PregameAction::NewCharacter | PregameAction::PredefinedCharacter
        ) {
            if let Some(ui) = self.pregame.as_mut().filter(|ui| ui.screen.import_open()) {
                ui.screen.close_import();
            }
        }
        match action {
            PregameAction::NewCharacter => {
                // Slot 0/1: the create panel (`0x00A08A50(2)`).
                self.note("pre-game: new character".to_string());
                // The screen stays up behind the creation screen: its Back returns here
                // (`creation_outcome`); only Cancel/Back leaves it (`open_menu` clears it).
                if let Err(e) = self.open_creator() {
                    self.note(format!("cannot open character creation: {e}"));
                }
            }
            PregameAction::ImportCharacter => {
                // Tag 0 on the Shadow of the Phoenix: the engine's import panel
                // (`<>m_pCntImportChar`, Init `0x009FAE50`), a list of the base campaign's
                // characters to bring into the add-on. A real panel, not a route to the
                // creation screen (the brief's J5).
                let entries = self.import_entries();
                if let Some(ui) = self.pregame.as_mut() {
                    ui.screen.open_import(entries);
                }
                self.note("pre-game: import character");
            }
            PregameAction::ImportAvatar => {
                // The Accept/Import on the import panel: start the add-on with the chosen
                // avatar (PLAY-01-10's imported start, start mode 3).
                let Some(entry) = self
                    .pregame
                    .as_ref()
                    .and_then(|ui| ui.screen.import_choice().cloned())
                else {
                    self.note("pre-game: no importable avatar selected");
                    return;
                };
                if let Some(ui) = self.pregame.as_mut() {
                    ui.screen.close_import();
                }
                self.import_avatar(entry);
            }
            PregameAction::PredefinedCharacter => {
                // The engine's predefined-hero panel (`cntPredefinedChar`, built round 47 item
                // 12): the shipped heroes of `figure_template(s)\predefined\pds_01..03.des`.
                match self.predefined_panel() {
                    Ok(()) => self.note("pre-game: predefined character"),
                    Err(e) => {
                        self.note(format!("predefined character: {e}"));
                        // The panel needs its templates: fall back to the saved-character
                        // list (the import path) without one.
                        if let Err(e) = self.open_creator() {
                            self.note(format!("cannot open the hero list: {e}"));
                        } else if let Some(ui) = self.creator.as_mut() {
                            let _ = ui.screen.act(sf_ui::CharAction::ToggleMode);
                        }
                    }
                }
            }
            PregameAction::PreviousHero => self.pregame_step_hero(-1),
            PregameAction::NextHero => self.pregame_step_hero(1),
            PregameAction::DeleteCharacter => {
                // The engine raises its confirm dialog (`0x00A06990` case 4, text 0x1B30); the
                // hero goes only on the OK (`0x00A07260`).
                if let Some(name) = self.pregame_heroes.current().map(str::to_string) {
                    // A hero none of whose savegames lie in a folder OpenForce writes to cannot
                    // be deleted (SAVE-01-D1): say so instead of asking.
                    let plan = self.hero_deletion(&name, true);
                    let refused = plan.as_ref().is_none_or(|p| p.removed.is_empty());
                    if let Some(ui) = self.pregame.as_mut() {
                        if refused {
                            ui.screen.open_notice(
                                "This hero's savegames lie in the original game's folder. OpenForce never deletes there.",
                            );
                        } else {
                            ui.screen.open_confirm();
                        }
                    }
                    self.note(if refused {
                        "pre-game: delete character refused (nothing of it in OpenForce's save folder)"
                    } else {
                        "pre-game: delete character, asking"
                    });
                } else {
                    self.note("pre-game: no hero to delete");
                }
            }
            PregameAction::ConfirmDelete => {
                if let Some(ui) = self.pregame.as_mut() {
                    ui.screen.close_confirm();
                }
                self.delete_current_hero();
            }
            PregameAction::CancelDelete => {
                if let Some(ui) = self.pregame.as_mut() {
                    ui.screen.close_confirm();
                }
                self.note("pre-game: delete character cancelled");
            }
            PregameAction::DeleteSave => {
                // Ours: the list's own confirm (the first press asks, the second deletes).
                let event = self
                    .saveload
                    .as_mut()
                    .and_then(|ui| ui.window.delete_request());
                if let Some(ev) = event {
                    self.save_load_outcome(ev);
                }
            }
            PregameAction::LoadGame => {
                // Ours: load the selected save from the list (the Load Game button and the
                // Accept check).
                let event = self
                    .saveload
                    .as_ref()
                    .and_then(|ui| ui.window.load_request());
                match event {
                    Some(ev) => self.save_load_outcome(ev),
                    None => self.note("pre-game: select a saved game first"),
                }
            }
            PregameAction::Back => {
                self.note("pre-game: back to the menu");
                self.pregame_up = false;
                self.saveload = None;
                if let Err(e) = self.open_menu() {
                    self.note(format!("cannot reopen the menu: {e}"));
                    self.exit = true;
                }
            }
        }
    }

    /// Whether the import panel is open (the scenario probe, `pregame.import`).
    pub(crate) fn pregame_import_open(&self) -> bool {
        self.pregame
            .as_ref()
            .is_some_and(|ui| ui.screen.import_open())
    }

    /// The import panel's picked row and whether its Accept answers (`pregame.import_row`).
    pub(crate) fn pregame_import_row(&self) -> Option<(usize, bool)> {
        let screen = &self.pregame.as_ref()?.screen;
        Some((screen.import_selected()?, screen.import_choice().is_some()))
    }

    /// The avatars the SotP import panel can offer (the engine's import list
    /// `<>m_pSGImportChar`, `CUiMenuPreLoad` Init `0x009FAE50`): the base campaign's saved
    /// characters. Ours: the players named by the Order of Dawn save folders (the install's own
    /// `save\` root and the original's `Documents\SpellForce\SAVE`), one row per name at the
    /// highest level a save gives (the engine's detail labels read the record's name, class and
    /// school; our saves carry the name and level).
    fn import_entries(&mut self) -> Vec<sf_ui::ImportEntry> {
        let dirs = self.import_panel_dirs();
        // The rows the warm worker parsed when the screen opened (`request_import_rows`); only
        // without a worker, or when the click beats it, are they parsed here (the per-file cache
        // is shared with the load list, so a second pass over the same folders is cheap).
        let rows = match self.warm_rows.get(&dirs) {
            Some(rows) => crate::saves::from_rows(rows.clone()),
            None => {
                self.note("pre-game: import rows parsed in line (the worker had not finished)");
                crate::saves::import_rows(&dirs)
            }
        };
        importable(rows, self.my_tuning().as_ref())
    }

    /// Ask the warm worker to parse the import list's saves (the same job as the save list's
    /// rows, `WarmRequest::SaveRows`, kept by folder set; the per-file cache is shared), once.
    fn request_import_rows(&mut self) {
        if self.warmer.is_none() {
            return;
        }
        let dirs = self.import_panel_dirs();
        if self.warm_rows.contains_key(&dirs) || !self.rows_requested.insert(dirs.clone()) {
            return;
        }
        let stamp = self.rows_stamp.get(&dirs).copied().unwrap_or(0);
        self.request_screen(super::warm::WarmRequest::SaveRows(dirs, stamp));
    }

    /// The folders the import panel's two passes list (`0x00A09870`: the save folder, then its
    /// `campaign2\`; SAVE-01-78): OpenForce's own save root first - where this
    /// game writes the heroes a player raised - then [`Shell::import_dirs`], each with its
    /// `campaign2` folder. A folder's walk leaves the add-on folders below it out, so the
    /// second pass's folder is named by itself. A game variant lists its own saves alone
    /// (MOD-02-34).
    pub(super) fn import_panel_dirs(&self) -> Vec<std::path::PathBuf> {
        let mut roots: Vec<std::path::PathBuf> = self
            .save_dir_of(GameType::OrderOfDawn, false)
            .into_iter()
            .collect();
        if self.variant.is_none() {
            roots.extend(self.import_dirs());
        }
        let mut dirs = Vec::new();
        for root in roots {
            let second = root.join("campaign2");
            for dir in [Some(root), second.is_dir().then_some(second)]
                .into_iter()
                .flatten()
            {
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
        }
        dirs
    }

    /// The base campaign's save folders the import list reads: the install's own `save\` root
    /// and the original's `Documents\SpellForce\SAVE`.
    pub(super) fn import_dirs(&self) -> Vec<std::path::PathBuf> {
        // A scenario's save fixture (`--save-sources`, kb-r63c item 1) reads its copies and no
        // folder of the machine's own.
        if let Some(sources) = &self.options.save_sources {
            return sources.clone();
        }
        // A portable copy keeps its saves (and its saved characters) beside the exe: that folder
        // is read first, then the install's own `save\` and the original's `Documents`.
        let mut dirs: Vec<std::path::PathBuf> =
            crate::saves::portable_save_dir().into_iter().collect();
        dirs.push(self.options.install.join("save"));
        if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
            let root = std::path::PathBuf::from(home)
                .join("Documents")
                .join("SpellForce")
                .join("SAVE");
            if root.is_dir() {
                dirs.push(root);
            }
        }
        dirs
    }

    /// Start the add-on campaign with `entry`'s avatar, imported: no template, no tutorial, the
    /// add-on's own first map (PLAY-01-10, start mode 3), as the creation screen's
    /// saved-character pick sets (`creation_outcome`'s `CharOutcome::Start` branch). The list's
    /// pass picks the side: a hero of the base campaign starts on P201 with the Phoenix Stone, one
    /// of the first add-on on P202 with the Shadow Blade (`0x00595E10` case 9).
    pub(super) fn import_avatar(&mut self, entry: sf_ui::ImportEntry) {
        // The original's avatar: read from the picked row's own savegame (its player database;
        // a character file's block if the row ever names one): sheet, school, worn items,
        // experience, spells and rune board (SAVE-01-81, SAVE-01-75). Only when that file
        // cannot be read does the name and level stand alone.
        let found =
            crate::saves::import_from_savegame(std::path::Path::new(&entry.path), entry.second);
        let choice = match &found {
            Some(avatar) => {
                self.note(format!("pre-game: imported {}", avatar.summary()));
                avatar.choice.clone()
            }
            None => {
                self.note(format!(
                    "pre-game: no readable avatar data for {}; only name and level are used",
                    entry.name
                ));
                sf_game::avatar::AvatarChoice {
                    name: entry.name.clone(),
                    level: u8::try_from(entry.level).unwrap_or(1).max(1),
                    ..sf_game::avatar::AvatarChoice::default()
                }
            }
        };
        self.import_carry = found.map(std::sync::Arc::new);
        self.avatar = Some(choice);
        self.imported = true;
        self.sotp_template = None;
        self.sotp_side = entry.second;
        self.tutorial = false;
        self.stash_preview();
        self.note(format!(
            "start: {}.map, imported hero ({})",
            if entry.second {
                "P202_City_Of_Souls"
            } else {
                "P201_Blackwater_Coast"
            },
            entry.name
        ));
        self.profile_campaign_start("imported character");
        self.play_intro_then_load();
    }
}

/// The lowest avatar level the add-on's import panel offers: both folder passes of its list
/// (0x00A09870 -> 0x00A09B70) read each save with the minimum 0x19 (0x005802B0 keeps a save
/// only when the avatar's level reaches it, SAVE-01-64).
const IMPORT_MIN_LEVEL: u8 = 25;

/// The engine's mod-check label text (`CUiMenuPreLoad` Init `0x009FAE50`): shown when the picked
/// save's mod records differ from the running configuration, and the Accept is disabled
/// (`0x00A0A470`; UI-01-84). OpenForce compares the save's tuning record with the running game's
/// (`SaveTuning` / `mod_mismatch`), since our saves keep OpenForce mods in the extras record and
/// leave the engine's `0x1B5A` mod list empty.
const IMPORT_MOD_CHECK_NOTE: &str = "This avatar was created using a mod configuration different \
     from the current configuration, and cannot be loaded.";

/// The import panel's entries out of the folders' savegame rows: one row per save (the engine
/// lists the saves, not one row per hero), in the folders' order - the base folder's pass
/// first, then the add-on folder's - and only saves whose avatar reaches
/// [`IMPORT_MIN_LEVEL`] (`0x005802B0` keeps a save when `minimum <= level`). A save whose tuning
/// differs from `run` carries the engine's mod-check note, which disables its Accept
/// (`0x00A0A470`, `0x0078A1B0`).
fn importable(
    rows: Vec<(sf_ui::SaveRow, bool)>,
    run: Option<&sf_ui::SaveTuning>,
) -> Vec<sf_ui::ImportEntry> {
    rows.into_iter()
        .filter(|(row, _)| !row.is_char && !row.player.is_empty() && row.level >= IMPORT_MIN_LEVEL)
        .map(|(row, second)| sf_ui::ImportEntry {
            label: row.label,
            timestamp: row.timestamp,
            name: row.player,
            level: u32::from(row.level),
            note: if sf_ui::mod_mismatch(row.tuning.as_ref(), run).is_some() {
                IMPORT_MOD_CHECK_NOTE.to_string()
            } else {
                String::new()
            },
            second,
            path: row.path,
            equipment: row.equipment,
            look: row.look,
        })
        .collect()
}

#[cfg(test)]
mod import_tests {
    use super::*;

    fn row(player: &str, level: u8, path: &str, is_char: bool) -> sf_ui::SaveRow {
        sf_ui::SaveRow {
            label: "AUTOSAVE".to_string(),
            map: "(new character)".to_string(),
            level,
            timestamp: 0,
            is_char,
            player: player.to_string(),
            frame: None,
            equipment: Vec::new(),
            look: None,
            damaged: None,
            tuning: None,
            path: path.to_string(),
        }
    }

    #[test]
    fn the_import_panel_lists_savegames_of_level_25_and_up_in_two_passes() {
        // The engine lists the saves (a hero can appear twice) and never a character save
        // (`save\char\` is a subfolder its `save\*.sav` sweep does not reach).
        let mut modded = row("Modded", 30, r"D:\s\Modded.sav", false);
        modded.tuning = Some(sf_ui::SaveTuning {
            mods: vec!["MyMod".to_string()],
            rules_hash: 0x1234,
            mods_hash: "aa11".to_string(),
        });
        let entries = importable(
            vec![
                (row("Below", 24, r"D:\s\Below.sav", false), false),
                (row("Exact", 25, r"D:\s\Exact25.sav", false), false),
                (row("Exact", 31, r"D:\s\campaign2\Exact31.sav", false), true),
                (row("CharacterSave", 40, r"D:\s\CHAR\C.sav", true), false),
                (modded, false),
            ],
            None,
        );
        let offered: Vec<(String, u32, bool, String, bool)> = entries
            .into_iter()
            .map(|e| {
                let ok = e.compatible();
                (e.name, e.level, e.second, e.path, ok)
            })
            .collect();
        assert_eq!(
            offered,
            [
                (
                    "Exact".to_string(),
                    25,
                    false,
                    r"D:\s\Exact25.sav".to_string(),
                    true
                ),
                (
                    "Exact".to_string(),
                    31,
                    true,
                    r"D:\s\campaign2\Exact31.sav".to_string(),
                    true
                ),
                (
                    "Modded".to_string(),
                    30,
                    false,
                    r"D:\s\Modded.sav".to_string(),
                    false
                )
            ],
            "one row per save, the base folder's pass first, the add-on folder's flagged, each \
             row carrying its own save; a save played under another mod configuration fails the \
             mod check"
        );
    }

    /// `0x00A0A470` -> `0x0078A1B0` and the label `m_pLblImportCharModCheck` (`0x009FAE50`,
    /// UI-01-84, round 2 rest239): a picked save whose mod configuration differs from the running
    /// game's shows the engine's note and disables its Accept; the same configuration passes, and
    /// a plain save is compatible with a plain game.
    #[test]
    fn the_import_mod_check_follows_the_saves_tuning_against_the_running_game() {
        let tuning = |mods: &[&str], rules: u64, hash: &str| sf_ui::SaveTuning {
            mods: mods.iter().map(|s| (*s).to_string()).collect(),
            rules_hash: rules,
            mods_hash: hash.to_string(),
        };
        let modded = |player: &str, tuning: Option<sf_ui::SaveTuning>| {
            let mut save = row(player, 30, r"D:\s\save.sav", false);
            save.tuning = tuning;
            (save, false)
        };
        let mod_a = tuning(&["ModA"], 0x11, "aa11");
        let mod_b = tuning(&["ModB"], 0x22, "bb22");
        let same_run = Some(&mod_a);
        let entries = importable(
            vec![
                modded("Plain", None),
                modded("ModA", Some(mod_a.clone())),
                modded("ModB", Some(mod_b)),
            ],
            same_run,
        );
        let outcomes: Vec<(String, bool)> = entries
            .into_iter()
            .map(|e| {
                let ok = e.compatible();
                (e.note, ok)
            })
            .collect();
        assert_eq!(
            outcomes,
            vec![
                (
                    IMPORT_MOD_CHECK_NOTE.to_string(),
                    false,
                    // a plain save under mods mismatches (the original's empty against
                    // non-empty mod list)
                ),
                (String::new(), true),
                (IMPORT_MOD_CHECK_NOTE.to_string(), false),
            ],
            "the same mods and rules pass; a different or plain configuration fails"
        );
        // Plain game with a plain save: no note either way.
        let entries = importable(vec![modded("Plain", None)], None);
        assert!(entries.iter().all(|e| e.note.is_empty() && e.compatible()));
        // A modded save imported into the plain game fails the check too.
        let entries = importable(vec![modded("ModA", Some(mod_a))], None);
        assert!(entries
            .iter()
            .all(|e| e.note == IMPORT_MOD_CHECK_NOTE && !e.compatible()));
    }

    /// The engine's Accept starts the game from the **picked row** (`0x00A097B0` copies that
    /// row's save and its data into the start record), so a pick imports its own file, not the
    /// best save of the same hero name. Two retail saves of one hero at different levels give
    /// their own level each.
    #[test]
    fn each_import_row_imports_its_own_save() {
        let rig = std::env::var_os("OPENFORCE_T001_SAVES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(
                    r"D:\spellforce_reconstruction\Rust\target\rig\saves\T-001",
                )
            });
        let start = rig.join("Grarg~000_Greyfell start.sav");
        let levelup = rig.join("Grarg~000_Greyfell levelup.sav");
        if !start.is_file() || !levelup.is_file() {
            println!("skip: the T-001 rig saves are absent");
            return;
        }
        let (Some(a), Some(b)) = (
            crate::saves::import_from_savegame(&start, false),
            crate::saves::import_from_savegame(&levelup, false),
        ) else {
            println!("skip: a T-001 save's avatar did not read");
            return;
        };
        assert_eq!((a.choice.name.as_str(), a.choice.level), ("Grarg", 1));
        assert_eq!((b.choice.name.as_str(), b.choice.level), ("Grarg", 2));
        // The row shows the same person the import makes (UI-01-84: the save's own head and sex).
        for (path, avatar) in [(&start, &a), (&levelup, &b)] {
            assert_eq!(
                crate::saves::row_from_file(path)
                    .look
                    .map(|look| (look.female, look.head)),
                Some((avatar.choice.female, avatar.choice.head))
            );
        }
        assert_ne!(
            a.choice.level, b.choice.level,
            "each pick gives its own save's level"
        );
        // The savegame's player database carries the hero as he stood: its worn items
        // (0x7DA slot 0). A level-30 hero must not arrive naked. The bag stays behind;
        // the quest item page holds the start map's Phoenix Stone (0x0058A140, SAVE-01-81).
        for avatar in [&a, &b] {
            assert!(
                !avatar.worn().is_empty(),
                "{}: the picked save's worn items",
                avatar.source.display()
            );
            assert!(
                avatar
                    .worn()
                    .iter()
                    .all(|(slot, item)| *item != 0 && *slot < 16),
                "{}: every worn slot is 0..15 with an item",
                avatar.source.display()
            );
            assert!(avatar.page(1).next().is_none(), "the bag stays behind");
            assert_eq!(
                avatar.page(0x26).map(|r| r.item).collect::<Vec<_>>(),
                [2814],
                "{}: the quest item",
                avatar.source.display()
            );
        }
        // The character file path (a shipped character save) carries its own worn items too.
        if let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") {
            let folder = std::path::PathBuf::from(install).join("save").join("CHAR");
            let char_save = std::fs::read_dir(&folder)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("sav")))
                .max()
                .unwrap_or(folder);
            if let Some(avatar) = crate::saves::import_from_savegame(&char_save, false) {
                assert!(
                    !avatar.worn().is_empty(),
                    "a character save's worn items ({})",
                    char_save.display()
                );
                assert!(avatar.page(1).next().is_some(), "and its bag");
            } else {
                println!("skip: the shipped character save is absent");
            }
        }
    }
}

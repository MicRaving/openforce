// SPDX-License-Identifier: GPL-3.0-or-later
//! The boot flow: the intro, the menu and the sound start.

use super::*;

/// What the menu says when the end-of-session save failed (PLAY-01-12): the original's
/// "Save failed..." dialog's sentence, without its internal error code (that goes to the log).
pub(super) const SAVE_FAILED_NOTICE: &str = "Save failed: the game could not be saved.";

impl Shell {
    /// Boot -> MainMenu: read the catalogues, the UI text and the expansions.
    pub fn boot(&mut self) -> R<()> {
        // `--join-lan <addr>` (MODREPO-01-149): open the LAN join screen and connect at boot.
        if let Some(addr) = self.options.join_lan.clone() {
            if self.options.mp.join.is_none() {
                self.options.mp.join = Some(addr);
            }
        }
        // MODREPO-01-88: recover an interrupted mod transaction before anything resolves the
        // mod set; the recovery notes ride along in `ModSet::notes()`.
        let boot_install = self.options.install.clone();
        self.recover_mods_on_boot(&boot_install);
        self.adopt_env_variant();
        self.load_settings();
        // The tuning keys (`docs/MODS.md` 6) before anything builds a camera or a mixer: a run
        // without a file installs the registry defaults, which are the values the build shipped.
        self.load_tuning();
        // The options the loaded mods offer are rows of the settings' Mods tab (r70): registered
        // at boot, so the dialog has them whether or not the settings were applied yet (a run
        // without sound applied nothing before the first Accept).
        sf_ui::options_mods::set_sections(&self.mod_sections());
        let install = self.options.install.clone();
        if !sf_install::is_install(&install) {
            return Err(err(
                ErrorKind::Io,
                format!(
                    "{} is not an install (no pak/ folder or base.ofpak); pass --install, put \
                     the exe beside the game, or run the setup to record where it is",
                    install.display()
                ),
            ));
        }
        let catalogs = Catalogs::load(Some(&install))?;
        for note in &catalogs.notes {
            self.note(format!("note: {note}"));
        }
        // The install's language, the languages present and the ones the settings pick (LANG-01),
        // before anything is read out of the text table.
        self.init_languages(catalogs.database.as_deref());
        let strings = match &catalogs.database {
            Some(db) => UiStrings::from_database(db, sf_data::language::text_language()),
            None => UiStrings::default(),
        };
        let addons = AddOns::detect(&install);
        self.boot = Some(Boot {
            catalogs,
            strings,
            addons,
        });
        // Nothing plays at boot: the original's start-up movie sequence names `videos\prelude`,
        // which the install does not ship, so the first thing shown is the menu (UI-01-41).
        self.open_menu()
    }

    /// CharCreate -> Video -> Loading. The campaign intro plays after the hero is created and
    /// before the world loads (UI-01-41): the slot's own movie (`intro`/`intro2`/`intro3`,
    /// PLAY-01-01), never for a free game or a save being loaded. With the movie enabled (the
    /// window) and playable, enter the Video state until it ends or is skipped; otherwise
    /// (headless, `--no-intro`, no ffmpeg) say why it is skipped and go straight to Loading.
    pub(super) fn play_intro_then_load(&mut self) {
        // A custom campaign plays its own intro when its manifest names one (MOD-02-25, ours);
        // otherwise the slot's movie, and a free game none (UI-01-41).
        let stem = match self.custom.as_ref() {
            Some(custom) => custom.intro.clone(),
            None => self.game_type.intro_stem().map(str::to_string),
        };
        let Some(stem) = stem else {
            self.start_loading();
            return;
        };
        if self.options.load.is_some() {
            self.note("intro video skipped: a save is loading");
            self.start_loading();
            return;
        }
        if self.quickstart {
            // Quickstart (ours): the Ctrl+Insert start goes straight to the first map.
            self.quickstart = false;
            self.note("intro video skipped: quickstart");
            self.start_loading();
            return;
        }
        // (campload-r46) The world builds behind the movie: the load worker starts now, so a
        // player who watches the intro waits only for whichever is longer, and one who skips
        // it finds the build already running. The loading screen itself comes up when the
        // movie ends (`start_loading`), as the engine's order is; the worker's result waits in
        // its channel until then. Only where the load runs on the worker at all (the window):
        // a smoke run loads on the calling thread and needs the boot data in place.
        if self.async_load {
            self.spawn_load();
        }
        self.play_video(&stem, VideoNext::Loading);
    }

    /// Convert the campaign's intro in the background from the menu's campaign click, so a first
    /// run does not spend its ~47 s first conversion after character creation, when the movie is
    /// already asked for (VID-1, video21). Only a window run with a movie cache converts; a
    /// setup-converted install has nothing to do, and a save being loaded plays no intro.
    pub(super) fn prefetch_intro(&mut self) {
        if self.custom.is_some() || self.options.load.is_some() || self.quickstart {
            return;
        }
        let (dir, stem) = match (self.intro_cache.clone(), self.game_type.intro_stem()) {
            (Some(dir), Some(stem)) => (dir, stem),
            _ => return,
        };
        if self
            .intro_prefetch
            .as_ref()
            .is_some_and(|(running, _)| running == stem)
        {
            return;
        }
        self.intro_prefetch = crate::intro::Prefetch::start(&self.options.install, &dir, stem)
            .map(|p| (stem.to_string(), p));
        if self.intro_prefetch.is_some() {
            self.note(format!("videos/{stem}.bik is converted in the background"));
        }
    }

    /// Play `videos\<stem>.bik` in the Video state; `next` says what follows its end. Any key
    /// or click skips it. Without the cache (headless), `--no-intro` or a missing file or
    /// ffmpeg the movie is skipped with a note and `next` runs at once.
    pub(super) fn play_video(&mut self, stem: &str, next: VideoNext) {
        let (why, missing_tool) = match self.intro_cache.clone() {
            None => ("headless run".to_string(), false),
            Some(dir) => match crate::intro::Intro::start(
                &self.options.install,
                &dir,
                stem,
                self.options.audio == AudioMode::Device,
                self.sound.as_ref().map(sf_sound::SoundSystem::mixer_handle),
            ) {
                Ok(video) => {
                    self.note(format!(
                        "playing videos/{stem}.bik (any key or click skips it)"
                    ));
                    self.video_next = next;
                    self.intro = Some(video);
                    if let Some(sound) = self.sound.as_mut() {
                        // The director keeps the menu music quiet while a cutscene runs.
                        sound.set_music_state(MusicState {
                            bink_running: true,
                            ..MusicState::default()
                        });
                    }
                    self.enter(Phase::Video);
                    self.profile_campaign_start("intro video starts");
                    return;
                }
                // `Intro::start` reports a missing transcoder with `ErrorKind::Unsupported`;
                // a missing Bink file is `Io` and a damaged one is `Parse`, neither of which
                // is anything the player can fix by running the setup's Convert step.
                Err(e) => {
                    let unsupported = e.kind() == sf_render::ErrorKind::Unsupported;
                    (e.to_string(), unsupported)
                }
            },
        };
        self.note(format!("videos/{stem}.bik skipped: {why}"));
        // Not a headless run, not a missing file: the movie exists and cannot be shown because the
        // install holds no converted streams and ffmpeg is not there. Say what to do (the setup's
        // Convert step, or ffmpeg on the PATH); a first run was a silent skip before.
        if missing_tool {
            self.movie_notice = Some(format!(
                "The {stem} movie was skipped: no converted videos and no ffmpeg. Run the setup's Convert step (or install ffmpeg) to play the movies."
            ));
        }
        self.after_video(next);
    }

    /// Video's end: the intro's end loads the game (UI-01-41); the credits' and the extro's
    /// ends return to the menu (PLAY-01-12), the extro first writing the session's autosave.
    fn after_video(&mut self, next: VideoNext) {
        if next == VideoNext::Loading {
            self.profile_campaign_start("intro video ended");
        }
        match next {
            VideoNext::Loading => self.start_loading(),
            VideoNext::Menu => {
                if let Err(e) = self.open_menu() {
                    self.note(format!("cannot reopen the menu: {e}"));
                    self.exit = true;
                }
            }
            VideoNext::ExtroEnd => self.end_session(),
        }
    }

    /// Video -> Loading: the intro ended or was skipped.
    pub(super) fn end_intro(&mut self, why: &str) {
        if let Some(intro) = self.intro.take() {
            // The drift probe (video21): the picture-to-audio offset over the whole movie.
            let (mean, mean_abs, max_abs, samples) = intro.av_offset_ms();
            self.last_video_av_offset = Some((mean, mean_abs, max_abs, samples));
            self.note(format!(
                "the video {why} after {} picture(s); A/V offset (picture - audio) mean {mean:+.1} ms, \
                 mean |.| {mean_abs:.1} ms, max |.| {max_abs:.1} ms over {samples} frame(s)",
                intro.shown()
            ));
        }
        let music = self
            .sound
            .as_ref()
            .map(|s| format!("{:?} ({} voice(s))", s.current_track(), s.voice_count()));
        if let Some(music) = music {
            self.note(format!("music when the video {why}: track {music}"));
        }
        if let Some(sound) = self.sound.as_mut() {
            sound.set_music_state(MusicState::default());
        }
        let next = self.video_next;
        self.after_video(next);
    }

    /// The campaign end's teardown (PLAY-01-12): the end-of-session save (the engine's flag-8
    /// autosave), then the menu. The engine also opens its statistics panel here; OpenForce has
    /// none built yet (UI-01-23).
    pub(super) fn end_session(&mut self) {
        if let Err(e) = self.save_with_label("AUTOSAVE") {
            self.note(format!("the end-of-session save failed: {e}"));
            self.post_save_failed();
        }
        self.leave_game();
    }

    /// The end-of-session save failed: post the save-failed message the player reads on the
    /// menu (PLAY-01-12). The original raises its "Save failed..." error dialog with an OK
    /// button (`0x00599DB0` -> `0x005839B0`); ours is a line over the menu that the next click
    /// dismisses. The detailed error stays in the log.
    pub(super) fn post_save_failed(&mut self) {
        self.menu_notice = Some(SAVE_FAILED_NOTICE.to_string());
    }

    /// The campaign end's extro (PLAY-01-12): the slot's own movie (`extro`/`extro2`/`extro3`)
    /// plays full-screen; its end returns to the menu. Without the movie (headless, no
    /// ffmpeg, a missing file) the teardown runs at once.
    pub(super) fn begin_extro(&mut self) {
        self.note("the campaign is over: the end-of-campaign extro plays");
        // The world stops being drawn under the movie.
        self.pending_scene = Some(Scene::empty());
        // A custom campaign has no extro of the Order's (MOD-02-22): its end goes straight back.
        if self.custom.is_some() {
            self.after_video(VideoNext::ExtroEnd);
            return;
        }
        let stem = self.game_type.extro_stem().unwrap_or("extro");
        self.play_video(stem, VideoNext::ExtroEnd);
    }

    pub(super) fn asset_loader(&self) -> AssetLoader {
        ui_loader(&self.options.install, self.options.corpus.as_deref())
    }

    /// Build the menu (once), start the music, and enter the MainMenu state.
    pub(super) fn open_menu(&mut self) -> R<()> {
        // Back at the menu a game variant and a campaign's overrides are over: the original's
        // data, saves and layers return before the menu and its music are built (MOD-02-33).
        self.leave_variant();
        if std::mem::take(&mut self.menu_art_released) {
            // The screens a game let go are built again by a new warm worker, off this thread,
            // as at the start (`Shell::release_menu_art`).
            self.warmer = None;
            self.warm_step = 0;
        }
        if self.menu.is_none() {
            let Some(boot) = self.boot.as_ref() else {
                return Err(err(ErrorKind::Schema, "the menu opens after boot"));
            };
            let mut loader = self.asset_loader();
            let tree = main_menu::build_tree(
                &mut loader,
                &boot.strings,
                boot.addons,
                &MainMenuOptions {
                    // The build stamp: the owner matches a running game to the tree it came
                    // from (the commit hash of the build).
                    version_label: Some(crate::scenario::screenpin::version_label(
                        crate::scenario::screenpin::pinned(),
                        env!("CARGO_PKG_VERSION"),
                        env!("OPENFORCE_GIT"),
                    )),
                    // r70: Quickload under the engine's buttons; `sync_quickload_button` hides
                    // it while there is no save.
                    quickload: true,
                },
            )?;
            // A mod's own main menu (`sf_ui::mod_ui`, screen `main-menu`) draws over the menu
            // picture; its side card shows the newest save and its folder, the same save the
            // Quickload button would load.
            let mut bindings = sf_ui::mod_ui::Bindings::new();
            match self.newest_save_anywhere() {
                Some(path) => {
                    bindings.set_text(
                        "save.name",
                        path.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                    );
                    bindings.set_text(
                        "save.folder",
                        path.parent()
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                    );
                }
                None => bindings.set_text("save.name", "No saves yet"),
            }
            // A replacing menu document's buttons (`UI-MOD-17`): Continue is the Quickload's
            // target and needs a save; the add-on campaigns exist as the engine's buttons do.
            let has_save = self.newest_save_anywhere().is_some();
            bindings.set(
                "menu.continue",
                sf_ui::mod_ui::Bound {
                    enabled: Some(has_save),
                    ..sf_ui::mod_ui::Bound::default()
                },
            );
            for (source, tag) in [("menu.campaign-2", 1u8), ("menu.campaign-3", 2u8)] {
                bindings.set(
                    source,
                    sf_ui::mod_ui::Bound {
                        hidden: !main_menu::is_created(tag, boot.addons),
                        ..sf_ui::mod_ui::Bound::default()
                    },
                );
            }
            bindings.set_text("menu.version", env!("CARGO_PKG_VERSION"));
            let mod_ui = ModUiMenu::build(&mut loader, bindings);
            self.menu = Some(MenuUi::new(tree, mod_ui));
        }
        // The cue table is read even with sound off: the scenario log prints what the hooks ask
        // for, and `--no-audio` scenarios still need the names.
        self.load_battle_cues();
        if self.sound.is_none() && self.options.audio != AudioMode::Off {
            self.sound = self.start_sound();
            // A new sound system holds no speech overlay yet (LANG-01).
            self.lang.speech_applied = None;
            self.apply_sound_settings();
        }
        if let Some(sound) = self.sound.as_mut() {
            sound.set_standard_camera(false);
            sound.set_music_state(MusicState::default());
        }
        // The original's hidden greeting (0x00A17D90): the first start menu of a run plays
        // `ui_cheerio.wav` when the settings hold `UserInterface.Cheerio`, which no option sets.
        let first = !std::mem::replace(&mut self.menu_greeted, true);
        if first && self.settings.int("UserInterface", "Cheerio", 0) != 0 {
            let played = self
                .sound
                .as_mut()
                .map(|s| s.play_ui(sf_sound::UiCue::Cheerio));
            if let Some(Err(e)) = played {
                self.note(format!("the menu's greeting: {e}"));
            }
        }
        // The menu's screen is static: keep its picture across visits (`J6`; clearing it
        // re-rendered the whole window, ~50-75 ms, on the first frame after Back). A window
        // resize re-renders it anyway (`screen_image` keys the cache by the viewport).
        // The menu is the start screen again: the campaign's pre-game flow is over (its cached
        // screen stays, so a later Campaign click does not rebuild it).
        self.pregame_up = false;
        self.sync_quickload_button();
        // A free game's Start overrode the launch map and hero cell: the menu puts them back.
        // Back at the menu the custom campaign is over: the next start is the vanilla flow again.
        self.custom = None;
        self.options.map = self.launch_map.clone();
        self.options.hero_at = self.launch_hero_at;
        self.enter(Phase::MainMenu);
        Ok(())
    }

    /// The faces for a window `height` pixels high (the engine picks its font sheet by screen
    /// height, `UI-01-05`); loaded again only when the height changes.
    pub(super) fn fonts_for(&mut self, height: u32) -> R<()> {
        if self.ui_fonts.as_ref().is_some_and(|(h, _)| *h == height) {
            return Ok(());
        }
        let mut loader = self.asset_loader();
        let fonts = FontSet::load(&mut loader, height, FONTS)?;
        self.ui_fonts = Some((height, fonts));
        Ok(())
    }
}

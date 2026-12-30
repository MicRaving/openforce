// SPDX-License-Identifier: GPL-3.0-or-later
//! Quick save and quick load.

use super::*;
use sf_gamesave::platform::{self, Capture, PlatformDump};

impl Shell {
    /// Where saves are written. The game type adds its folder (PLAY-01-11): `save\` for slot 0
    /// and free game, `save\campaign2\` for slot 1, `save\campaign3\` for slot 2, under the run's
    /// root: `--save-dir`, else the settings file's `Game.SaveDir`, else the `saves` folder
    /// beside the exe (a portable copy), else `Documents\OpenForce\SAVE`.
    pub(super) fn save_dir(&self) -> R<PathBuf> {
        self.save_dir_of(self.game_type, true)
    }

    /// [`Shell::save_dir`] for another game type; `with_custom` is whether a running custom
    /// campaign's own folder counts (the main menu's Quickload looks at the plain folders).
    pub(super) fn save_dir_of(&self, game_type: GameType, with_custom: bool) -> R<PathBuf> {
        let base = self.save_base()?;
        // A custom campaign's saves go to its own folder (MOD-02-14, OpenForce's analogue).
        let custom = self.custom.as_ref().filter(|_| with_custom);
        let dir = match (custom, game_type.save_subdir()) {
            (Some(custom), _) => base.join(&custom.save_folder),
            (None, Some(sub)) => base.join(sub),
            (None, None) => base,
        };
        self.checked_save_dir(dir)
    }

    /// The folder of the character saves: `char\` under the save root, one for every campaign
    /// (SAVE-01-01; the engine's `save\char\`, 0x005B8820).
    pub(super) fn char_save_dir(&self) -> R<PathBuf> {
        let base = self.save_base()?;
        let dir = saves::char_dir_of(&base).unwrap_or_else(|| base.join("char"));
        self.checked_save_dir(dir)
    }

    /// `dir`, unless it lies where OpenForce must not write.
    fn checked_save_dir(&self, dir: PathBuf) -> R<PathBuf> {
        let portable = saves::portable_save_dir();
        saves::check_save_dir(&dir, &self.options.install, portable.as_deref())?;
        Ok(dir)
    }

    /// The save root, with a game variant's own folder.
    fn save_base(&self) -> R<PathBuf> {
        let configured = self
            .settings
            .get_str("Game", "SaveDir")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let base = saves::save_root(self.options.save_dir.as_deref(), configured.as_deref())
            .ok_or_else(|| {
                err(
                    ErrorKind::Io,
                    "no save folder: pass --save-dir or set USERPROFILE",
                )
            })?;
        // A game variant keeps every save under its own folder (MOD-02-34).
        Ok(match self.variant.as_ref() {
            Some(variant) => sf_mod::variant::save_folder(&base, &variant.id),
            None => base,
        })
    }

    /// Write the character save of the running game beside the savegame `savegame` just
    /// written, under the same file name in the `char` folder, as the engine does for a named
    /// save, a quicksave and the autosave (SAVE-01-19, SAVE-01-65). `bytes` are the
    /// savegame's. The error says why there is none; the savegame stands either way.
    fn write_char_save(&self, savegame: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
        let game = self.game.as_deref().ok_or("there is no running game")?;
        let name = savegame
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or("the savegame has no file name")?;
        let label = savegame
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or("the savegame has no file name")?;
        let dir = self.char_save_dir().map_err(|e| e.to_string())?;
        let target = dir.join(&name);
        // The scenario clock under the harness's pin, the system clock in a played game
        // (SAVE-01-79): the char save's own stamp is what a pinned list shows.
        let timestamp = crate::scenario::save_time(game.world_ref().tick);
        let file = sf_gamesave::charbook::character_save(
            bytes,
            game.world_ref(),
            game.hero(),
            &label,
            &target.to_string_lossy(),
            timestamp,
        )
        .map_err(|e| e.to_string())?;
        saves::write_save(&dir, &name, &file).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// The quicksave file. A free game names it after its map (PLAY-01-03 code 8: the save-file
    /// name is the map); a campaign keeps the quicksave label. The prefix is the hero's name
    /// (SAVE-01-01, -T12): the folder the file lies in is the player's, the file's is the hero's,
    /// so F9 does not rename the next quicksave to another hero's prefix (U11).
    pub(super) fn quicksave_name(&self) -> String {
        let hero = self.save_prefix();
        if self.game_type == GameType::FreeGame {
            let stem = self
                .game
                .as_deref()
                .map(|game| game.map_path())
                .and_then(|map| map.file_stem())
                .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
            return format!("{hero}~{stem}.sav");
        }
        saves::quicksave_name(&hero)
    }

    /// The name a save file of this game starts with (SAVE-01-01): the avatar's own name, else the
    /// player folder's, cleaned for a file name.
    pub(super) fn save_prefix(&self) -> String {
        crate::saves::clean_player(&saved_hero_name(&self.hero_name, &self.player))
    }

    /// The label a new save starts with: the stem of the map being played. Retail saves read
    /// `<hero>~000_Greyfell.sav`, `<hero>~000_Greyfell start.sav` - the label is the map file's
    /// own name, which a campaign's maps number (SAVE-01-01, SAVE-01-08); a free game names its
    /// save after its map too (PLAY-01-03 code 8). Empty when no map is set, which leaves the
    /// edit as it was.
    pub(super) fn new_save_label(&self) -> String {
        let Some(game) = self.game.as_deref() else {
            return String::new();
        };
        game.map_path()
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The quicksave's path: the game type's folder and name.
    pub(super) fn quicksave_path(&self) -> R<PathBuf> {
        Ok(self.save_dir()?.join(self.quicksave_name()))
    }

    /// F5: write the running world as `<player>~QUICKSAVE.sav` in the OpenForce save folder. A
    /// game that came from a save is written back into that save (SAVE-01-T2); a fresh game has
    /// none, so its whole save is built from the world and the retail map (SAVE-01-T3). Either
    /// way the trailer carries the platform dumps of every map visited (SAVE-01-T8).
    pub fn quicksave(&mut self) -> R<PathBuf> {
        let result = self.try_quicksave();
        if result.is_ok() {
            self.forget_save_rows();
        }
        let text = match &result {
            // A save that is written but lacks a part of the state says which (REVISIT-012).
            Ok((path, warnings)) => {
                let name = path
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                match warnings.first() {
                    None => format!("Quicksaved: {name}"),
                    Some(first) => format!("Quicksaved: {name}, but {first}"),
                }
            }
            // The player reads a sentence; the developer's text goes to the log (SAVE-01-T11).
            Err(e) => {
                self.note(format!("quicksave failed: {e}"));
                failure_text(e, "The game could not be saved.")
            }
        };
        if let Some(game) = self.game.as_deref_mut() {
            game.notice(&text);
        }
        result.map(|(path, _)| path)
    }

    /// Whether a cutscene runs. The original cannot save then: its only way to a save is the game
    /// menu, and the menu's opener returns at once while the `<cont>CutScene` container is
    /// visible (0x00597210, CUTSCENE-01-03); the save command itself (0x00586B00) asks nothing
    /// of the cutscene. OpenForce's F7 and F12 are extra doors to the same save, so they are
    /// shut the same way (SAVE-01-T10).
    pub(super) fn cutscene_blocks_save(&self) -> bool {
        self.game.as_deref().is_some_and(Game::in_cutscene)
    }

    /// F12 in a cutscene: the save window stays shut and the HUD says why.
    pub(super) fn refuse_save_window_in_cutscene(&mut self) {
        let text = "Saving is not possible during a cutscene";
        self.note(text.to_string());
        if let Some(game) = self.game.as_deref_mut() {
            game.notice(text);
        }
    }

    /// The quicksave's write: the file, and what it could not carry (the script state a host could
    /// not export; the file then holds the older script state of the source save, REVISIT-012).
    /// A save the state cannot be written into is an error, never a smaller file.
    pub(super) fn try_quicksave(&mut self) -> R<(PathBuf, Vec<String>)> {
        let Some(game) = self.game.as_deref() else {
            return Err(err(ErrorKind::Schema, "there is no running game to save"));
        };
        let (bytes, warnings) = self.save_bytes(game, "QUICKSAVE")?;
        let dir = self.save_dir()?;
        let path = saves::write_save(&dir, &self.quicksave_name(), &bytes)?;
        if let Err(e) = self.write_char_save(&path, &bytes) {
            self.note(format!("the character save was not written: {e}"));
        }
        // A save of a multiplayer session says so beside it (MP-01-21).
        self.write_mp_sidecar(&path);
        Ok((path, warnings))
    }

    /// The save the crash guard writes (ROBUST-01-06): the running world into a file of its own,
    /// `<hero>~CRASH-<UTC time>.sav`, in this game type's save folder. It is never the player's
    /// quicksave - the name says what it is and carries the time - and a game with nothing to
    /// save (no world, or a cloaked flight that owns it) says so instead of writing a smaller
    /// file. A cutscene does not stop it: the save is the crash's, not the game menu's door.
    pub fn emergency_save(&mut self) -> Result<PathBuf, String> {
        let outcome = self.try_emergency_save();
        match &outcome {
            Ok(path) => self.note(format!("emergency save written: {}", path.display())),
            Err(e) => self.note(format!("emergency save failed: {e}")),
        }
        outcome.map_err(|e| e.to_string())
    }

    fn try_emergency_save(&mut self) -> R<PathBuf> {
        let Some(game) = self.game.as_deref() else {
            return Err(err(ErrorKind::Schema, "there is no running game to save"));
        };
        let (bytes, warnings) = self.save_bytes_for(game, "CRASH", true)?;
        if let Some(warning) = warnings.first() {
            self.note(format!("emergency save: {warning}"));
        }
        let dir = self.save_dir()?;
        let name =
            crate::crash::emergency_save_name(&self.save_prefix(), crate::gamelog::now_secs());
        crate::saves::write_save(&dir, &name, &bytes)
    }

    /// The GPU error hook's answer (ROBUST-01-04): the hook waits on its own thread while the
    /// process is about to end, so the app's frame writes the emergency save here and hands the
    /// outcome over before the process ends. Returns the save's file, or why there is none.
    pub fn answer_device_loss(&mut self) -> Result<PathBuf, String> {
        let outcome = self.emergency_save();
        crate::crash::device_saved(outcome.clone());
        outcome
    }

    /// The newest save a crashed run left in the folders this game type's list reads
    /// (`<hero>~CRASH-<time>.sav`), when it is a loadable game save.
    pub(super) fn newest_crash_save(&self) -> Option<PathBuf> {
        let files: Vec<PathBuf> = self
            .quickload_files()
            .into_iter()
            .filter(|path| {
                path.file_name().is_some_and(|name| {
                    name.to_string_lossy()
                        .to_ascii_uppercase()
                        .contains("~CRASH-")
                })
            })
            .collect();
        saves::newest_save_file(&files, saves::is_loadable_game)
    }

    /// The start's offer (ROBUST-01-06): a save a crashed run left behind is loaded when the
    /// player says so. An explicit `--load` wins (a start that named its save is not
    /// interrupted), and a run that may open no dialog (a harness, `OPENFORCE_NO_DIALOG=1`)
    /// only logs it.
    pub fn offer_crash_save(&mut self) {
        if self.options.load.is_some() {
            return;
        }
        let Some(path) = self.newest_crash_save() else {
            return;
        };
        self.note(format!(
            "a crashed run's save is in the list: {}",
            path.display()
        ));
        if !crate::crash::ask_yes_no(
            "OpenForce - your last game",
            &crate::crash::crash_save_offer_text(&path),
        ) {
            return;
        }
        self.note("the crashed run's save is loaded");
        self.start_save_file(path);
    }

    /// The bytes of a save of the running game: the one writer of F5, the Save Game window and the
    /// autosave (SAVE-01-T11; the window used to build a fresh file while F5 wrote the loaded
    /// game back into its source, and the two disagreed about what a save holds). A game that came
    /// from a save is written back into it, a fresh game builds its whole save from the world and
    /// the retail map; either way the file carries the label, the platform dumps and the mods'
    /// state. Also what it could not carry (the script state a host could not export).
    pub(super) fn save_bytes(&self, game: &Game, label: &str) -> R<(Vec<u8>, Vec<String>)> {
        self.save_bytes_for(game, label, false)
    }

    /// [`Shell::save_bytes`], with `emergency` saying that this is the crash's own save: the game
    /// menu's cutscene door does not hold it (ROBUST-01-06 - a player who crashes during a
    /// cutscene keeps the game), while the mid-flight case still does (there is no world with a
    /// player in it then).
    fn save_bytes_for(
        &self,
        game: &Game,
        label: &str,
        emergency: bool,
    ) -> R<(Vec<u8>, Vec<String>)> {
        if self.cutscene_blocks_save() && !emergency {
            return Err(err(
                ErrorKind::Schema,
                "saving is not possible during a cutscene",
            ));
        }
        // The cloak's flight has taken the avatar and its companions out of the world already
        // (they ride in the build's carry): a save written mid-flight would hold a map without
        // its player. The original refuses saves in a cutscene the same way.
        if self.cloak.is_some() {
            return Err(err(
                ErrorKind::Schema,
                "the map change's flight owns the world; there is nothing to save mid-flight",
            ));
        }
        let world = game.world_ref();
        // The platform dumps the save carries: every map the campaign visited, this one included
        // (captured just before the save unless the game has not moved since it was loaded).
        let dumps = self.platform_dumps_for_save(game);
        // The scripts' state goes into the same file (SCRIPT-01-T2); a host that cannot export
        // it writes the world alone, with the save's old script chunks (or the defaults), and
        // says so.
        let exported = game.script().map(|api| api.export_chunks());
        let mut warnings: Vec<String> = Vec::new();
        let chunks = match exported {
            Some(Ok(c)) => Some(c),
            Some(Err(e)) => {
                self.note(format!("note: the scripts' state is not saved: {e}"));
                warnings.push(format!(
                    "the scripts' state could not be saved ({e}); loading it brings back the older script state"
                ));
                None
            }
            None => None,
        };
        let bytes = match self.session.as_ref() {
            // A write that fails is not retried as a smaller save: that wrote the source's old
            // dumps and script chunks over the player's newer world with a log line (REVISIT-012).
            Some(session) => {
                let stamp = sf_gamesave::SaveStamp {
                    label: label.to_string(),
                    // The scenario clock under the harness's pin, the system clock in a played
                    // game (SAVE-01-79): the save list shows this stamp.
                    timestamp: crate::scenario::save_time(world.tick),
                    level: world.figure(game.hero()).map_or(1, |f| f.level.max(1)),
                    // The avatar's own words in `0x2F` (SAVE-01-04): bit 11 of its flags (the
                    // sex), its head and its sixteen equipment ids, so the original's load list
                    // shows this save's avatar and not the character the source file held.
                    avatar: world.figure(game.hero()).map(sf_gamesave::AvatarStamp::of),
                };
                let seats = self.seat_state(game);
                state_written(session.save_with_camera(
                    world,
                    chunks.as_ref(),
                    &dumps,
                    self.thumb.as_deref(),
                    Some(&stamp),
                    self.prologue_record().as_deref(),
                    seats.as_deref(),
                    Some(&encode_app_record(game, &self.plan_stash)),
                    // The live camera (CAM-01-10): the source save's block stays when the view has
                    // not moved, so an untouched resave is the source file byte for byte.
                    Some(&game.camera_save()),
                    // The player's selection and control groups in the engine's chunks (SAVE-01-T61).
                    Some(&game.ui_chunks()),
                ))?
            }
            None => self.fresh_save_bytes_with_label(game, chunks.as_ref(), &dumps, label)?,
        };
        Ok((self.with_mod_state(game, bytes), warnings))
    }
    /// The bytes of a save with the mods' event state written into it (section `0xF043`,
    /// EVENTS-01 4.6). A game with no mod state, or a host that cannot export it, writes the bytes
    /// unchanged, so a mod-free save stays byte-identical.
    pub(super) fn with_mod_state(&self, game: &Game, bytes: Vec<u8>) -> Vec<u8> {
        let Some(api) = game.script() else {
            return bytes;
        };
        match api.export_mod_state() {
            Ok(Some(state)) => match sf_gamesave::modstate::with_mod_state(&bytes, &state) {
                Ok(with) => with,
                Err(e) => {
                    self.note(format!("note: the mods' event state is not saved: {e}"));
                    bytes
                }
            },
            Ok(None) => bytes,
            Err(e) => {
                self.note(format!("note: the mods' event state is not saved: {e}"));
                bytes
            }
        }
    }

    /// The platform dumps of the save about to be written: the session's set plus this map's
    /// current state (CAMPAIGN-01-09). A game that has not advanced a tick since it was loaded
    /// keeps the dumps the save came with, so F9 then F5 rewrites the same file.
    pub(super) fn platform_dumps_for_save(&self, game: &Game) -> Vec<PlatformDump> {
        let stem = game
            .map_path()
            .file_stem()
            .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        let unchanged = self.session.is_some()
            && self.loaded_tick == Some(game.tick())
            && self.dumps.contains_key(&stem);
        let mut dumps = self.dumps.clone();
        if unchanged {
            return dumps.into_values().collect();
        }
        let map = game.map_path().to_path_buf();
        let captured = (|| -> R<PlatformDump> {
            let mut doc = sf_map::MapDocument::load(&map)
                .map_err(|e| err(ErrorKind::Parse, format!("{}: {e}", map.display())))?;
            // The monuments as the world plays them (FACTION-02-4).
            sf_game::rts::substitute::apply(&mut doc, &game.world_ref().rts.rekinds);
            let database = self
                .boot
                .as_ref()
                .and_then(|boot| boot.catalogs.database.as_deref());
            let map_path = retail_map_path(&map);
            let scripts = game.script().and_then(|api| match api.export_chunks() {
                Ok(chunks) => Some(chunks),
                Err(e) => {
                    eprintln!("spellforce: note: the map's script state is not dumped: {e}");
                    None
                }
            });
            let fog = game.ui().and_then(|ui| ui.fog()).cloned();
            platform::capture(Capture {
                world: game.world_ref(),
                doc: &doc,
                database,
                player: &self.player,
                map_path: &map_path,
                platform: game.world_ref().platform,
                // The avatar is the player database; the dump holds the map's other figures.
                avatar: Some(game.hero()),
                scripts,
                fog,
            })
            .map_err(|e| err(ErrorKind::Internal, format!("the platform dump: {e}")))
        })();
        match captured {
            Ok(dump) => {
                dumps.insert(dump.stem.clone(), dump);
            }
            Err(e) => self.note(format!(
                "note: {} is not dumped into the save: {e}",
                map.display()
            )),
        }
        dumps.into_values().collect()
    }

    /// The in-game load of the save list: the running game is replaced by the save's world with
    /// no loading screen (the same rule as the quickload).
    fn load_save_in_game(&mut self, path: &std::path::Path) -> R<()> {
        // In a multiplayer session a load is the host's, for everyone (MP-01-21). The window
        // closes back to the running game first: the checkpoint transfer runs in its frames.
        if self.mp_session_running() {
            self.saveload = None;
            self.mp_load_save(path);
            self.enter(Phase::InGame);
            return Ok(());
        }
        let built = self.build_game(Some(path), super::loading::LoadNotice::Loaded)?;
        let map = built.map.clone();
        // Every step becoming the running game, exactly as the menu's load does them: the
        // prologue hero a save carries, the player's name from the file, the free-game flag a
        // lobby's save leaves on a campaign map, the lost-state notice, the plans, the settings
        // (settingsload20) and the map's music. This path used to build the world on the shell
        // itself and skip them (`Shell::install_built`).
        self.install_built(built, Some(path));
        if let Some(game) = self.game.as_deref_mut() {
            game.notice("Loaded");
        }
        self.set_game_music(&map);
        self.saveload = None;
        self.enter(Phase::InGame);
        Ok(())
    }

    /// The file a scenario's `load NAME` / `savefile NAME` means: `quick` is the quicksave slot;
    /// any other name is a file of the save root (`.sav` optional), then of the fixture's
    /// read-only folders. A name with a path separator is refused: a fixture names a file, never
    /// a place.
    pub(crate) fn named_save_path(&self, name: &str) -> R<PathBuf> {
        if name.eq_ignore_ascii_case("quick") {
            return self.quicksave_path();
        }
        if name.is_empty() || name.contains(['/', '\\']) || name.contains("..") {
            return Err(err(
                ErrorKind::Schema,
                format!("save name '{name}' is not a file name"),
            ));
        }
        let file = if name.to_ascii_lowercase().ends_with(".sav") {
            name.to_string()
        } else {
            format!("{name}.sav")
        };
        let mut roots = vec![self.save_dir()?];
        roots.extend(self.options.save_sources.iter().flatten().cloned());
        roots
            .iter()
            .map(|r| r.join(&file))
            .find(|p| p.is_file())
            .ok_or_else(|| {
                err(
                    ErrorKind::Io,
                    format!("no save '{file}' in the save root or the fixture's folders"),
                )
            })
    }

    /// The scenario harness's `load NAME`: the named save replaces the running game (or starts
    /// the run from it when none runs), through the load list's own path.
    pub(crate) fn load_named_save(&mut self, name: &str) -> R<PathBuf> {
        let path = self.named_save_path(name)?;
        if self.game.is_some() {
            self.load_save_in_game(&path)?;
        } else {
            self.options.load = Some(path.clone());
            self.saveload = None;
            self.start_loading();
        }
        Ok(path)
    }

    /// F9: replace the running game with the quicksave. A missing or unreadable quicksave leaves
    /// the running game alone.
    pub fn quickload(&mut self) -> R<()> {
        let result = self.try_quickload();
        if let Err(e) = &result {
            self.note(format!("quickload failed: {e}"));
            let text = failure_text(e, "The game could not be loaded.");
            if let Some(game) = self.game.as_deref_mut() {
                game.notice(&text);
            }
        }
        result
    }

    pub(super) fn try_quickload(&mut self) -> R<()> {
        let path = self.quicksave_path()?;
        if !path.is_file() {
            return Err(err(
                ErrorKind::Io,
                format!("no quicksave at {}", path.display()),
            ));
        }
        if self.mp_session_running() {
            self.mp_load_save(&path);
            return Ok(());
        }
        let built = self.build_game(Some(&path), super::loading::LoadNotice::Quickload)?;
        // The same phase breakdown a normal load logs (PERF-01): an F9 quickload runs the whole
        // `build_game` on the event thread, so its cost is otherwise invisible in the log.
        let total = super::loading::clock_ms(&built.phases);
        self.note(format!(
            "quickload of {} in {} phases, {} ms: {}",
            built.map.display(),
            built.phases.len(),
            (total * 10.0).round() / 10.0,
            built
                .phases
                .iter()
                .map(|(name, ms)| format!("{name} {} ms", (ms * 10.0).round() / 10.0))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        let map = built.map.clone();
        // A save played under other mods or rules says so (docs/MODS.md 6.2): the load list shows
        // it before the click, F9 has no list.
        let warning = built
            .session
            .as_ref()
            .and_then(|session| session.saved_tuning())
            .and_then(|saved| saved.mismatch(built.game.world_ref()));
        // Every step becoming the running game, exactly as the menu's load does them (the
        // prologue hero, the player's name from the file, the free-game flag, the lost-state
        // notice, the plans, the settings); this path used to skip them (settingsload20).
        self.install_built(built, Some(&path));
        if let Some(game) = self.game.as_deref_mut() {
            match warning {
                Some(warning) => game.notice(&format!("Quickloaded: {warning}")),
                None => game.notice("Quickloaded"),
            }
        }
        self.set_game_music(&map);
        Ok(())
    }
}

/// The save/load window and its last window-sized image.
pub(super) struct SaveLoadUi {
    pub(super) window: sf_ui::SaveLoadWindow,
    pub(super) layout: sf_ui::FontSet,
    /// The popup's kept layer over the frozen frame (UI-TREE-16).
    pub(super) picture: sf_ui::SaveLoadPicture,
    /// The pre-game list's rows are in (`sync_pregame_rows`); the popup's always are.
    pub(super) rows_ready: bool,
}
impl Shell {
    /// Start a game with the hero of the character save `path` - the engine's start code 7, "load
    /// the last character" (PLAY-01-03): `Eng_SaveChar_LoadCharacterAndApply` (0x00586520) parses
    /// the file's hero block and `0x005762D0` sets **start mode 3** (PLAY-01-05), the imported
    /// start whose only inventory step is the char save's own item list (PLAY-01-07). The whole
    /// hero therefore carries over - the sheet, the ability levels, the experience, the free
    /// points, the purse, the worn set, the bag, the spell book and the bar - not the summary the
    /// creation screen shows. `false` when the file is no character save.
    pub(super) fn start_from_char_save(&mut self, path: &Path) -> bool {
        let Some(carry) = crate::saves::import_from_file(path) else {
            return false;
        };
        self.note(format!("load: character {}", carry.summary()));
        self.avatar = Some(carry.choice.clone());
        self.import_carry = Some(std::sync::Arc::new(carry));
        self.imported = true;
        self.tutorial = false;
        self.options.load = None;
        true
    }

    /// The save folders a game type's save/load window reads (PLAY-01-11: the screen offers
    /// its own game type's saves only): OpenForce's folder for the type, and the same-named
    /// folders under the original's save root and the install's `save\` (read only). The
    /// kinds that are not slots read the roots without the two addon folders.
    pub(super) fn save_list_dirs(&self) -> Vec<PathBuf> {
        self.save_list_dirs_of(self.game_type, true)
    }

    /// [`Shell::save_list_dirs`] for another game type (see [`Shell::save_dir_of`]).
    pub(super) fn save_list_dirs_of(&self, game_type: GameType, with_custom: bool) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Ok(dir) = self.save_dir_of(game_type, with_custom) {
            dirs.push(dir);
        }
        // A game variant lists only its own folder (MOD-02-34): the original's saves are not its.
        if self.variant.is_some() {
            return dirs;
        }
        let sub = game_type.save_subdir();
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .filter(|v| !v.is_empty());
        // The original keeps the add-ons' saves in `Documents\SpellForce\SAVE\CAMPAIGN2` (and
        // `...\CAMPAIGN3`); the install's own `save\` has them directly under it.
        let mut push = |root: PathBuf| match sub {
            Some(sub) => {
                for dir in [root.join(sub), root.join("SAVE").join(sub)] {
                    if dir.is_dir() {
                        dirs.push(dir);
                    }
                }
            }
            None => {
                if root.is_dir() {
                    dirs.push(root);
                }
            }
        };
        if let Some(sources) = self.options.save_sources.clone() {
            // A scenario's save fixture (`--save-sources`, kb-r63c item 1): these folders and no
            // other, so a shared run lists the copies and not whatever the machine holds.
            for root in sources {
                push(root);
            }
            return dirs;
        }
        if let Some(home) = home {
            push(PathBuf::from(home).join("Documents").join("SpellForce"));
        }
        push(self.options.install.join("save"));
        dirs
    }

    /// The hero played last (OpenForce's own setting `Game.LastAvatar`), if one is recorded.
    pub(super) fn last_avatar(&self) -> Option<String> {
        let (section, key) = saves::LAST_AVATAR_KEY;
        self.settings
            .get_str(section, key)
            .filter(|name| !name.trim().is_empty())
            .map(str::to_string)
    }

    /// Record `name` as the hero played last, and write the settings file when that changed. A
    /// name the file cannot hold, or the unnamed default player, is not recorded.
    pub(super) fn remember_avatar(&mut self, name: &str) {
        if !saves::storable_hero_name(name) || name == saves::DEFAULT_PLAYER {
            return;
        }
        if self.last_avatar().as_deref() == Some(name) {
            return;
        }
        let (section, key) = saves::LAST_AVATAR_KEY;
        self.settings.set_str(section, key, name);
        // The unit tests start games on a shell with a made-up settings path: they keep the
        // record in memory and write no file into the source tree.
        #[cfg(not(test))]
        self.save_settings();
    }

    /// A hero was deleted: when it is the one recorded as played last, the record goes too (the
    /// lists then show their first hero).
    pub(super) fn forget_avatar(&mut self, name: &str) {
        let same =
            |a: &str, b: &str| saves::clean_player(a).eq_ignore_ascii_case(&saves::clean_player(b));
        if self.last_avatar().is_some_and(|last| same(&last, name)) {
            let (section, key) = saves::LAST_AVATAR_KEY;
            self.settings.clear_str(section, key);
            #[cfg(not(test))]
            self.save_settings();
        }
    }

    /// Every savegame file the main menu's Quickload may load: the files of all three campaign
    /// folders and the free game's (it shares the base folder), in every save root the lists read,
    /// minus the character saves (`CHAR` folders hold heroes, not games). A running custom
    /// campaign's own folder is not looked at (the menu is the start screen again).
    pub(super) fn quickload_files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for game_type in [
            GameType::OrderOfDawn,
            GameType::BreathOfWinter,
            GameType::ShadowOfThePhoenix,
        ] {
            let dirs = self.save_list_dirs_of(game_type, false);
            for file in saves::collect_sav_files_all(&dirs) {
                let char_save = dirs
                    .iter()
                    .any(|d| file.starts_with(d) && saves::in_char_folder(&file, d));
                if !char_save {
                    files.push(file);
                }
            }
        }
        files.sort();
        files.dedup();
        files
    }

    /// The newest savegame of any campaign or of the free game, whichever was written last
    /// (the Quickload button's target, r70). Files are tried newest first, so a damaged newest
    /// file leaves the one before it.
    pub(super) fn newest_save_anywhere(&self) -> Option<PathBuf> {
        saves::newest_save_file(&self.quickload_files(), saves::is_loadable_game)
    }

    /// Show the Quickload button only while there is a save to load. The picture is kept unless
    /// the button's state changed.
    pub(super) fn sync_quickload_button(&mut self) {
        let has_save = !self.quickload_files().is_empty();
        if let Some(menu) = self.menu.as_mut() {
            // A setter on the menu's tree: only the button's area is repainted (UI-TREE-04).
            if menu.quickload_hidden() == has_save {
                menu.set_quickload_hidden(!has_save);
            }
        }
    }

    /// The menu's Quickload: start the newest save of any campaign (or the free game) directly,
    /// as if its campaign (or Free game) button and its Load Game had been used. The game type
    /// follows the save: its map's campaign folder, or the free game's maps.
    pub(super) fn menu_quickload(&mut self) {
        let Some(path) = self.newest_save_anywhere() else {
            self.note("menu: Quickload - there is no save to load");
            return;
        };
        self.start_save_file(path);
    }

    /// Start the game of `path` the way the menu's Quickload does: the game type follows the save
    /// (its map's campaign folder, or the free game's maps) and the loading screen starts. Also
    /// the start's offer of a crashed run's save (ROBUST-01-06).
    pub(super) fn start_save_file(&mut self, path: PathBuf) {
        let row = saves::row_from_file(&path);
        let game_type = if saves::is_free_game_row(&row, &self.free_game_maps()) {
            GameType::FreeGame
        } else {
            match saves::campaign_of_map(&row.map) {
                1 => GameType::BreathOfWinter,
                2 => GameType::ShadowOfThePhoenix,
                _ => GameType::OrderOfDawn,
            }
        };
        self.note(format!(
            "menu: Quickload {} ({game_type:?})",
            path.display()
        ));
        self.game_type = game_type;
        self.tutorial = false;
        self.imported = false;
        self.sotp_side = false;
        self.sotp_template = None;
        self.free_start = None;
        self.campaign_started_at = Some(Instant::now());
        self.profile_campaign_start("quickload clicked");
        // The hero preselected next time is the one just loaded (`install_game` records it).
        self.options.load = Some(path);
        self.start_loading();
    }

    /// The rows a game type's list shows out of the folders' rows (SAVE-01-L2): the add-ons' folders
    /// are theirs alone; the base campaign and the free game share the root folder and are told
    /// apart by the map each save names. A save made on a free game's map (a `Coop_*` map or
    /// another `map\lanfreegame\` map - the save's own map name or path says so) is no campaign
    /// row (owner, round 69). The split applies to the pre-game screen's per-hero list; the
    /// in-game save/load window lists the folder's savegames as it did (SAVE-01-L1). A custom
    /// campaign has its own folder and keeps all.
    pub(super) fn campaign_rows(
        &self,
        rows: Vec<sf_ui::SaveRow>,
        pregame: bool,
    ) -> Vec<sf_ui::SaveRow> {
        if self.custom.is_some() || !pregame {
            return rows;
        }
        match self.game_type {
            GameType::OrderOfDawn => saves::rows_of_root_list(rows, false, &self.free_game_maps()),
            // The free game's pre-load list is the hero's character saves; once a game runs, its
            // save and load window reads the folder's savegames as the campaign's does
            // (FREEGAME-01-03).
            GameType::FreeGame => saves::rows_of_root_list(rows, true, &self.free_game_maps()),
            _ => rows,
        }
    }

    /// The file stems of the free game's maps (`map\lanfreegame`, the engine's folder string
    /// 0x00B91214), from the first root that has the folder - either name in any case.
    fn free_game_maps(&self) -> Vec<String> {
        let mut roots = vec![self.options.install.clone()];
        roots.extend(self.options.corpus.clone());
        saves::free_game_map_stems(&roots)
    }
    pub(super) fn open_save_load(&mut self, mode: SaveLoadMode) {
        let Some(boot) = self.boot.as_ref() else {
            return;
        };
        let strings = boot.strings.clone();
        let mut loader = self.asset_loader();
        // A window the warmer built ahead (J6): the first open otherwise paid its art and fonts
        // (~1.2 s) on the window thread.
        let (mut window, layout) = match self.warm_saveload.remove(&mode) {
            Some((window, layout)) => (window, layout),
            None => {
                if crate::perf_probe::profiling() {
                    eprintln!("profile: save/load window built on the window thread ({mode:?})");
                }
                self.note_window_build();
                let window = match SaveLoadWindow::new(&mut loader, &strings, mode) {
                    Ok(w) => w,
                    Err(e) => {
                        self.note(format!("save/load: {e}"));
                        return;
                    }
                };
                let layout = match sf_ui::FontSet::load(&mut loader, sf_ui::CANVAS_HEIGHT, FONTS) {
                    Ok(f) => f,
                    Err(e) => {
                        self.note(format!("save/load fonts: {e}"));
                        return;
                    }
                };
                (window, layout)
            }
        };
        let rows = {
            let dirs = self.save_list_dirs();
            match self.warm_rows.get(&dirs) {
                Some(rows) => rows.clone(),
                None if self.warmer.is_some() => {
                    // Parse them off the window thread and open the window when they are ready
                    // (J6; `resolve_pending_screens`).
                    self.request_save_rows();
                    self.pending_saveload = Some(mode);
                    return;
                }
                None => {
                    // The rows were not warm: parse them here (J6's check counts it).
                    self.note_window_build();
                    crate::saves::rows_from_dirs(&dirs)
                }
            }
        };
        // The in-game window lists the avatar being played, not every hero of the folders
        // (SAVE-01-L1); the main menu's list is the pre-game screen's, per hero.
        // With no game running (F10 on the main menu) there is no avatar to narrow to, and the
        // list is the pre-game one (the free game's character saves, the campaign's map split).
        let rows = self.campaign_rows(rows, self.game.is_none());
        let rows = if self.game.is_some() {
            saves::rows_of_player(rows, &self.player)
        } else {
            rows
        };
        window.set_entries(rows);
        // A new save is named after the map being played (`<hero>~<map>.sav`, r63, item 19).
        if mode == SaveLoadMode::Save {
            window.set_new_name(self.new_save_label());
        }
        window.set_run_tuning(self.my_tuning());
        window.set_player(if self.hero_name.is_empty() {
            self.player.clone()
        } else {
            self.hero_name.clone()
        });
        let cursor = sf_ui::Viewport::new(self.last_viewport.0.max(1), self.last_viewport.1.max(1))
            .to_canvas(self.cursor.0 as i32, self.cursor.1 as i32);
        if let Some((x, y)) = cursor {
            window.pointer_move(x, y);
        }
        self.saveload = Some(SaveLoadUi {
            window,
            layout,
            picture: Default::default(),
            rows_ready: true,
        });
        self.saveload_request = None;
        if self.phase != Phase::SaveLoad {
            if self.game.is_some() {
                let mut frozen = self.last_game_frame.clone();
                let viewport = self.last_viewport;
                let hud = self
                    .game
                    .as_deref_mut()
                    .and_then(|g| g.clean_hud_snapshot(viewport));
                if let Some(frame) = frozen.as_mut() {
                    frame.hud = hud;
                    // The window's pointer is the arrow, not the world's last glyph (S-027).
                    frame.cursor = None;
                    frame.target_cursor = false;
                }
                self.frozen_frame = frozen;
            } else {
                let vp = self.last_viewport;
                if let Ok(frame) = self.screen_image(vp) {
                    self.frozen_frame = Some(sf_render::LiveFrame::image(frame));
                } else {
                    self.frozen_frame = None;
                }
            }
            self.enter(Phase::SaveLoad);
        }
    }

    /// The mods and the rules hash this game runs, in the save list's form: `None` for the shipped
    /// rules with no mods (what a save without a tuning record holds, `docs/MODS.md` 6.2).
    pub(super) fn my_tuning(&self) -> Option<sf_ui::SaveTuning> {
        let mods_hash = self.mods_hash();
        if self.tuning_rules.is_default() && self.tuning_mods.is_empty() && mods_hash.is_empty() {
            return None;
        }
        Some(sf_ui::SaveTuning {
            mods: self.tuning_mods.clone(),
            rules_hash: self.tuning_rules.hash(),
            mods_hash,
        })
    }

    /// Why row `i` cannot be loaded in the running campaign: its map lies in another campaign's
    /// folder. `None` for a fitting save, a free game or a custom campaign.
    fn other_campaign_refusal(&self, i: usize) -> Option<String> {
        // A save of another game variant, or of the original in a variant (MOD-02-34).
        if let Some(row) = self.saveload.as_ref()?.window.entries().get(i) {
            if !row.is_char && !row.map.starts_with('(') {
                let saved = row
                    .tuning
                    .as_ref()
                    .map(|t| t.mods.clone())
                    .unwrap_or_default();
                let active = self.variant.as_ref().map(|v| v.id.as_str());
                if let Err(reason) = sf_mod::variant::check_save(&saved, active) {
                    return Some(reason);
                }
            }
        }
        let slot = self
            .game_type
            .campaign_slot()
            .filter(|_| self.custom.is_none())?;
        let row = self.saveload.as_ref()?.window.entries().get(i)?;
        if row.map.is_empty() || row.map.starts_with('(') {
            return None;
        }
        (saves::campaign_of_map(&row.map) != slot)
            .then(|| "this savegame belongs to another campaign".to_string())
    }

    /// The line a load of another **version** of the running variant shows (MOD-02-53): the
    /// save's mod set against the running version. `None` when the ids differ (that is
    /// [`Shell::other_campaign_refusal`]'s refusal) or the sets match.
    fn variant_version_warning(&self, i: usize) -> Option<String> {
        let row = self.saveload.as_ref()?.window.entries().get(i)?;
        if row.is_char {
            return None;
        }
        let tuning = row.tuning.as_ref()?;
        let active = self.variant.as_ref()?;
        sf_mod::variant::version_warning(
            &tuning.mods,
            &tuning.mods_hash,
            Some(&active.id),
            Some(&active.version),
            &self.mods_hash(),
        )
    }

    pub(super) fn save_load_outcome(&mut self, event: SaveLoadEvent) {
        match event {
            SaveLoadEvent::Back => {
                self.saveload = None;
                if self.phase == Phase::SaveLoad {
                    if self.game.is_some() {
                        self.enter(Phase::InGame);
                    } else if self.pregame_up {
                        // The list was the pre-game screen's load panel (UI-01-21): its Back
                        // shows the first-start choices again.
                        self.enter(Phase::PreGame);
                    } else if let Err(e) = self.open_menu() {
                        self.note(format!("cannot reopen menu: {e}"));
                        self.exit = true;
                    }
                }
            }
            SaveLoadEvent::Save(label) => {
                if let Err(e) = self.save_with_label(&label) {
                    self.note(format!("save: {e}"));
                    let text = failure_text(&e, "The game could not be saved.");
                    if let Some(game) = self.game.as_deref_mut() {
                        game.notice(&text);
                    }
                } else {
                    if let Some(ui) = self.game.as_deref_mut().and_then(Game::ui_mut) {
                        ui.close_menu();
                    }
                    self.saveload = None;
                    if self.game.is_some() {
                        self.enter(Phase::InGame);
                    } else if let Err(e) = self.open_menu() {
                        self.note(format!("cannot reopen menu: {e}"));
                        self.exit = true;
                    }
                }
            }
            SaveLoadEvent::Load(i) => {
                let is_char = self
                    .saveload
                    .as_ref()
                    .and_then(|ui| ui.window.entries().get(i))
                    .map(|r| r.is_char)
                    .unwrap_or(false);
                if is_char {
                    let path = self.save_row_path(i);
                    let mut loaded = false;
                    if let Some(path) = path {
                        loaded = self.start_from_char_save(&path);
                        if loaded {
                            self.saveload = None;
                            if self.game_type == GameType::FreeGame {
                                // The free game's pre-load list holds the hero's
                                // character saves (FREEGAME-01-03): the chosen one is
                                // the hero step's outcome, the lobby comes next.
                                self.free_game_character_chosen();
                            } else {
                                self.start_loading();
                            }
                        }
                    }
                    if !loaded {
                        self.note("load: could not read the character save");
                    }
                } else if let Some(reason) = self.other_campaign_refusal(i) {
                    // A save of another campaign is refused with its reason, never loaded.
                    self.note(format!("load: {reason}"));
                    if let Some(game) = self.game.as_deref_mut() {
                        game.notice(&reason);
                    }
                } else {
                    // Another version of the same variant loads, with a warning line that
                    // names both (MOD-02-53): the save's mod set and the running version.
                    if let Some(warning) = self.variant_version_warning(i) {
                        self.note(format!("load: {warning}"));
                        if let Some(game) = self.game.as_deref_mut() {
                            game.notice(&warning);
                        }
                    }
                    let path = self.save_row_path(i);
                    if let Some(path) = path {
                        if self.game.is_some() {
                            // in-game load: same rule as quickload, no loading screen
                            if let Err(e) = self.load_save_in_game(&path) {
                                self.note(format!("load: {e}"));
                            }
                        } else {
                            self.options.load = Some(path);
                            self.saveload = None;
                            self.start_loading();
                        }
                    } else {
                        self.note("load: save file not found");
                    }
                }
            }
            SaveLoadEvent::Delete(i) => {
                if let Some(path) = self.save_row_path(i) {
                    let _ = std::fs::remove_file(&path);
                    self.note(format!("deleted {}", path.display()));
                }
                if self.phase == Phase::PreGame {
                    // The pre-game list is inline (no popup): refresh it in place.
                    self.refresh_pregame_rows();
                } else {
                    self.open_save_load(SaveLoadMode::Load);
                }
            }
        }
    }

    /// The pre-game screen's inline saved-games list (round 41). It is built when the screen is
    /// entered (`Shell::enter`); its rows arrive through [`Shell::sync_pregame_rows`].
    pub(super) fn ensure_pregame_list(&mut self) -> R<()> {
        if self
            .saveload
            .as_ref()
            .is_some_and(|ui| ui.window.style() == sf_ui::ListStyle::Pregame)
        {
            self.sync_pregame_rows();
            return Ok(());
        }
        let Some(boot) = self.boot.as_ref() else {
            return Ok(());
        };
        // The list the warmer built ahead (round 47, item 13): the click that opened the
        // screen otherwise built it and its fonts on the window thread (~180 ms).
        let built = self.warm_pregame_list.take();
        if built.is_some() {
            // Keep one ahead: the screen can be lent to the worker for its picture (perf-r48) and
            // asked for again, and the next install should not build the list on this thread.
            self.request_screen(super::warm::WarmRequest::PregameList);
        }
        let (window, layout) = match built {
            Some(boxed) => *boxed,
            None => {
                if crate::perf_probe::profiling() {
                    eprintln!("profile: pre-game list built on the window thread");
                }
                let strings = boot.strings.clone();
                let mut loader = self.asset_loader();
                let window = sf_ui::SaveLoadWindow::new_pregame(&mut loader, &strings)?;
                let layout = sf_ui::FontSet::load(&mut loader, sf_ui::CANVAS_HEIGHT, FONTS)?;
                (window, layout)
            }
        };
        self.saveload = Some(SaveLoadUi {
            window,
            layout,
            picture: Default::default(),
            rows_ready: false,
        });
        let run = self.my_tuning();
        if let Some(ui) = self.saveload.as_mut() {
            ui.window.set_run_tuning(run);
        }
        self.sync_pregame_rows();
        Ok(())
    }

    /// Fill the pre-game list with the parsed rows of its save folders, once they are there.
    /// Without a warmer the rows are parsed here (as the popup does); with one they arrive
    /// from the worker and the screen picks them up on a later frame.
    pub(super) fn sync_pregame_rows(&mut self) {
        let Some(ui) = self.saveload.as_ref() else {
            return;
        };
        if ui.rows_ready || ui.window.style() != sf_ui::ListStyle::Pregame {
            return;
        }
        let dirs = self.save_list_dirs();
        let rows = match self.warm_rows.get(&dirs) {
            Some(rows) => rows.clone(),
            None => {
                self.request_save_rows();
                if self.warmer.is_some() {
                    return;
                }
                self.note_window_build();
                crate::saves::rows_from_dirs(&dirs)
            }
        };
        if let Some(ui) = self.saveload.as_mut() {
            ui.rows_ready = true;
        }
        // The list shows the selected hero's saves (`heroes.rs`), of this game type only.
        let rows = self.campaign_rows(rows, true);
        self.apply_pregame_heroes(rows);
        if let Some(ui) = self.pregame.as_mut() {
            ui.screen.touch_list();
        }
    }

    /// After a delete on the pre-game list: drop the folders' cached rows and parse them again.
    fn refresh_pregame_rows(&mut self) {
        self.invalidate_save_rows();
        if let Some(ui) = self.saveload.as_mut() {
            ui.window.set_entries(Vec::new());
            ui.rows_ready = false;
        }
        self.sync_pregame_rows();
    }

    fn save_row_path(&self, i: usize) -> Option<PathBuf> {
        let row = self
            .saveload
            .as_ref()
            .and_then(|ui| ui.window.entries().get(i))?
            .clone();
        for p in crate::saves::collect_sav_files_all(&self.save_list_dirs()) {
            let r = crate::saves::row_from_file(&p);
            if r.label == row.label
                && r.timestamp == row.timestamp
                && r.is_char == row.is_char
                && r.player == row.player
            {
                return Some(p);
            }
        }
        None
    }

    pub(super) fn save_with_label(&mut self, label: &str) -> R<PathBuf> {
        let game = self
            .game
            .as_deref()
            .ok_or_else(|| err(ErrorKind::Schema, "there is no running game to save"))?;
        let (bytes, _warnings) = self.save_bytes(game, label)?;
        let dir = self.save_dir()?;
        // The file's prefix is the hero's name, as the quicksave's is (SAVE-01-01, -T12).
        let name = format!("{}~{}.sav", self.save_prefix(), clean_label(label));
        let written = crate::saves::write_save(&dir, &name, &bytes);
        if let Ok(path) = &written {
            if let Err(e) = self.write_char_save(path, &bytes) {
                self.note(format!("the character save was not written: {e}"));
            }
            self.write_mp_sidecar(path);
            self.forget_save_rows();
        }
        written
    }

    /// A save was written: the warmed rows of the save folders are stale (the campaign screen's
    /// heroes and the save list would miss it), so the next list parses them again.
    pub(super) fn forget_save_rows(&mut self) {
        self.invalidate_save_rows();
        // A pre-game list that is up keeps its parsed rows in the window: mark them stale so the
        // next sync reads the folders again (the run's own save would otherwise be missing,
        // round 47).
        if let Some(ui) = self.saveload.as_mut() {
            if ui.window.style() == sf_ui::ListStyle::Pregame {
                ui.rows_ready = false;
            }
        }
    }

    pub(super) fn fresh_save_bytes_with_label(
        &self,
        game: &Game,
        scripts: Option<&sf_gamesave::scripts::ScriptChunks>,
        dumps: &[PlatformDump],
        label: &str,
    ) -> R<Vec<u8>> {
        let map = game.map_path().to_path_buf();
        let mut doc = sf_map::MapDocument::load(&map)?;
        // The save's specials (chunk `0x12` rows) carry the re-kinded monuments (FACTION-02-4).
        sf_game::rts::substitute::apply(&mut doc, &game.world_ref().rts.rekinds);
        let database = self
            .boot
            .as_ref()
            .and_then(|boot| boot.catalogs.database.as_deref());
        // The scenario clock under the harness's pin, the system clock in a played game
        // (SAVE-01-79).
        let stamp = crate::scenario::save_time(game.world_ref().tick);
        let spec = FreshSpec {
            player: saved_hero_name(&self.hero_name, &self.player),
            map_path: retail_map_path(&map),
            label: label.to_string(),
            timestamp: stamp,
            avatar: Some(game.hero()),
        };
        let inputs = FreshInputs {
            world: game.world_ref(),
            doc: &doc,
            database,
            spec: &spec,
        };
        let mut overrides = match scripts {
            Some(c) => c.overrides(),
            None => Overrides::default(),
        };
        overrides.dump.push(sf_gamesave::fresh::game_info_chunk(
            &spec.player,
            self.hero_kit,
        ));
        overrides.frame = self.thumb.clone();
        overrides.prologue = self.prologue_record();
        overrides.seats = self.seat_state(game);
        overrides.groups = Some(encode_app_record(game, &self.plan_stash));
        // The live camera (chunk 0xFA1, CAM-01-10): a new game starts at the default view and a
        // save on any map carries where the player is looking, not one fixed block for Greyfell.
        overrides.camera = Some(game.camera_save().encode());
        overrides.ui = Some(game.ui_chunks());
        sf_gamesave::fresh::build_save_with_dumps(&inputs, &overrides, dumps)
            .map_err(|e| err(ErrorKind::Internal, format!("save: {e}")))
    }

    /// The computer seats' decision state as a save carries it (SAVE-01-T19, `sf_ai::brain::save`):
    /// a free game's seats' brains and memory, so a load continues the match instead of
    /// restarting every seat. `None` for a game with no computer seat (a campaign, a skirmish
    /// without one), which writes no record and keeps an unchanged resave byte-identical.
    pub(super) fn seat_state(&self, game: &Game) -> Option<Vec<u8>> {
        let bytes = game.computer().map(sf_ai::brain::save::encode)?;
        (!bytes.is_empty()).then_some(bytes)
    }

    /// The prologue game's created hero as a save carries it (SAVE-01-T17): the creation screen's
    /// choice while the tutorial's hand-over has not run (PLAY-01-17). A campaign without a
    /// prologue, and a game whose hand-over is done, carry none.
    pub(super) fn prologue_record(&self) -> Option<Vec<u8>> {
        self.prologue_avatar.as_ref().map(encode_prologue_hero)
    }
}

/// The kit words of the save at `path` (UI-01-305): the game-start data chunk of its
/// first dump that has one.
pub(super) fn saved_game_kit(path: &Path) -> Option<sf_gamesave::fresh::GameKit> {
    let file = sf_save::SaveFile::parse(&std::fs::read(path).ok()?).ok()?;
    let names = file.dump_names();
    names.iter().find_map(|name| {
        let dump = file.dump(name).ok()?;
        sf_gamesave::fresh::read_game_kit(&dump.chunk(0x1B58, 0)?.payload)
    })
}

/// The player's six control groups as a save carries them (extras image version 16,
/// SAVE-01-T50; ours, the original saves none, T35): version 1 of the record, then per slot a
/// `u16` count and that many `u16` figure ids. Empty when no group is set, so a save of a game
/// that never used one writes nothing.
pub(crate) fn encode_control_groups(game: &Game) -> Vec<u8> {
    const VERSION: u8 = 1;
    const SLOTS: usize = sf_ui::hud::CONTROL_GROUPS;
    if (0..SLOTS).all(|s| game.control_group(s).is_empty()) {
        return Vec::new();
    }
    let mut out = vec![VERSION];
    for slot in 0..SLOTS {
        let list = game.control_group(slot);
        let n = u16::try_from(list.len()).unwrap_or(u16::MAX);
        out.extend_from_slice(&n.to_le_bytes());
        for id in list.iter().take(usize::from(n)) {
            out.extend_from_slice(&id.to_le_bytes());
        }
    }
    out
}

/// The control groups a save record holds ([`encode_control_groups`]); `None` for a record that is
/// empty, of another version or cut short (the groups then load empty). Version 2 carries the
/// build queue after the groups ([`encode_app_record`]) and reads the same here.
pub(crate) fn decode_control_groups(bytes: &[u8]) -> Option<Vec<Vec<u16>>> {
    decode_groups_part(bytes).map(|(lists, _)| lists)
}

/// The groups and what follows them in the record.
fn decode_groups_part(bytes: &[u8]) -> Option<(Vec<Vec<u16>>, &[u8])> {
    let (&version, mut rest) = bytes.split_first()?;
    if version != 1 && version != 2 {
        return None;
    }
    let mut take = |n: usize| -> Option<&[u8]> {
        let (head, tail) = rest.split_at_checked(n)?;
        rest = tail;
        Some(head)
    };
    let mut lists = Vec::new();
    for _ in 0..sf_ui::hud::CONTROL_GROUPS {
        let n = usize::from(u16::from_le_bytes(take(2)?.try_into().ok()?));
        let raw = take(n.checked_mul(2)?)?;
        lists.push(
            raw.as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect(),
        );
    }
    Some((lists, rest))
}

/// What the application's record keeps of the global build queue (record version 2, ours; the
/// original saves no queue, SAVE-01-T50): the running map's queue and the queues of the maps the
/// player left, by map stem.
pub(crate) type PlanRecords = (
    crate::play::PlanRecord,
    BTreeMap<String, crate::play::PlanRecord>,
);

/// The application's record of a save: the control groups, and, once a build queue exists on any
/// map, the global build queue as version 2 of the record. Version 2 holds, after the groups, the
/// running map's plans and sites, then a `u16` count of the other maps and for each its `u16` name
/// length, the stem as UTF-8 and its plans and sites ([`crate::play::PlanRecord`]). A game with no
/// queue anywhere writes version 1, exactly what a build before the queue was kept writes.
pub(crate) fn encode_app_record(
    game: &Game,
    stash: &BTreeMap<String, crate::play::PlanRecord>,
) -> Vec<u8> {
    let current = game.plan_record();
    let running = game
        .map_path()
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let others: Vec<(&String, &crate::play::PlanRecord)> = stash
        .iter()
        .filter(|(stem, record)| !record.is_empty() && **stem != running)
        .collect();
    let mut out = encode_control_groups(game);
    if current.is_empty() && others.is_empty() {
        return out;
    }
    if out.is_empty() {
        // No group is set: the record still opens with the six (empty) lists.
        out.push(1);
        out.extend(std::iter::repeat_n(0u8, 2 * sf_ui::hud::CONTROL_GROUPS));
    }
    if let Some(version) = out.first_mut() {
        *version = 2;
    }
    current.encode(&mut out);
    let count = u16::try_from(others.len()).unwrap_or(u16::MAX);
    out.extend_from_slice(&count.to_le_bytes());
    for (stem, record) in others.into_iter().take(usize::from(u16::MAX)) {
        let name = stem.as_bytes();
        let len = u16::try_from(name.len()).unwrap_or(u16::MAX);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(name.get(..usize::from(len)).unwrap_or(name));
        record.encode(&mut out);
    }
    out
}

/// The build queues a record holds ([`encode_app_record`]): none for a version 1 record, an
/// empty one or a cut one (the queue then starts empty).
pub(crate) fn decode_plan_records(bytes: &[u8]) -> Option<PlanRecords> {
    if bytes.first() != Some(&2) {
        return None;
    }
    let (_, rest) = decode_groups_part(bytes)?;
    let (current, rest) = crate::play::PlanRecord::decode(rest)?;
    let (count, mut rest) = rest.split_first_chunk::<2>()?;
    let mut others = BTreeMap::new();
    for _ in 0..u16::from_le_bytes(*count) {
        let (len, tail) = rest.split_first_chunk::<2>()?;
        let (name, tail) = tail.split_at_checked(usize::from(u16::from_le_bytes(*len)))?;
        let stem = std::str::from_utf8(name).ok()?.to_string();
        let (record, tail) = crate::play::PlanRecord::decode(tail)?;
        others.insert(stem, record);
        rest = tail;
    }
    Some((current, others))
}

/// The prologue game's created hero as the save carries it (extra image version 11, SAVE-01-T17):
/// version 1 of the record, the fields of [`sf_game::AvatarChoice`] in declaration order, the name
/// as a length and UTF-8. It is OpenForce's own record; the engine never reads it.
pub(super) fn encode_prologue_hero(choice: &sf_game::AvatarChoice) -> Vec<u8> {
    const VERSION: u8 = 1;
    let mut out = vec![VERSION, u8::from(choice.female)];
    out.extend_from_slice(&choice.head.to_le_bytes());
    out.push(choice.archetype.school());
    out.push(choice.spec);
    out.push(choice.level);
    for stat in &choice.stats {
        out.extend_from_slice(&stat.to_le_bytes());
    }
    let name = choice.name.as_bytes();
    let len = u16::try_from(name.len()).unwrap_or(u16::MAX);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(name.get(..usize::from(len)).unwrap_or(name));
    out
}

/// [`encode_prologue_hero`]'s inverse: `None` for a record of another version, a short one or a
/// name that is not text (a save is not trusted, and an unreadable record leaves today's path).
pub(super) fn decode_prologue_hero(bytes: &[u8]) -> Option<sf_game::AvatarChoice> {
    let (&version, rest) = bytes.split_first()?;
    if version != 1 || rest.len() < 2 {
        return None;
    }
    let female = *rest.first()? != 0;
    let head = u16::from_le_bytes([*rest.get(1)?, *rest.get(2)?]);
    let archetype = sf_game::avatar::Archetype::from_school(*rest.get(3)?)?;
    let spec = *rest.get(4)?;
    let level = *rest.get(5)?;
    let mut stats = [0u16; 7];
    for (i, stat) in stats.iter_mut().enumerate() {
        let at = 6 + 2 * i;
        *stat = u16::from_le_bytes([*rest.get(at)?, *rest.get(at + 1)?]);
    }
    let at = 6 + 2 * stats.len();
    let len = usize::from(u16::from_le_bytes([*rest.get(at)?, *rest.get(at + 1)?]));
    let name = std::str::from_utf8(rest.get(at + 2..at + 2 + len)?).ok()?;
    Some(sf_game::AvatarChoice {
        name: name.to_string(),
        female,
        head,
        archetype,
        spec,
        stats,
        level,
    })
}

/// The name a save's hero block and player record carry: the avatar's own (the HUD's, what the
/// loaded save or the creation screen gave), else the player folder's. The folder's name is the
/// file name's, which is the player's, not always the hero's (SAVE-01-T12: the tutorial's
/// avatar, a file loaded under another name).
fn saved_hero_name(hero: &str, player: &str) -> String {
    if hero.is_empty() {
        player.to_string()
    } else {
        hero.to_string()
    }
}

fn clean_label(label: &str) -> String {
    let cleaned: String = label
        .chars()
        .filter(|c| {
            !matches!(
                c,
                '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '~'
            )
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "SAVE".to_string()
    } else {
        trimmed.to_string()
    }
}
impl Shell {
    pub(super) fn saveload_pointer(&mut self, viewport: (u32, u32), pressed: Option<bool>) {
        let view = sf_ui::Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let at = view.to_canvas(self.cursor.0 as i32, self.cursor.1 as i32);
        let (x, y) = at.unwrap_or((-1, -1));
        let mut event = None;
        if let Some(ui) = self.saveload.as_mut() {
            match pressed {
                None => ui.window.pointer_move(x, y),
                Some(true) => ui.window.pointer_down(x, y),
                Some(false) => event = ui.window.pointer_up(x, y),
            }
        }
        if let Some(ev) = event {
            self.save_load_outcome(ev);
        }
    }
}

/// The sentence the player reads when a save or a load failed. A refusal the game itself makes
/// (no saving in a cutscene or mid-flight) says what it is; anything else is `fallback` - the
/// developer's text (a chunk name, a byte offset) goes to the log, never to the screen.
fn failure_text(e: &impl std::fmt::Display, fallback: &str) -> String {
    let text = e.to_string();
    if text.contains("saving is not possible during a cutscene") {
        return "Saving is not possible during a cutscene".to_string();
    }
    if text.contains("no quicksave at") {
        return "There is no quicksave to load.".to_string();
    }
    fallback.to_string()
}

/// The bytes of a save written from a loaded game's own session (REVISIT-012). A write that fails
/// is an error the player sees ("Quicksave failed: ..."), never a smaller file: the fallback that
/// wrote the source save's old dumps and script chunks over the newer world is gone.
pub(super) fn state_written(written: Result<Vec<u8>, sf_gamesave::SaveGameError>) -> R<Vec<u8>> {
    written.map_err(|e| {
        err(
            ErrorKind::Internal,
            format!("the state could not be written: {e}"),
        )
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod state_tests {
    use super::*;

    #[test]
    fn a_save_carries_the_avatars_name_not_the_folders() {
        assert_eq!(saved_hero_name("Lincoln", "OpenForce"), "Lincoln");
        assert_eq!(saved_hero_name("", "OpenForce"), "OpenForce");
    }

    /// U11/SAVE-01-01: a save file's prefix is the hero's name, not the player folder's, so a load
    /// of `<other>~QUICKSAVE.sav` writes the next save as `<hero>~QUICKSAVE.sav` (the folder the
    /// file lies in stays the player's).
    #[test]
    fn a_save_files_prefix_is_the_heros_name_and_a_load_does_not_change_it() {
        let mut shell = crate::shell::tests::bare_shell(None);
        shell.player = "OpenForce".into();
        shell.hero_name = "Lincoln".into();
        assert_eq!(shell.save_prefix(), "Lincoln");
        assert_eq!(shell.quicksave_name(), "Lincoln~QUICKSAVE.sav");
        // A game whose hero block has no name (a file written before the record) keeps the
        // player folder's.
        shell.hero_name.clear();
        assert_eq!(shell.save_prefix(), "OpenForce");
    }

    /// SAVE-01-T17: the created hero a prologue game carries is written into the save and read
    /// back field for field; a record of another version, a short one or one whose name is not
    /// text is refused (the load then keeps today's path - the campaign arrives as the prologue's
    /// own avatar).
    #[test]
    fn the_created_hero_of_a_prologue_game_survives_its_record() {
        let created = sf_game::AvatarChoice {
            name: "Gareth".into(),
            female: true,
            head: 7,
            archetype: sf_game::avatar::Archetype::HeavyFighter,
            spec: 2,
            stats: [40, 40, 25, 25, 25, 25, 25],
            level: 3,
        };
        let bytes = encode_prologue_hero(&created);
        let back = decode_prologue_hero(&bytes).expect("the record reads");
        assert_eq!(back.name, created.name);
        assert_eq!(back.female, created.female);
        assert_eq!(back.head, created.head);
        assert_eq!(back.archetype, created.archetype);
        assert_eq!(back.spec, created.spec);
        assert_eq!(back.stats, created.stats);
        assert_eq!(back.level, created.level);
        // Not a record of this build: refused, never guessed at.
        assert!(decode_prologue_hero(&[]).is_none());
        let mut other = bytes.clone();
        if let Some(version) = other.first_mut() {
            *version = 2;
        }
        assert!(decode_prologue_hero(&other).is_none());
        let short = bytes.get(..bytes.len() - 1).unwrap_or(&[]);
        assert!(decode_prologue_hero(short).is_none());
        let mut bad_name = bytes.clone();
        let len = bad_name.len();
        if let Some(byte) = bad_name.get_mut(len - 6) {
            *byte = 0xFF;
        }
        assert!(decode_prologue_hero(&bad_name).is_none());
    }

    #[test]
    fn a_failed_state_write_is_an_error_not_a_smaller_save() {
        assert_eq!(state_written(Ok(vec![1, 2, 3])).unwrap(), vec![1, 2, 3]);
        let e = state_written(Err(sf_gamesave::SaveGameError::Chunk(
            "the save has no 0x1B5A chunk to carry the platform dumps".into(),
        )))
        .unwrap_err();
        assert!(e.to_string().contains("could not be written"), "{e}");
    }
}

/// ROBUST-01-06 end to end: the game as the crash guard leaves it. A forced panic inside the
/// running game (through the same `guard_live` the window loop uses) writes an emergency save
/// under its own name, never over the player's saves, and the file loads back through the app's
/// own reader into the world the last tick left (`World::sync_hash`, SAVE-01-T16).
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod crash_save_tests {
    use super::*;

    /// The install the corpus tests read, when one is configured.
    fn install() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.join("pak").is_dir())
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of-robust2-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn boot_for(install: &Path) -> Boot {
        Boot {
            catalogs: crate::play::Catalogs::load(Some(install)).unwrap(),
            strings: UiStrings::default(),
            addons: AddOns::detect(install),
        }
    }

    /// A shell with Greyfell running, no window and no scripts: the world the crash tests save.
    fn running_greyfell(install: &Path, save_dir: PathBuf) -> Shell {
        crate::shell::tests::running_shell(install, Some(save_dir))
    }

    #[test]
    fn a_panic_in_the_running_game_leaves_a_loadable_save_of_its_last_tick() {
        let Some(install) = install() else {
            return;
        };
        let dir = temp_dir("crash-save");
        let mut shell = running_greyfell(&install, dir.clone());
        // The player's own quicksave first, then the game it loads: the crash happens in the game
        // a player actually plays (a save written back into its own file), which is also the path
        // SAVE-01-T16 proves round-trips.
        let quicksave = shell.quicksave().expect("the quicksave is written");
        shell.quickload().expect("the quicksave loads");
        let quicksave_bytes = std::fs::read(&quicksave).unwrap();
        for _ in 0..5 {
            assert!(shell.tick(), "the world steps");
        }

        // The world's own account of itself at the last tick: taken inside the loop, after the
        // step and before the panic, so it is what the emergency save must hold.
        let mut saved_report = None;
        let mut saved_tick = 0;
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::shell::options::guard_live(&mut shell, |s| {
                s.tick();
                saved_tick = s.game.as_ref().unwrap().tick();
                saved_report = Some(s.game.as_ref().unwrap().world_ref().sync_report());
                panic!("the frame broke");
            });
        }));
        let saved_report = saved_report.expect("the world reported itself before the panic");
        let payload = caught.expect_err("the panic goes on after the save");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"the frame broke"));

        let mut saves: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "sav"))
            .collect();
        assert_eq!(
            saves.len(),
            2,
            "the quicksave and the crash's own file: {saves:?}"
        );
        let crash = saves
            .iter()
            .find(|p| p.file_name().unwrap().to_string_lossy().contains("~CRASH-"))
            .cloned()
            .expect("the emergency save has its own name")
            .to_path_buf();
        assert!(
            crash
                .file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with(".sav"),
            "{crash:?}"
        );
        saves.retain(|p| *p != quicksave);
        assert_eq!(
            std::fs::read(&quicksave).unwrap(),
            quicksave_bytes,
            "the player's quicksave was not touched"
        );

        // The file loads back into the world the last tick left, through the app's own load (the
        // save list's in-game path: world, session, dumps, fog), and it is exactly what the
        // player's own F5 save of that same moment loads to, part by part.
        let crash_report = load_report(&mut shell, &crash);
        assert_eq!(
            shell.game.as_ref().unwrap().tick(),
            saved_tick,
            "the save is the world of the last tick"
        );
        eprintln!(
            "the reload of the crash save against the world it was written from differs in {:?} \
             (the same parts an ordinary save of that world loses)",
            crash_report.differing(&saved_report)
        );
        let ours = shell.quicksave().expect("a quicksave of the same world");
        let quick_report = load_report(&mut shell, &ours);
        assert_eq!(
            crash_report.differing(&quick_report),
            Vec::new(),
            "the crash save holds what the player's own save holds"
        );
        assert_eq!(
            crash_report.total(),
            quick_report.total(),
            "and not one part more or less"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Load `path` through the app's own in-game load and take the world's report of itself.
    fn load_report(shell: &mut Shell, path: &Path) -> sf_game::sync::SyncReport {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        shell.load_named_save(&name).expect("the save loads");
        shell.game.as_ref().unwrap().world_ref().sync_report()
    }

    /// The next start (ROBUST-01-06): the file a crashed run left is offered, and a yes loads it
    /// through the menu's own Quickload path.
    #[test]
    fn the_next_start_offers_the_save_a_crashed_run_left() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        fn yes_asking(_title: &str, text: &str) -> bool {
            assert!(
                text.contains("~CRASH-"),
                "the question names the file: {text}"
            );
            assert!(text.contains("Do you want to load it now?"), "{text}");
            ASKED.fetch_add(1, Ordering::SeqCst);
            true
        }
        let Some(install) = install() else {
            return;
        };
        let _g = crate::gamelog::TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = temp_dir("crash-offer");
        let mut played = running_greyfell(&install, dir.clone());
        played.tick();
        let crash = played.emergency_save().expect("the crash save is written");

        // The next start: the menu, the same save folder, a player's dialog.
        let mut next = crate::shell::tests::bare_shell(Some(dir.clone()));
        next.game_type = GameType::OrderOfDawn;
        next.options.install = install.clone();
        next.boot = Some(boot_for(&install));
        let (file, log) = crate::gamelog::create(&dir, 7, 7, &["head".to_string()]).unwrap();
        crate::gamelog::test_open_player(file, &log, &dir);
        std::env::remove_var("OPENFORCE_NO_DIALOG");
        crate::crash::test_asker(Some(yes_asking));
        next.offer_crash_save();
        crate::crash::test_asker(None);
        crate::gamelog::test_close();
        assert_eq!(ASKED.load(Ordering::SeqCst), 1, "the start asked once");
        assert_eq!(
            next.options.load.as_deref(),
            Some(crash.as_path()),
            "a yes starts the crashed run's save"
        );
        assert_eq!(next.phase, Phase::Loading, "the loading screen starts");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The GPU error hook's answer (ROBUST-01-04): the app's frame writes the emergency save and
    /// clears the request the hook is waiting on.
    #[test]
    fn a_device_loss_is_answered_with_the_emergency_save() {
        let Some(install) = install() else {
            return;
        };
        let dir = temp_dir("crash-device");
        let mut shell = running_greyfell(&install, dir.clone());
        shell.tick();
        // The hand-over statics are process-wide: the crash module's device tests take turns
        // with this one (flake48).
        let _device = crate::crash::tests::device_test_lock();
        crate::crash::test_request_device_loss(sf_render::gpu::EXIT_GPU_DEVICE_LOST);
        assert_eq!(
            crate::crash::device_loss_waiting(),
            Some(sf_render::gpu::EXIT_GPU_DEVICE_LOST)
        );
        let path = shell
            .answer_device_loss()
            .expect("the device loss is answered with the game");
        assert_eq!(
            crate::crash::device_loss_waiting(),
            None,
            "the request is answered"
        );
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .contains("~CRASH-"),
            "{path:?}"
        );
        assert!(path.is_file(), "{path:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The lane's proof through the app's own path (SAVE-01-T18): a real game started as the menu
/// starts it, played (the avatar walks, one fight, one looted chest), saved with the player's F5
/// and loaded with the menu's F9, must be the world that never left - `World::sync_report` equal
/// part by part. `outputs` is not compared (the application drains those buffers, MP-01-05).
#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod save_hash_tests {
    use super::*;
    use sf_game::sync::{Subsystem, SyncReport};

    fn install() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.join("pak").is_dir())
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of-save4-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A new Greyfell game the way the menu starts one: a created hero, the campaign's slot, no
    /// window and no scripts.
    fn new_greyfell(install: &Path, save_dir: PathBuf) -> Shell {
        let mut shell = crate::shell::tests::bare_shell(Some(save_dir));
        shell.game_type = GameType::OrderOfDawn;
        shell.options.install = install.to_path_buf();
        shell.options.map = Some(
            install
                .join("map")
                .join("campaign")
                .join("000_Greyfell.map"),
        );
        shell.avatar = Some(crate::shell::tests::created_hero(
            "Gareth",
            2,
            sf_game::avatar::Archetype::HeavyFighter,
        ));
        shell.boot = Some(Boot {
            catalogs: crate::play::Catalogs::load(Some(install)).unwrap(),
            strings: UiStrings::default(),
            addons: AddOns::detect(install),
        });
        shell.start_loading();
        shell.load_game().expect("Greyfell builds");
        shell
    }

    /// The play before the save: the avatar walks to a chest, opens it and takes what is in it,
    /// and one hostile near it is fought (a corpse with loot, a hate table, a purse).
    fn play(shell: &mut Shell, ticks: u64) {
        let game = shell.game.as_deref_mut().expect("a running game");
        let hero = game.hero();
        let world = game.world_for_script();
        // A hostile next to the avatar: the map's own unit, spawned as an owner-0 figure so the
        // battle check engages it (a fight in the world, not a flag).
        let at = world.figure(hero).map(|f| f.cell).unwrap_or_default();
        let unit = world
            .figures()
            .find(|(_, f)| f.owner == 0 && f.unit_id != 0)
            .map(|(_, f)| f.unit_id)
            .unwrap_or(0);
        if unit != 0 {
            let near = sf_game::Cell::new(at.x.saturating_add(2), at.y);
            world.spawn_figure(unit, near, 0);
        }
        // A chest the avatar opens and loots.
        let chest = world.loot.chests().map(|(h, _)| h).next();
        if let Some(chest) = chest {
            if let Some(object) = world.map_objects.object(chest) {
                let cell = object.cell;
                if let Some(f) = world.figure_mut(hero) {
                    f.cell = cell;
                    f.destination = cell;
                }
            }
            let _ = world.open_chest(hero, chest);
        }
        // The avatar walks about, and the fight and the creature AI run.
        for step in 0..ticks {
            let offset = 1 + (step / 40) % 4;
            if step % 40 == 0 {
                if let Some(f) = world.figure(hero) {
                    let here = f.cell;
                    let to = sf_game::Cell::new(
                        here.x.saturating_add(offset as u16),
                        here.y.saturating_add(1),
                    );
                    world.order_walk(hero, to, false);
                }
            }
            world.step(&mut sf_game::GridPlanner);
        }
        // A corpse's loot, if the fight left one.
        let corpse = world.loot.corpses().map(|(h, _)| h).next();
        if let Some(corpse) = corpse {
            let _ = world.take_loot(hero, corpse);
        }
    }

    /// The parts of two reports that differ, the `outputs` buffer excluded (MP-01-05).
    fn differing(a: &SyncReport, b: &SyncReport) -> Vec<&'static str> {
        a.differing(b)
            .iter()
            .filter(|s| **s != Subsystem::Outputs)
            .map(|s| s.name())
            .collect()
    }

    /// A situation that ends the game (a cutscene or a missing game) makes the play stop; the
    /// test then compares what it has.
    fn tick(shell: &mut Shell, ticks: u64) {
        for _ in 0..ticks {
            if !shell.tick() {
                break;
            }
        }
    }

    /// A figure a free game's or a campaign's monument produces: owner 1, unit-less, race 1 and
    /// the worker kind (`rts::monument::worker_figure`), level 1. It takes the lowest free slot,
    /// which after a fight is below the avatar's - the state X6/pt-grey3 found the load mistaking
    /// for the hero. `None` when no slot below the avatar's is free.
    fn produce_a_worker_below(world: &mut sf_game::World, hero: u16) -> Option<u16> {
        // The lowest slot below the avatar's that a fight freed: the map figure that stood there
        // is gone and the produced worker takes its slot (X6: a worker at slot 61, the avatar at
        // 167).
        let slot = world
            .figures()
            .find(|(i, f)| *i < hero && f.owner == 0 && !f.is_free())
            .map(|(i, _)| i)?;
        let at = world.figure(hero).map(|f| f.cell).unwrap_or_default();
        world.insert(
            slot,
            sf_game::Figure {
                cell: at,
                destination: at,
                owner: play::HERO_OWNER,
                race: 1,
                unit_id: 0,
                level: 1,
                // A worker's creature row draws it at 100 (the save's default for a unit-less
                // figure with no row is 100 too, so both sides agree).
                scale: 100,
                job: sf_game::job::JobRecord {
                    task: sf_game::rts::task::WORKER,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        Some(slot)
    }

    /// The avatar as the player sees it: the slot the game controls and the figure the engine's
    /// own rule names the avatar (X6: a load took a worker with a lower slot for the hero).
    fn avatar_identity(shell: &Shell) -> (u16, Option<u16>, Option<(u16, u8, u8)>) {
        let game = shell.game.as_deref().expect("a running game");
        let world = game.world_ref();
        let hero = game.hero();
        (
            hero,
            world.avatar(),
            world.figure(hero).map(|f| (f.unit_id, f.race, f.job.task)),
        )
    }

    #[test]
    fn a_quicksave_of_a_running_campaign_is_the_world_that_never_left() {
        let Some(install) = install() else {
            return;
        };
        let dir = temp_dir("campaign");
        let mut shell = new_greyfell(&install, dir.clone());
        play(&mut shell, 300);
        // A produced worker in a slot below the avatar's (X6): the load must still find the hero.
        let hero = shell.game.as_ref().unwrap().hero();
        let worker = {
            let game = shell.game.as_deref_mut().unwrap();
            produce_a_worker_below(game.world_for_script(), hero)
        };
        let want = shell.game.as_ref().unwrap().world_ref().sync_report();
        assert!(want.tick > 0, "the world ran");
        let want_avatar = avatar_identity(&shell);

        // The player's own F5, then the menu's F9 into the same shell.
        shell.quicksave().expect("the quicksave is written");
        shell.quickload().expect("the quicksave loads");
        let got = shell.game.as_ref().unwrap().world_ref().sync_report();
        let parts = differing(&want, &got);
        let got_avatar = avatar_identity(&shell);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            worker.is_some(),
            "a worker took a free slot below the avatar's ({hero})"
        );
        assert_eq!(
            got_avatar, want_avatar,
            "the avatar (slot {hero}, its engine mark) is the one that never left; worker \
             {worker:?} was produced below it"
        );
        assert_eq!(
            got_avatar.0, hero,
            "the game controls the created hero, not the worker below its slot"
        );
        assert!(
            parts.is_empty(),
            "tick {} against {}, the parts that differ: {}",
            want.tick,
            got.tick,
            parts.join(", ")
        );
    }

    #[test]
    fn a_fresh_games_first_save_is_the_world_that_never_left() {
        let Some(install) = install() else {
            return;
        };
        let dir = temp_dir("fresh");
        let mut shell = new_greyfell(&install, dir.clone());
        tick(&mut shell, 60);
        play(&mut shell, 200);
        // A game with no session: the save is the fresh builder's whole file.
        assert!(shell.session.is_none(), "no save was loaded");
        // And a produced worker in a slot below the avatar's (X6/pt-grey3).
        let hero = shell.game.as_ref().unwrap().hero();
        let worker = {
            let game = shell.game.as_deref_mut().unwrap();
            produce_a_worker_below(game.world_for_script(), hero)
        };
        let want = shell.game.as_ref().unwrap().world_ref().sync_report();
        let want_avatar = avatar_identity(&shell);
        shell.quicksave().expect("the quicksave is written");
        shell.quickload().expect("the quicksave loads");
        let got = shell.game.as_ref().unwrap().world_ref().sync_report();
        let parts = differing(&want, &got);
        let got_avatar = avatar_identity(&shell);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            worker.is_some(),
            "a worker took a free slot below the avatar's ({hero})"
        );
        assert_eq!(
            got_avatar, want_avatar,
            "the avatar is the figure that never left (worker {worker:?} below it)"
        );
        assert!(
            parts.is_empty(),
            "tick {} against {}, the parts that differ: {}",
            want.tick,
            got.tick,
            parts.join(", ")
        );
    }

    /// SAVE-01-65: a quicksave writes the character save beside it, and the game's
    /// own import reads the hero back from it as he stands.
    #[test]
    fn a_quicksave_writes_the_heros_character_save() {
        let Some(install) = install() else {
            return;
        };
        let dir = temp_dir("charsave");
        let mut shell = new_greyfell(&install, dir.clone());
        tick(&mut shell, 60);
        let quicksave = shell.quicksave().expect("the quicksave is written");
        let name = quicksave.file_name().unwrap();
        let file = dir.join("char").join(name);
        let imported = crate::saves::import_from_file(&file).expect("a character save");

        let game = shell.game.as_ref().unwrap();
        let world = game.world_ref();
        let figure = world.figure(game.hero()).unwrap();
        assert_eq!(imported.choice.level, figure.level.max(1));
        assert_eq!(
            imported.base_words[0],
            figure.stats.get(sf_game::AttributeId::Agility).base
        );
        let worn: Vec<(u8, u16)> = (0u8..)
            .zip(figure.equipment)
            .filter(|(_, item)| *item != 0)
            .collect();
        assert!(!worn.is_empty());
        assert_eq!(imported.worn(), worn);
        // The backpack and the kit's plan board, page by page.
        let mut carried: Vec<(u8, u16)> = imported.carried().map(|r| (r.kind, r.item)).collect();
        let mut held: Vec<(u8, u16)> = backpack_view(&shell).iter().map(|r| (r.0, r.2)).collect();
        assert!(
            held.iter().any(|(page, _)| *page == 0x1A),
            "the kit's plans"
        );
        carried.sort_unstable();
        held.sort_unstable();
        assert_eq!(carried, held);
        let row = crate::saves::row_from_file(&file);
        assert!(row.is_char);
        assert_eq!(row.label, "QUICKSAVE");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One backpack row: `(page, slot, item, count)`.
    type BagRow = (u8, u16, u16, u16);

    /// The hero's backpack as the inventory window lays it out: `(page, slot, item, count)` per
    /// entry, the page being the entry's own or its item's (`ingame::windows`), sorted.
    fn backpack_view(shell: &Shell) -> Vec<BagRow> {
        let world = shell.game.as_ref().unwrap().world_ref();
        let hero = shell.game.as_ref().unwrap().hero();
        let owner = world.figure(hero).map_or(1, |f| f.owner);
        let mut rows: Vec<_> = world
            .loot
            .inventory(owner)
            .map(|bag| {
                bag.entries
                    .iter()
                    .map(|e| {
                        let page = if e.page != 0 {
                            e.page
                        } else {
                            world
                                .loot
                                .catalog
                                .as_ref()
                                .and_then(|c| c.item(e.item))
                                .map_or(0, |i| i.page())
                        };
                        (page, e.slot, e.item, e.count)
                    })
                    .collect()
            })
            .unwrap_or_default();
        rows.sort_unstable();
        rows
    }

    /// G-F1 / B4 through the app: the hero's backpack after a quickload, and after a second
    /// quicksave and quickload, is the one the window showed before the first save - whatever
    /// the player picked up, in whichever order, with gaps left by what was taken out again.
    /// Each variant picks items of other pages from the chest by the loot rules (`open_chest` ->
    /// `give_loot`), once on a fresh game and once on a game that already went through a load.
    #[test]
    fn a_backpack_is_the_same_after_every_quickload_through_the_app() {
        let Some(install) = install() else {
            return;
        };
        let dir = temp_dir("backpack");
        let mut shell = new_greyfell(&install, dir.clone());
        tick(&mut shell, 30);
        // Items of every page the item table has, two of each, in the table's own order.
        let by_page: std::collections::BTreeMap<u8, Vec<u16>> = {
            let world = shell.game.as_ref().unwrap().world_ref();
            let catalog = world.loot.catalog.as_ref().expect("the item catalogue");
            let mut m: std::collections::BTreeMap<u8, Vec<u16>> = Default::default();
            for id in 1..=6000u16 {
                if let Some(info) = catalog.item(id) {
                    let p = info.page();
                    let v = m.entry(p).or_default();
                    if p != 0 && v.len() < 4 {
                        v.push(id);
                    }
                }
            }
            m.remove(&0);
            m
        };
        assert!(by_page.len() >= 5, "the item table has pages: {by_page:?}");
        let pages: Vec<u8> = by_page.keys().copied().collect();
        // The variants: which items are picked (indices into the pages' lists), and whether an
        // entry is taken out again afterwards (a gap).
        type Picks<'a> = (&'a [(usize, usize)], Option<usize>);
        let variants: [Picks; 6] = [
            (&[(0, 0)], None),
            (&[(0, 0), (1, 0), (2, 0), (3, 0)], None),
            (&[(3, 1), (3, 0), (0, 1), (2, 1)], Some(1)),
            (&[(1, 1), (1, 0), (1, 2), (1, 3)], Some(0)),
            (&[(4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0)], Some(2)),
            (&[(2, 2), (2, 3), (4, 1), (0, 2)], Some(3)),
        ];
        for (n, (picks, gap)) in variants.iter().enumerate() {
            let items: Vec<u16> = picks
                .iter()
                .filter_map(|&(p, i)| {
                    pages
                        .get(p % pages.len())
                        .and_then(|pg| by_page.get(pg))
                        .and_then(|v| v.get(i % v.len().max(1)).copied())
                })
                .collect();
            {
                let game = shell.game.as_deref_mut().unwrap();
                let hero = game.hero();
                let world = game.world_for_script();
                let chest = world
                    .loot
                    .chests()
                    .map(|(h, _)| h)
                    .nth(n % 2)
                    .or_else(|| world.loot.chests().map(|(h, _)| h).next())
                    .expect("a chest");
                let at = world.map_objects.object(chest).unwrap().cell;
                if let Some(f) = world.figure_mut(hero) {
                    f.cell = at;
                    f.destination = at;
                }
                world.loot.set_chest_items(chest, items.clone());
                let got = world.open_chest(hero, chest).expect("the chest opens");
                assert!(!got.is_empty(), "variant {n}: the chest gave {items:?}");
                if let Some(g) = gap {
                    let owner = world.figure(hero).unwrap().owner;
                    let mut bag = world.loot.inventory(owner).cloned().unwrap_or_default();
                    let at = g % bag.entries.len().max(1);
                    bag.remove_at(at);
                    world.loot.set_inventory(owner, bag);
                }
            }
            let before = backpack_view(&shell);
            for round in 1..=3 {
                shell.quicksave().expect("the quicksave is written");
                shell.quickload().expect("the quicksave loads");
                let after = backpack_view(&shell);
                assert_eq!(
                    after, before,
                    "variant {n} ({items:?}, gap {gap:?}): the backpack after quickload {round}"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Greyfell -> Liannon -> Greyfell with the avatar. The map the player left comes back from
    /// its dump (CAMPAIGN-01-09): its figures, buildings, RTS state, loot and clock are the ones
    /// it had. A revisit resets the player's own things, not the map's: the avatar arrives at the
    /// named cell (the player carry, CAMPAIGN-01-12), and the map change gives the fresh map's own
    /// start state. The revisited world then saves and loads as itself (SAVE-01-T18).
    #[test]
    fn a_revisit_keeps_the_map_the_player_left() {
        let Some(install) = install() else {
            return;
        };
        let dir = temp_dir("revisit");
        let mut shell = new_greyfell(&install, dir.clone());
        play(&mut shell, 120);
        let (left_tick, chests, corpses, object_count, figure_count) = {
            let world = shell.game.as_ref().unwrap().world_ref();
            (
                world.tick,
                world
                    .loot
                    .chests()
                    .map(|(h, items)| (h, items.to_vec()))
                    .collect::<Vec<_>>(),
                world
                    .loot
                    .corpses()
                    .map(|(h, items)| (h, items.to_vec()))
                    .collect::<Vec<_>>(),
                world.map_objects.iter().count(),
                world.figures().count(),
            )
        };
        assert!(!chests.is_empty(), "the play looted a chest on Greyfell");
        // Greyfell (63) -> Liannon (1), then back to Greyfell's own bind point.
        let back_to = sf_game::Cell::new(420, 237);
        shell
            .begin_travel_to(1, sf_game::Cell::new(30, 30), "test: Liannon".into())
            .expect("Liannon is in the campaign tables");
        shell.load_game().expect("Liannon builds");
        assert_eq!(
            shell.game.as_ref().unwrap().world_ref().platform,
            1,
            "the new map runs as Liannon"
        );
        shell
            .begin_travel_to(63, back_to, "test: Greyfell".into())
            .expect("Greyfell is in the campaign tables");
        shell.load_game().expect("Greyfell comes back");
        let world = shell.game.as_ref().unwrap().world_ref();
        assert_eq!(world.platform, 63, "the revisit runs as Greyfell again");
        // The map's own state is the dumped one: the clock and the loot it had.
        assert_eq!(world.tick, left_tick, "the map's clock came back");
        let back_chests = world
            .loot
            .chests()
            .map(|(h, items)| (h, items.to_vec()))
            .collect::<Vec<_>>();
        assert_eq!(back_chests, chests, "every chest holds what it held");
        let back_corpses = world
            .loot
            .corpses()
            .map(|(h, items)| (h, items.to_vec()))
            .collect::<Vec<_>>();
        assert_eq!(back_corpses, corpses, "every corpse keeps its loot");
        assert_eq!(
            world.map_objects.iter().count(),
            object_count,
            "the map's objects are the ones it had"
        );
        // What a revisit resets is the player's own: the avatar stands at the arrival cell it was
        // sent to - or the nearest free standing cell, the materialise placement (CAMPAIGN-01-10)
        // that also puts a new game's avatar on a blocked start - and the figures are the dumped
        // ones plus the avatar that came back.
        let hero = shell.game.as_ref().unwrap().hero();
        let arrived = world.figure(hero).map(|f| f.cell);
        assert!(
            arrived
                .is_some_and(|c| { c.x.abs_diff(back_to.x) <= 1 && c.y.abs_diff(back_to.y) <= 1 }),
            "the avatar arrives at {back_to:?} (or beside it): {arrived:?}"
        );
        assert!(
            world.figures().count() >= figure_count,
            "the map's figures came back with the avatar on top"
        );
        // The revisited world is a world that saves and loads as itself.
        let want = world.sync_report();
        shell.quicksave().expect("the quicksave is written");
        shell.quickload().expect("the quicksave loads");
        let got = shell.game.as_ref().unwrap().world_ref().sync_report();
        let parts = differing(&want, &got);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            parts.is_empty(),
            "the revisit at tick {} against its save at {}, the parts that differ: {}",
            want.tick,
            got.tick,
            parts.join(", ")
        );
    }
}

/// Round 3's app-path proofs (T-T1, T-T7b/T9, OWNER-1, STATS-TRAVEL): a save or a map change
/// through the shell's own loader, then what the session shows.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod revisit_tests {
    use super::*;
    use serde_json::Value;
    use sf_game::rts::monument::POWER_MAX;

    pub(super) fn install() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.join("pak").is_dir())
    }

    /// The owner's rule, on every road a map change takes (CAMPAIGN-01-12, r63 0b3dcf854): the
    /// RTS stock is the **map's** - it rides in the map's own save/dump (chunk `0x15` per player
    /// record, SAVE-01-13) - so a map reached for the first time starts from its own scripts and
    /// a map reached again reads its own dump. The player database carries the purse, the
    /// inventory, the hero records, the spells and the bind points, never the wood, stone, iron
    /// or food. **Leaving a map resets the player's slot before its dump is written**
    /// (CAMPAIGN-01-24, 0x007270C0 -> 0x006A1820): a map the player left holds stock 0 and rune
    /// power 10000/10000, so the revisit finds the reset slot, not what was gathered there. A
    /// save made on a map keeps that map's slot as it stood. The roads: the portal, a bind point
    /// on another map, the dev menu's map picker, a save/load (also of a save made on another
    /// map) and the return visit.
    #[test]
    fn goods_stay_with_the_map_they_were_gathered_on_along_every_road() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let wood = |shell: &Shell| stock(shell, sf_game::rts::good::WOOD);
        let stone = |shell: &Shell| stock(shell, sf_game::rts::good::STONE);
        let mut shell = greyfell_shell(&install, "goods-road");
        let goods = |shell: &Shell| (wood(shell), stone(shell));
        assert_eq!(
            goods(&shell),
            (0, 0),
            "a new Greyfell starts with no stock of its own"
        );
        add_stock(&mut shell, sf_game::rts::good::WOOD, 250);
        add_stock(&mut shell, sf_game::rts::good::STONE, 33);
        set_power(&mut shell, (6_000, POWER_MAX));
        assert_eq!(goods(&shell), (250, 33));
        assert_eq!(
            power(&shell),
            (6_000, POWER_MAX),
            "Greyfell's spent rune power"
        );
        // The save of another map, kept aside: every quicksave of this hero writes the same
        // name, so the Greyfell file is copied under its own before the travel.
        let greyfell_save = shell.quicksave().expect("the Greyfell save is written");
        let kept = scratch("goods-road-greyfell").join("Greyfell.sav");
        std::fs::copy(&greyfell_save, &kept).expect("the Greyfell save is kept aside");

        // 1. The portal: Greyfell's portal 1117 is table 2053's row to Liannon (platform 1).
        shell
            .begin_travel(sf_game::MapChange {
                portal_id: 1117,
                player: 1,
            })
            .expect("portal 1117 leads to Liannon");
        shell.load_game().expect("Liannon builds");
        assert_eq!(platform_of(&shell), 1, "the portal arrives on Liannon");
        assert_eq!(
            goods(&shell),
            (0, 0),
            "Liannon keeps its own stock: Greyfell's 250 wood and 33 stone did not cross"
        );
        assert_eq!(
            power(&shell),
            (POWER_MAX, POWER_MAX),
            "and its own rune power: a first visit starts full, Greyfell's 6000 did not cross"
        );

        // 2. A save on Liannon is Liannon's: F5 then F9 keeps the 7 wood gathered there.
        add_stock(&mut shell, sf_game::rts::good::WOOD, 7);
        shell.quicksave().expect("the Liannon save is written");
        shell.quickload().expect("Liannon loads its own save");
        assert_eq!(platform_of(&shell), 1);
        assert_eq!(
            goods(&shell),
            (7, 0),
            "the map's save carries the map's own stock"
        );

        // 3. A bind point on another map: the player holds one on Greyfell and travels back.
        let back = sf_game::Cell::new(470, 338);
        {
            let game = shell.game.as_mut().expect("a game");
            game.world_for_script()
                .add_bind_point(sf_game::BindPoint::at(63, back));
            game.travel_to_bind_point(63, back.x, back.y);
        }
        // What the shell does with the game's request each frame (`Shell::next_frame`).
        let point = shell
            .game
            .as_mut()
            .and_then(|game| game.take_bind_travel())
            .expect("the bind point asks for the map change");
        shell
            .begin_travel_to(point.platform, point.cell(), "bind point".to_string())
            .expect("Greyfell's bind point leads back");
        shell.load_game().expect("Greyfell comes back");
        assert_eq!(platform_of(&shell), 63);
        assert_eq!(
            goods(&shell),
            (0, 0),
            "leaving Greyfell reset its slot before its dump was written (CAMPAIGN-01-24): the \
             revisit finds the reset stock, not the 250 wood gathered there"
        );
        assert_eq!(
            power(&shell),
            (POWER_MAX, POWER_MAX),
            "and the slot's fresh rune power, not the 6000 spent there nor Liannon's"
        );

        // 4. The dev menu's map picker, the same road the menu takes (`begin_travel_to_start`):
        //    a map with stored resources reads its own dump, not the map just left.
        shell
            .begin_travel_to_start(1, "dev menu".to_string())
            .expect("the dev menu offers Liannon");
        shell.load_game().expect("Liannon builds");
        assert_eq!(platform_of(&shell), 1);
        assert_eq!(
            goods(&shell),
            (0, 0),
            "leaving Liannon reset its slot too: its dump holds the reset stock, not the 7 wood"
        );
        assert_eq!(
            power(&shell),
            (POWER_MAX, POWER_MAX),
            "its slot's fresh rune power"
        );

        // 5. The in-game load of a save made on **another map**: the Greyfell file, loaded
        //    while Liannon runs, is Greyfell's world and Greyfell's stock.
        shell.options.load = Some(kept);
        shell.load_game().expect("the Greyfell save loads");
        assert_eq!(platform_of(&shell), 63, "the loaded save's map runs");
        assert_eq!(
            goods(&shell),
            (250, 33),
            "the loaded world is Greyfell's: its own stock, not Liannon's 7"
        );
        assert_eq!(
            power(&shell),
            (6_000, POWER_MAX),
            "the loaded world's own rune power, as its save wrote it"
        );
    }

    /// The player's rune power `(current, max)` on the running map.
    fn power(shell: &Shell) -> (u32, u32) {
        let world = shell.game.as_ref().expect("a running game").world_ref();
        let player = world
            .figure(world.avatar().unwrap_or(0))
            .map_or(1, |f| f.owner);
        world.rts.power_of(player)
    }

    fn set_power(shell: &mut Shell, pair: (u32, u32)) {
        let world = shell
            .game
            .as_mut()
            .expect("a running game")
            .world_for_script();
        let player = world
            .figure(world.avatar().unwrap_or(0))
            .map_or(1, |f| f.owner);
        world.rts.power.insert(player, pair);
    }

    /// The stock of the running game's player in the light bank (`0`), the campaign hero's.
    fn stock(shell: &Shell, good: u8) -> u32 {
        let world = shell.game.as_ref().expect("a running game").world_ref();
        let player = world
            .figure(world.avatar().unwrap_or(0))
            .map_or(1, |f| f.owner);
        world.rts.stocks.get(player).amount(0, good)
    }

    fn add_stock(shell: &mut Shell, good: u8, n: u32) {
        let world = shell
            .game
            .as_mut()
            .expect("a running game")
            .world_for_script();
        let player = world
            .figure(world.avatar().unwrap_or(0))
            .map_or(1, |f| f.owner);
        world.rts.stocks.get_mut(player).add(0, good, n);
    }

    fn platform_of(shell: &Shell) -> u32 {
        shell
            .game
            .as_ref()
            .expect("a running game")
            .world_ref()
            .platform
    }

    /// A new Greyfell game the way the menu starts one (no window, no scripts): a created hero,
    /// the campaign's first map, the shell's own save folder.
    fn greyfell_shell(install: &Path, tag: &str) -> Shell {
        let mut shell = crate::shell::tests::bare_shell(Some(scratch(tag)));
        shell.game_type = GameType::OrderOfDawn;
        shell.options.install = install.to_path_buf();
        shell.options.map = Some(
            install
                .join("map")
                .join("campaign")
                .join("000_Greyfell.map"),
        );
        shell.avatar = Some(crate::shell::tests::created_hero(
            "Gareth",
            2,
            sf_game::avatar::Archetype::HeavyFighter,
        ));
        shell.boot = Some(boot(install));
        shell.start_loading();
        shell.load_game().expect("Greyfell builds");
        shell
    }

    fn corpus() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_CORPUS")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
    }

    fn scratch(tag: &str) -> PathBuf {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
        let dir = base.join("save6-r3-tests").join(tag);
        std::fs::create_dir_all(&dir).expect("a scratch folder under target");
        dir
    }

    /// Copy one read-only playtest save under `target\` (the corpus stays untouched).
    fn playtest_save(tag: &str, relative: &str) -> Option<PathBuf> {
        let base = std::env::var_os("SPELLFORCE_PLAYTEST")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .or_else(|| {
                let target = std::env::var_os("CARGO_TARGET_DIR")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)?;
                let dir = target.parent()?.join("playtest");
                dir.is_dir().then_some(dir)
            })?;
        let source = base.join(relative);
        if !source.is_file() {
            eprintln!("skipped: no playtest save at {}", source.display());
            return None;
        }
        let name = relative.rsplit(['\\', '/']).next().unwrap_or(relative);
        let copy = scratch(tag).join(name);
        std::fs::copy(&source, &copy).expect("the playtest save copies under target");
        Some(copy)
    }

    fn boot(install: &Path) -> Boot {
        Boot {
            catalogs: crate::play::Catalogs::load(Some(install)).expect("the install's catalogs"),
            strings: UiStrings::default(),
            addons: AddOns::detect(install),
        }
    }

    /// The shell the window loads a save with: no window, scripts on, the install's catalogs.
    fn load_shell(install: &Path, save: PathBuf, tag: &str) -> Shell {
        let mut shell = crate::shell::tests::bare_shell(Some(scratch(tag)));
        shell.async_load = true;
        shell.options.no_scripts = false;
        shell.options.install = install.to_path_buf();
        shell.options.corpus = corpus();
        shell.options.load = Some(save);
        shell.boot = Some(boot(install));
        shell.start_loading();
        shell
    }

    /// Pump the loading worker and the frames until the game runs.
    fn wait_in_game(shell: &mut Shell) {
        shell.spawn_load();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
        loop {
            if let Some(built) = shell.poll_load() {
                shell.finish_load(built.expect("the loading worker builds the map"));
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the loading worker did not finish in 300 s"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        for _ in 0..600 {
            shell.next_frame((1280, 720));
            if shell.awaiting_scene && shell.game.is_some() {
                shell.scene_handed_for_wait = true;
                shell.scene_uploaded(0);
            }
            if shell.phase == Phase::InGame {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the load never reached InGame");
    }

    /// One frame with a one-tick budget (the shell's own tick), the scene quirk included.
    fn frame(shell: &mut Shell) {
        shell.next_frame((1280, 720));
        if shell.awaiting_scene && shell.game.is_some() {
            shell.scene_handed_for_wait = true;
            shell.scene_uploaded(0);
        }
    }

    fn probe(shell: &Shell, path: &str) -> Value {
        crate::scenario::observe::key(shell, path, (1280, 720))
            .map(|(v, _)| v)
            .unwrap_or(Value::Null)
    }

    /// TST-13 (settingsload20): the load's lost-state notice on the **save-load** path, not only as
    /// a hand-built `Built`. A save whose state-machine table (`0x1770`) does not decode still
    /// loads; its scripts cannot be restored, and the player is told on the HUD (REVISIT-001/005),
    /// not only in the log. Before this the notice was asserted only through `install_built` with an
    /// injected list; this drives the file through the menu's load.
    #[test]
    fn a_save_whose_script_state_did_not_decode_says_so_on_the_hud() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        if corpus().is_none() {
            return;
        }
        // A Greyfell game with its scripts, saved the way the player's F5 saves it.
        let mut shell = crate::shell::tests::bare_shell(Some(scratch("tst13-source")));
        shell.game_type = GameType::OrderOfDawn;
        shell.options.install = install.clone();
        shell.options.corpus = corpus();
        shell.options.no_scripts = false;
        shell.options.map = Some(
            install
                .join("map")
                .join("campaign")
                .join("000_Greyfell.map"),
        );
        shell.avatar = Some(crate::shell::tests::created_hero(
            "Gareth",
            2,
            sf_game::avatar::Archetype::HeavyFighter,
        ));
        shell.boot = Some(boot(&install));
        shell.start_loading();
        shell.load_game().expect("Greyfell builds");
        for _ in 0..20 {
            assert!(shell.tick(), "the world steps");
        }
        let path = shell.quicksave().expect("the quicksave is written");
        // Replace **every** dump's state-machine table (the live map's and a retail copy's) by a
        // payload the reader refuses: chunk version 13, a count of one machine and no entry -
        // `GdStateMachineTable::decode` names the truncation. (Four zero bytes would be a valid
        // *empty* table, which the load restores as nothing.) The save still loads; its scripts
        // cannot be restored.
        let mut bytes = std::fs::read(&path).expect("the quicksave reads");
        let mut patched = 0;
        loop {
            let source = sf_save::SaveFile::parse(&bytes).expect("the save parses");
            let Some(dump) = source.dump_names().into_iter().find(|name| {
                source.dump(name).is_ok_and(|d| {
                    d.chunk(0x1770, 0)
                        .is_some_and(|c| c.payload != [1, 0, 0, 0] || c.version != 13)
                })
            }) else {
                break;
            };
            bytes = source
                .write_dump_chunk(&dump, 0x1770, 13, &[1, 0, 0, 0])
                .expect("the table is rewritten");
            patched += 1;
        }
        assert!(patched >= 1, "the save held the state-machine table");
        std::fs::write(&path, &bytes).expect("the save is written back");

        // The menu's load: the loading worker builds the map, the shell installs it.
        let mut loaded = load_shell(&install, path, "tst13-load");
        wait_in_game(&mut loaded);
        let notice = loaded
            .game
            .as_ref()
            .and_then(|game| game.ui())
            .and_then(|ui| ui.notice_text())
            .unwrap_or_default()
            .to_string();
        assert!(
            notice.contains(crate::shell::Shell::LOST_STATE_NOTICE),
            "the HUD carries the loss: {notice:?}"
        );
    }

    /// The frame's tick budget and the scene hand-over are process-wide (the shell's own
    /// statics), so the tests that drive frames take this lock one at a time.
    static FRAME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn frame_lock() -> std::sync::MutexGuard<'static, ()> {
        FRAME_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn world_tick(shell: &Shell) -> u64 {
        shell.game.as_ref().map_or(0, |g| g.world_ref().tick)
    }

    /// T-T1: the tutorial's shown info text is in the save and comes back on the HUD's row after
    /// a load, and the chain that waits on `IsInfoTextActive` keeps firing.
    #[test]
    fn a_load_shows_the_tutorials_info_text_and_the_chain_goes_on() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(save) = playtest_save("tut1", "pt-tut2/qs1_tick7371.sav") else {
            return;
        };
        let mut shell = load_shell(&install, save, "tut1");
        wait_in_game(&mut shell);
        let tick = world_tick(&shell);
        let info = shell
            .game
            .as_ref()
            .map(|g| g.world_ref().info_text.clone())
            .expect("a game");
        // SAVE-01-T13: the tip the screen showed is in the save and comes back whole.
        assert_eq!(
            info.shown.text, "Follow the path further toward the south.",
            "the tutorial save carries the shown tip"
        );
        assert_eq!(info.shown.tag, "TutInfo080");
        assert!(
            !info.timed && !info.shown.timed,
            "a text without ClearAfterSpeech stays, which is what the chain's IsInfoTextActive \
             gate reads (0x00A51A90)"
        );
        // The box shows it right after the load, and still does long after (UI-01-361). The tick
        // that puts it up follows the wall clock on a loaded machine: drive up to 30 by hand.
        let box_of = |shell: &Shell| {
            shell
                .game
                .as_ref()
                .and_then(|g| g.ui())
                .and_then(|ui| ui.info().map(|b| b.text.clone()))
        };
        let tip = Some("Follow the path further toward the south.".to_string());
        sf_render::set_frame_tick_budget(1);
        for _ in 0..30 {
            if box_of(&shell).is_some() {
                break;
            }
            frame(&mut shell);
        }
        assert_eq!(box_of(&shell), tip, "the box shows the loaded tip");
        for _ in 0..120 {
            frame(&mut shell);
        }
        sf_render::set_frame_tick_budget(0);
        assert_eq!(box_of(&shell), tip, "and 120 frames later");
        // The script's own state of the tip is unchanged by the load: the tip is still the shown
        // one (the chain's own gate), and the tutorial's machine fired nothing by itself - it
        // waits for the player, as it did before the save.
        assert!(
            world_tick(&shell) >= tick + 100,
            "the session ran on after the load ({} -> {})",
            tick,
            world_tick(&shell)
        );
        // The chain goes on: the next step (`Tutorial#` after the hero's call, n3358.lua 758-772)
        // waits for `IsGlobalFlagTrue{PlayerInRangeUndeadCity}` and `IsInfoTextActive`. The flag is
        // the script's own gate (its area trigger sets it when the player walks there); with it
        // true, the loaded machine fires the step and `TutInfo081` is shown.
        assert_eq!(
            world_of(&shell).info_text.shown.tag,
            "TutInfo080",
            "control: without the flag the chain waits on the same tip"
        );
        shell
            .game
            .as_deref_mut()
            .and_then(|g| g.script_mut())
            .expect("the script")
            .set_global_flag("gfPlayerInRangeUndeadCity", true);
        let mut tags = Vec::new();
        sf_render::set_frame_tick_budget(1);
        for _ in 0..400 {
            frame(&mut shell);
            let tag = shell
                .game
                .as_ref()
                .map(|g| g.world_ref().info_text.shown.tag.clone())
                .unwrap_or_default();
            if tags.last() != Some(&tag) {
                tags.push(tag);
            }
        }
        sf_render::set_frame_tick_budget(0);
        assert!(
            tags.contains(&String::from("TutInfo081")),
            "the next step's text comes after the load, the tags seen: {tags:?}"
        );
    }

    /// The shell's own travel to a campaign platform (the map change the player makes through a
    /// portal): the carry goes with the avatar, the left map's dump is taken, the new map builds.
    fn travel(shell: &mut Shell, platform: u32, at: sf_game::Cell) {
        shell
            .begin_travel_to(platform, at, format!("test: platform {platform}"))
            .expect("the platform is in the campaign tables");
        shell.load_game().expect("the map builds");
        assert_eq!(
            shell.game.as_ref().unwrap().world_ref().platform,
            platform,
            "the shell runs the map"
        );
    }

    /// RTS-01-16 through the shell: a map entered again from its kept dump has every deposit
    /// below 75 % of its maximum raised to 75 % (0x006BC680); the first visit of the other map
    /// has nothing to top up.
    #[test]
    fn a_map_entered_again_tops_its_deposits_up() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        if corpus().is_none() {
            return;
        }
        let mut shell = crate::shell::tests::bare_shell(Some(scratch("rts26-return")));
        shell.game_type = GameType::OrderOfDawn;
        shell.options.install = install.clone();
        shell.options.corpus = corpus();
        shell.options.no_scripts = true;
        shell.options.map = Some(
            install
                .join("map")
                .join("campaign")
                .join("000_Greyfell.map"),
        );
        shell.avatar = Some(crate::shell::tests::created_hero(
            "Gareth",
            2,
            sf_game::avatar::Archetype::HeavyFighter,
        ));
        shell.boot = Some(boot(&install));
        shell.start_loading();
        shell.load_game().expect("Greyfell builds");
        let (id, max) = {
            let world = shell.game.as_deref_mut().unwrap().world_for_script();
            let (&id, o) = world
                .rts
                .objects
                .resources
                .iter_mut()
                .find(|(_, o)| o.max >= 40)
                .expect("Greyfell places deposits");
            o.amount = 10;
            (id, o.max)
        };
        travel(&mut shell, 1, sf_game::Cell::new(114, 23));
        travel(&mut shell, 63, sf_game::Cell::new(470, 338));
        let resources = &world_of(&shell).rts.objects.resources;
        let amount = resources.get(&id).expect("the deposit").amount;
        assert_eq!(u32::from(amount), u32::from(max) * 75 / 100);
    }

    /// Run `frames` frames of `per` ticks each; counts the frames that began a cutscene.
    fn run_counting_cutscenes(shell: &mut Shell, frames: u32, per: u32) -> u32 {
        sf_render::set_frame_tick_budget(per);
        let mut began = 0;
        let mut was = shell.game.as_ref().is_some_and(|g| g.in_cutscene());
        for _ in 0..frames {
            frame(shell);
            let now = shell.game.as_ref().is_some_and(|g| g.in_cutscene());
            if now && !was {
                began += 1;
            }
            was = now;
        }
        sf_render::set_frame_tick_budget(0);
        began
    }

    fn world_of(shell: &Shell) -> &sf_game::World {
        shell.game.as_ref().expect("a game").world_ref()
    }

    fn alive_npc(shell: &Shell, npc: u32) -> bool {
        let w = world_of(shell);
        w.find_npc(npc)
            .and_then(|h| w.figure(h))
            .is_some_and(|f| !f.has_flag(sf_game::figure::figure_flags::DEAD))
    }

    fn player_flag(shell: &Shell, name: &str) -> Option<i64> {
        let chunks = shell.game.as_ref()?.script()?.export_chunks().ok()?;
        chunks
            .vars
            .rows
            .iter()
            .find(|r| r.name == name)
            .map(|r| i64::from(r.int_value))
    }

    /// OWNER-1 through the app: Greyfell -> Liannon -> Greyfell -> Liannon by the shell's own map
    /// change, then a save on Liannon, a load, and the same returns. Each return must show what
    /// the player did there: the opening cutscene stays played, a killed npc stays dead, a looted
    /// chest stays looted, a razed camp stays razed, a flag set on the other map is still set,
    /// Liannon's quest-opened gate stays open and its burnt hut stays burnt.
    #[test]
    fn returning_to_a_map_keeps_what_the_player_did_there_through_the_app() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        if corpus().is_none() {
            return;
        }
        let dir = scratch("owner1");
        let mut shell = crate::shell::tests::bare_shell(Some(dir.clone()));
        shell.game_type = GameType::OrderOfDawn;
        shell.options.install = install.clone();
        shell.options.corpus = corpus();
        shell.options.no_scripts = false;
        shell.options.map = Some(
            install
                .join("map")
                .join("campaign")
                .join("000_Greyfell.map"),
        );
        shell.avatar = Some(crate::shell::tests::created_hero(
            "Gareth",
            2,
            sf_game::avatar::Archetype::HeavyFighter,
        ));
        shell.boot = Some(boot(&install));
        shell.start_loading();
        shell.load_game().expect("Greyfell builds");

        // The opening scene plays on the first entry (the proof is not vacuous).
        let opening = run_counting_cutscenes(&mut shell, 900, 10);
        assert!(opening >= 1, "the first entry plays the opening scene");
        // Out of every scene (the opening at tick 40, Dark Rohen's near tick 6000) before the
        // player leaves: a scene left half played resumes on the return, which is no replay.
        for _ in 0..200 {
            if !shell.game.as_ref().is_some_and(|g| g.in_cutscene()) {
                break;
            }
            run_counting_cutscenes(&mut shell, 10, 10);
        }

        // What the player does on Greyfell.
        let (victim, chest) = {
            let game = shell.game.as_deref_mut().unwrap();
            let hero = game.hero();
            let world = game.world_for_script();
            let victim = world
                .figures()
                .filter(|(_, f)| !f.is_free() && f.npc_id > 22 && f.npc_id != 2578 && f.owner != 1)
                .map(|(_, f)| f.npc_id)
                .next()
                .expect("Greyfell places a scripted npc");
            let h = world.find_npc(victim).unwrap();
            sf_game::combat::apply_damage(world.figure_mut(h).unwrap(), u16::MAX);
            let chest = world
                .loot
                .chests()
                .find(|(_, items)| !items.is_empty())
                .map(|(h, _)| h)
                .expect("a chest with items");
            let at = world.map_objects.object(chest).unwrap().cell;
            if let Some(f) = world.figure_mut(hero) {
                f.cell = at;
                f.destination = at;
            }
            world.open_chest(hero, chest).expect("the chest opens");
            let camp: Vec<u16> = world.rts.records.keys().copied().collect();
            for i in &camp {
                world.rts.records.remove(i);
                world.buildings.remove(*i);
            }
            (victim, chest)
        };
        // The razed camp starts Dark Rohen's scene a few ticks later (CutSceneState_DarkRohen):
        // it plays to its end here, as the player would watch it, before the trip.
        let scene = run_counting_cutscenes(&mut shell, 30, 10);
        for _ in 0..300 {
            if !shell.game.as_ref().is_some_and(|g| g.in_cutscene()) {
                break;
            }
            run_counting_cutscenes(&mut shell, 10, 10);
        }
        let _ = scene;
        assert!(
            !alive_npc(&shell, victim),
            "the npc is dead before the trip"
        );

        // Liannon, first entry: a flag, the quest's solution opens the gate, the hut burns.
        travel(&mut shell, 1, sf_game::Cell::new(114, 23));
        for _ in 0..300 {
            if !shell.game.as_ref().is_some_and(|g| g.in_cutscene()) {
                break;
            }
            run_counting_cutscenes(&mut shell, 10, 10);
        }
        let gate = sf_game::Cell::new(66, 203);
        assert_eq!(
            world_of(&shell).map_objects.at(gate).map(|o| o.kind),
            Some(2013)
        );
        {
            let api = shell.game.as_deref_mut().unwrap().script_mut().unwrap();
            api.set_player_flag("pfFlagHinrikKnown", true);
            api.set_player_flag("pfQuestGetToEloniSolved", true);
        }
        let mut opened = false;
        for _ in 0..60 {
            run_counting_cutscenes(&mut shell, 10, 10);
            if world_of(&shell).map_objects.at(gate).map(|o| o.kind) != Some(2013) {
                opened = true;
                break;
            }
        }
        assert!(opened, "the script opened the gate");
        let open_kind = world_of(&shell).map_objects.at(gate).map(|o| o.kind);
        let hut = 1u16;
        {
            let world = shell.game.as_deref_mut().unwrap().world_for_script();
            assert!(world.rts.records.contains_key(&hut));
            world.rts.records.remove(&hut);
            world.buildings.remove(hut);
        }
        let standing = world_of(&shell).rts.records.len();

        let check_greyfell = |shell: &Shell, how: &str| {
            let world = world_of(shell);
            assert!(
                !alive_npc(shell, victim),
                "{how}: the killed npc stays dead"
            );
            assert!(
                world.loot.chest_items(chest).is_some_and(<[u16]>::is_empty),
                "{how}: the chest stays looted"
            );
            assert!(
                world.rts.records.is_empty() && world.buildings.iter().next().is_none(),
                "{how}: the razed camp stays razed"
            );
            assert_eq!(
                player_flag(shell, "pfFlagHinrikKnown"),
                Some(1),
                "{how}: the flag set on Liannon is set on Greyfell"
            );
        };
        let check_liannon = |shell: &Shell, how: &str| {
            let world = world_of(shell);
            assert_eq!(
                world.map_objects.at(gate).map(|o| o.kind),
                open_kind,
                "{how}: the gate stays open"
            );
            assert!(
                world.grid.flags(gate) & sf_game::map::cell_flags::BLOCKED == 0,
                "{how}: the open gate blocks nothing"
            );
            assert!(
                !world.rts.records.contains_key(&hut),
                "{how}: the hut stays burnt"
            );
            assert_eq!(world.rts.records.len(), standing, "{how}: the rest stands");
        };

        // (a) leave by the portal and return, twice over.
        travel(&mut shell, 63, sf_game::Cell::new(470, 338));
        let replayed = run_counting_cutscenes(&mut shell, 150, 10);
        assert_eq!(replayed, 0, "(a) the opening scene does not play again");
        check_greyfell(&shell, "(a) Greyfell");
        travel(&mut shell, 1, sf_game::Cell::new(114, 23));
        run_counting_cutscenes(&mut shell, 30, 10);
        check_liannon(&shell, "(a) Liannon");

        // (b) save on Liannon (its file holds Greyfell's dump), load it, return to Greyfell.
        for _ in 0..100 {
            if !shell.game.as_ref().is_some_and(|g| g.in_cutscene()) {
                break;
            }
            run_counting_cutscenes(&mut shell, 10, 10);
        }
        shell.quicksave().expect("the quicksave is written");
        shell.quickload().expect("the quicksave loads");
        run_counting_cutscenes(&mut shell, 30, 10);
        check_liannon(&shell, "(b) the loaded save");
        travel(&mut shell, 63, sf_game::Cell::new(470, 338));
        let replayed = run_counting_cutscenes(&mut shell, 150, 10);
        assert_eq!(replayed, 0, "(b) the opening scene does not play again");
        check_greyfell(&shell, "(b) Greyfell after a load on Liannon");
        travel(&mut shell, 1, sf_game::Cell::new(114, 23));
        run_counting_cutscenes(&mut shell, 30, 10);
        check_liannon(&shell, "(b) Liannon again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// O5-4: a save of the ORIGINAL game holds every map the player left as its own engine file;
    /// loaded on Liannon and travelling back to Greyfell, the map is the one the original saved
    /// (its dead enemies stay dead, its played opening scene does not play again), not the map's
    /// start. Red before SAVE-01-T53: the shell's dumps were only the OpenForce trailer's, so a
    /// retail save's Greyfell came back as a first visit (148 hostile figures, the opening again).
    #[test]
    fn a_retail_saves_other_maps_come_back_as_the_original_saved_them() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(base) = std::env::var_os("CARGO_TARGET_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            return;
        };
        let name = "udo~001_liannon.sav";
        let source = base
            .parent()
            .map(|p| p.join("revisit9-final").join("saves").join(name))
            .filter(|p| p.is_file());
        let Some(source) = source else {
            eprintln!("skipped: no retail save copy for O5-4");
            return;
        };
        let save = scratch("o54").join(name);
        std::fs::copy(&source, &save).expect("the retail save copies under target");
        let mut shell = load_shell(&install, save, "o54");
        wait_in_game(&mut shell);
        run_counting_cutscenes(&mut shell, 30, 10);
        let greyfell = shell
            .boot
            .as_ref()
            .and_then(|b| b.catalogs.campaign.map_file(63))
            .map(sf_gamesave::platform::map_stem)
            .expect("platform 63 names a map file");
        assert!(
            shell
                .dumps
                .keys()
                .any(|k| k.eq_ignore_ascii_case(&greyfell)),
            "the retail save's Greyfell is a visited map of the shell ({:?})",
            shell.dumps.keys().collect::<Vec<_>>()
        );
        // The figures the avatar's own relation calls enemies (the engine's test, 0x006FE7B9),
        // and every figure that is not the player's.
        let counts = |shell: &Shell| -> (usize, usize) {
            let game = shell.game.as_ref().expect("a game");
            let world = game.world_ref();
            let hero = world.figure(game.hero()).expect("the avatar");
            let (mut all, mut enemies) = (0, 0);
            for (_, f) in world
                .figures()
                .filter(|(_, f)| !f.is_free() && f.owner != 1)
            {
                all += 1;
                enemies += usize::from(world.enemies(hero, f));
            }
            (all, enemies)
        };
        // The metric can say "hostile": Greyfell's goblin (777, 779, 655) and cave-orc (1161)
        // units are enemies of the avatar by the engine's relation, the patrol (476, 481, 482)
        // and the deer (353-355) are not.
        {
            let game = shell.game.as_ref().expect("a game");
            let world = game.world_ref();
            let hero = world.figure(game.hero()).expect("the avatar");
            let enemy = |unit: u16| {
                world
                    .units
                    .as_ref()
                    .and_then(|u| u.build_figure(unit, sf_game::Cell::new(1, 1), 0, 0))
                    .map(|f| world.enemies(hero, &f))
                    .unwrap_or_else(|| panic!("unit {unit} builds"))
            };
            for unit in [777, 779, 655, 1161] {
                assert!(enemy(unit), "unit {unit} is hostile to the avatar");
            }
            for unit in [476, 481, 482, 353, 354, 355] {
                assert!(!enemy(unit), "unit {unit} is not hostile to the avatar");
            }
        }
        travel(&mut shell, 63, sf_game::Cell::new(470, 338));
        // On arrival, before the first pump: the dump's figures and nothing else.
        let (all_arrival, enemies_arrival) = counts(&shell);
        let before: std::collections::BTreeSet<u16> = world_of(&shell)
            .figures()
            .filter(|(_, f)| !f.is_free())
            .map(|(h, _)| h)
            .collect();
        let arrival_tick = world_tick(&shell);
        // The first pumps: the platform's init actions run again, as the engine's do on every
        // arrival (SAVE-01-R1, SCRIPT-01-T5; the original's own trace GDS-L shows the InitSpawn
        // machine firing 22 ticks after each of its arrivals on Greyfell). 300 ticks and more.
        let mut replayed = 0;
        for _ in 0..200 {
            replayed += run_counting_cutscenes(&mut shell, 5, 10);
            if world_tick(&shell) >= arrival_tick + 300 {
                break;
            }
        }
        assert!(world_tick(&shell) >= arrival_tick + 300, "300 ticks ran");
        let (all_after, enemies_after) = counts(&shell);
        // What came in: (unit, race, owner, hostile to the avatar) -> how many.
        let new: std::collections::BTreeMap<(u16, u8, u8, bool), usize> = {
            let game = shell.game.as_ref().expect("a game");
            let world = game.world_ref();
            let hero = world.figure(game.hero()).expect("the avatar");
            let mut m = std::collections::BTreeMap::new();
            for (h, f) in world
                .figures()
                .filter(|(h, f)| !f.is_free() && !before.contains(h))
            {
                let _ = h;
                *m.entry((f.unit_id, f.race, f.owner as u8, world.enemies(hero, f)))
                    .or_default() += 1;
            }
            m
        };
        eprintln!(
            "O5-4 Greyfell: on arrival {all_arrival} non-player figures, {enemies_arrival} hostile; \
             after 300 ticks {all_after}, {enemies_after} hostile; new (unit, race, owner, hostile): {new:?}"
        );
        assert_eq!(replayed, 0, "the opening scene does not play again");
        // The map's start has 148 non-player figures; the original's save of the played map has
        // 72 (SAVE-01-T53, `retail_dumps_o54`).
        assert_eq!(all_arrival, 72, "on arrival the figures are the dump's own");
        // What the init actions add is the patrol groups and the deer, none hostile: the enemies
        // the player killed stay dead.
        assert!(
            new.keys().all(|k| !k.3),
            "no figure the first pumps add is hostile to the avatar: {new:?}"
        );
        assert_eq!(
            enemies_after, enemies_arrival,
            "the hostile figures after the first pumps are the dump's"
        );
    }
    /// The three names the HUD and the save use (the shell's, the HUD's, the world's player name).
    fn names(shell: &Shell) -> (String, String, String) {
        let world = shell
            .game
            .as_ref()
            .expect("a game")
            .world_ref()
            .player_name()
            .to_string();
        let ui = shell
            .game
            .as_ref()
            .and_then(|g| g.ui())
            .map(|u| u.hero_name().to_string())
            .unwrap_or_default();
        (shell.hero_name.clone(), ui, world)
    }

    /// T7b and T9 on the tutorial save: the quest book is the save's after the UI's first sync
    /// (T7b is not a defect), and the avatar's name is the save's hero block's before and after a
    /// second in-game load (T9: the tutorial map's template name must not take over).
    #[test]
    fn a_load_keeps_the_quest_book_and_the_avatars_name() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(save) = playtest_save("tut2", "pt-tut-1/save/OpenForce~tutorial.sav") else {
            return;
        };
        let catalogs = crate::play::Catalogs::load(Some(&install)).expect("catalogs");
        let roots = vec![install.clone()];
        let saved = crate::saves::load_save(&save, &catalogs, &roots).expect("the save loads");
        let chunks = saved.session.script_chunks().expect("the script chunks");
        let book_rows = chunks.quests.rows.len();
        // T7b's own case: the tutorial save of the playtest that reported an empty book holds 5.
        assert_eq!(
            book_rows, 5,
            "the save's quest book holds the playtest's 5 rows"
        );
        let mut shell = load_shell(&install, save, "tut2");
        wait_in_game(&mut shell);
        let tick = world_tick(&shell);
        let rows = shell
            .game
            .as_ref()
            .and_then(|g| g.script())
            .map(|api| api.quest_rows().len())
            .unwrap_or(0);
        assert_eq!(rows, book_rows, "the script's book holds the save's rows");
        sf_render::set_frame_tick_budget(1);
        frame(&mut shell);
        sf_render::set_frame_tick_budget(0);
        let ui_book = probe(&shell, "quests.book").as_array().map_or(0, Vec::len);
        assert_eq!(
            ui_book, book_rows,
            "the UI's book shows them after its first sync"
        );
        let at_load = names(&shell);
        // T9 / U14: the game was created as "OpenForce" on the tutorial's map; the map's own
        // template is "Tahira", and a load must not take that name over (SAVE-01-T17).
        assert_eq!(
            at_load,
            (
                "OpenForce".to_string(),
                "OpenForce".to_string(),
                "OpenForce".to_string()
            ),
            "the avatar keeps the save's hero-block name (tick {tick})"
        );
        // The recorded second session: the same save again, in game.
        shell
            .load_named_save("OpenForce~tutorial")
            .expect("the in-game load of the same save");
        for _ in 0..600 {
            frame(&mut shell);
            if shell.phase == Phase::InGame {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let again = names(&shell);
        assert_eq!(again, at_load, "a load does not rename the avatar");
    }

    /// A copy of one of the owner's retail saves, under `target\load2\saves` (never in the repo).
    fn retail_save(tag: &str, name: &str) -> Option<PathBuf> {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)?;
        let source = base.parent()?.join("load2").join("saves").join(name);
        if !source.is_file() {
            eprintln!("skipped: no retail save at {}", source.display());
            return None;
        }
        let copy = scratch(tag).join(name);
        std::fs::copy(&source, &copy).expect("the retail save copies under target");
        Some(copy)
    }

    /// O2-11: a save of the original keeps a scripted gate's script id in its row's data packet
    /// (the gate's row was renumbered by the script's own `ChangeObject`). Loaded through the
    /// app, every gate keeps its script, and so its door leaf: a closed gate without one was drawn
    /// open (the owner's "stone gates open again").
    #[test]
    fn a_retail_saves_scripted_gates_keep_their_script_and_their_door_leaf() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        // (save, gates: cell, kind, script id)
        type Gate = ((u16, u16), u16, u32);
        let cases: [(&str, &[Gate]); 2] = [
            (
                "udo~001_liannon.sav",
                &[
                    ((160, 156), 2142, 3164),
                    ((227, 61), 2013, 3766),
                    ((66, 203), 2024, 3132),
                ],
            ),
            (
                "udo~002_eloni.sav",
                &[((215, 170), 2142, 3163), ((278, 166), 2163, 3162)],
            ),
        ];
        for (name, gates) in cases {
            let Some(save) = retail_save("o211-gates", name) else {
                return;
            };
            let mut shell = load_shell(&install, save, "o211-gates");
            wait_in_game(&mut shell);
            run_counting_cutscenes(&mut shell, 30, 10);
            let game = shell.game.as_ref().unwrap();
            let world = game.world_ref();
            let leaves = game.script().map(|s| s.cutscene().object_effects.clone());
            for ((x, y), kind, script) in gates {
                let o = world
                    .map_objects
                    .at(sf_game::Cell::new(*x, *y))
                    .unwrap_or_else(|| panic!("{name}: no object at {x},{y}"));
                assert_eq!(o.kind, *kind, "{name}: the gate's kind at {x},{y}");
                assert_eq!(
                    o.script_id, *script,
                    "{name}: the gate at {x},{y} keeps its script"
                );
                let has_leaf = leaves
                    .as_ref()
                    .and_then(|l| l.get(script))
                    .is_some_and(|l| !l.is_empty());
                assert!(has_leaf, "{name}: the gate {script} has its door leaf");
            }
        }
    }

    /// The gate types of `script/GdsGlobalEventSystem.lua` (`Name = { Open = n, Closed = m, ...
    /// OpenFx = "...", CloseFx = "..." }`): kind -> (the leaf effect of that state, its type).
    fn gate_leaf_by_kind(corpus: &Path) -> std::collections::BTreeMap<u16, (String, String)> {
        let path = corpus
            .parent()
            .expect("the corpus has a parent")
            .join("lua_sources")
            .join("script")
            .join("GdsGlobalEventSystem.lua");
        let text =
            String::from_utf8_lossy(&std::fs::read(path).expect("the base script")).into_owned();
        let num = |line: &str, key: &str| -> Option<u16> {
            let i = line.find(&format!("{key} = "))? + key.len() + 3;
            line[i..]
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        };
        let name = |line: &str, key: &str| -> Option<String> {
            let i = line.find(&format!("{key} = \""))? + key.len() + 4;
            Some(line[i..].split('"').next()?.to_string())
        };
        let mut out = std::collections::BTreeMap::new();
        for line in text.lines() {
            let (Some(open), Some(closed), Some(open_fx), Some(close_fx)) = (
                num(line, "Open"),
                num(line, "Closed"),
                name(line, "OpenFx"),
                name(line, "CloseFx"),
            ) else {
                continue;
            };
            let ty = line.split('=').next().unwrap_or("").trim().to_string();
            out.insert(open, (open_fx, ty.clone()));
            out.insert(closed, (close_fx, ty));
        }
        out
    }

    /// The draw-state query of a scripted gate: every scripted gate object of the world must
    /// carry exactly one live leaf effect, the one its present type names (`CloseFx` for the closed
    /// kind, `OpenFx` for the open one). Returns how many gates were checked; faults go to `bad`.
    fn check_gate_leaves(
        shell: &Shell,
        kinds: &std::collections::BTreeMap<u16, (String, String)>,
        label: &str,
        bad: &mut Vec<String>,
    ) -> usize {
        let game = shell.game.as_ref().expect("a game");
        let world = game.world_ref();
        let leaves = game.script().map(|s| s.cutscene().object_effects.clone());
        let mut checked = 0;
        for o in world.map_objects.iter() {
            let Some((want, ty)) = kinds.get(&o.kind) else {
                continue;
            };
            if o.script_id == 0 {
                continue;
            }
            checked += 1;
            let live: Vec<String> = leaves
                .as_ref()
                .and_then(|l| l.get(&o.script_id))
                .map(|l| {
                    l.iter()
                        .filter(|e| e.stopped.is_none())
                        .map(|e| e.name.clone())
                        .collect()
                })
                .unwrap_or_default();
            if live != [want.clone()] {
                bad.push(format!(
                    "{label}: {ty} kind {} script {} at ({},{}): leaves {live:?}, want [{want}]",
                    o.kind, o.script_id, o.cell.x, o.cell.y
                ));
            }
        }
        checked
    }

    /// O2-11 (the recurring "gate drawn open but still locked"): every campaign map that holds a
    /// scripted gate, loaded through the app, fresh and then after a quicksave and a load of
    /// that save: each scripted gate carries exactly the one live door leaf its present type names
    /// (the draw-state query the scene reads: the closed kind draws `CloseFx`, the open kind
    /// `OpenFx`). The stone gate's mesh is the pylons only, so the leaf IS the picture.
    #[test]
    #[ignore = "heavy: loads every campaign map with a scripted gate twice, minutes"]
    fn every_scripted_gate_of_every_campaign_map_draws_its_state_fresh_and_after_a_load() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(corpus) = corpus() else {
            return;
        };
        let kinds = gate_leaf_by_kind(&corpus);
        assert!(kinds.len() >= 20, "{} gate kinds", kinds.len());
        let mut maps: Vec<PathBuf> = std::fs::read_dir(corpus.join("map").join("campaign"))
            .expect("the campaign maps")
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "map"))
            .collect();
        maps.sort();
        let (mut maps_loaded, mut fresh, mut reloaded) = (0usize, 0usize, 0usize);
        let mut bad = Vec::new();
        for map in &maps {
            let doc = sf_map::MapDocument::load(map).expect("the map parses");
            if !doc.views.world_objects.iter().any(|o| {
                kinds.contains_key(&o.object_type) && o.v17.is_some_and(|v| v & 0xFFFF != 0)
            }) {
                continue;
            }
            let stem = map.file_stem().unwrap().to_string_lossy().into_owned();
            let tag = format!("gates-{stem}");
            let mut shell = crate::shell::tests::bare_shell(Some(scratch(&tag)));
            shell.game_type = GameType::OrderOfDawn;
            shell.options.install = install.clone();
            shell.options.corpus = Some(corpus.clone());
            shell.options.no_scripts = false;
            shell.options.map = Some(map.clone());
            shell.avatar = Some(crate::shell::tests::created_hero(
                "Gareth",
                2,
                sf_game::avatar::Archetype::HeavyFighter,
            ));
            shell.boot = Some(boot(&install));
            shell.start_loading();
            shell.load_game().expect("the map builds");
            run_counting_cutscenes(&mut shell, 60, 10);
            maps_loaded += 1;
            fresh += check_gate_leaves(&shell, &kinds, &format!("{stem} fresh"), &mut bad);
            // Saving is refused during a cutscene: play the opening out first.
            for _ in 0..400 {
                if !shell.game.as_ref().is_some_and(|g| g.in_cutscene()) {
                    break;
                }
                run_counting_cutscenes(&mut shell, 10, 10);
            }
            let save = shell.quicksave().expect("the quicksave writes");
            let mut again = load_shell(&install, save, &tag);
            wait_in_game(&mut again);
            run_counting_cutscenes(&mut again, 60, 10);
            reloaded += check_gate_leaves(&again, &kinds, &format!("{stem} reloaded"), &mut bad);
        }
        eprintln!("gates: {maps_loaded} maps, {fresh} fresh, {reloaded} after a load");
        assert!(
            maps_loaded >= 8,
            "only {maps_loaded} maps hold scripted gates"
        );
        assert!(fresh > 20, "only {fresh} gates checked");
        assert_eq!(fresh, reloaded, "a load keeps every gate");
        assert!(
            bad.is_empty(),
            "{} gates wrong:\n{}",
            bad.len(),
            bad.join("\n")
        );
    }

    /// A campaign map started fresh through the app (the hero created, scripts on).
    fn start_campaign(install: &Path, corpus: &Path, stem: &str, tag: &str) -> Shell {
        let mut shell = crate::shell::tests::bare_shell(Some(scratch(tag)));
        shell.game_type = GameType::OrderOfDawn;
        shell.options.install = install.to_path_buf();
        shell.options.corpus = Some(corpus.to_path_buf());
        shell.options.no_scripts = false;
        shell.options.map = Some(
            corpus
                .join("map")
                .join("campaign")
                .join(format!("{stem}.map")),
        );
        shell.avatar = Some(crate::shell::tests::created_hero(
            "Gareth",
            2,
            sf_game::avatar::Archetype::HeavyFighter,
        ));
        shell.boot = Some(boot(install));
        shell.start_loading();
        shell.load_game().expect("the map builds");
        shell
    }

    /// O2-1 round 2: one orc of every orc unit type present on Leafshade, brought below half
    /// life, walking by order and fleeing, through the app's own frame loop (`Game::frame`, five
    /// frames a tick, real job rows). Per frame the clip kind playing, the clip it resolves to and
    /// its length, the clip's time, the drawn position and the sim cell are logged (`--nocapture`);
    /// the drawn path must glide (no jump, no step backward) and the limp must be the library's
    /// own walk clip, restarting at most with its loop.
    #[test]
    #[ignore = "heavy: Leafshade through the app, minutes"]
    fn hurt_orcs_of_every_type_on_leafshade_limp_on_their_walk_through_the_app() {
        use sf_render::figure_anim::ClipKind;
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(corpus) = corpus() else {
            return;
        };
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
        let art = sf_render::Art::open(&install, &db).unwrap();
        let mut shell = start_campaign(&install, &corpus, "003_leafshade", "orcs-leafshade");
        run_counting_cutscenes(&mut shell, 60, 10);
        let game = shell.game.as_deref_mut().unwrap();
        // The fog hides no one: a hidden figure is not drawn at all.
        game.world_for_script().visibility.disable();
        // One figure per unit type whose library registers no retreat movie (the orcs, the skeleton,
        // the wraith, ...): its limp is its own walk clip.
        let mut chosen: std::collections::BTreeMap<u16, (u16, String)> = Default::default();
        for (slot, f) in game.world_ref().figures() {
            if f.is_free() || chosen.contains_key(&f.unit_id) {
                continue;
            }
            if let Some(recipe) = art.recipe(f.unit_id) {
                if !recipe.animset.is_empty()
                    && !sf_render::figure_anim::registers_retreat(&recipe.animset)
                    && art
                        .clip(&[recipe.animset.as_str()], ClipKind::Walk)
                        .is_some()
                {
                    chosen.insert(f.unit_id, (slot, recipe.animset));
                }
            }
        }
        eprintln!(
            "unit types without a retreat movie on Leafshade: {:?}",
            chosen
        );
        assert!(chosen.len() > 10, "{} unit types", chosen.len());
        let mut faults = Vec::new();
        for (unit, (slot, animset)) in &chosen {
            let walk_len = art
                .clip(&[animset.as_str()], ClipKind::Walk)
                .map_or(0.0, |a| a.duration);
            let old_name = format!("animation/{animset}_retreat.bob");
            let old_len = art
                .read(&old_name)
                .and_then(|b| sf_assets::BobDocument::parse(&b).ok())
                .map_or(0.0, |d| sf_render::Animation::from_bob(&d).duration);
            eprintln!(
                "== unit {unit} slot {slot} {animset}: its walk clip {walk_len:.3}s; the pick before the fix played {old_name} ({old_len:.3}s)"
            );
            for (phase, flee) in [("ordered walk", false), ("flee", true)] {
                {
                    let w = game.world_for_script();
                    let Some(f) = w.figure_mut(*slot) else {
                        continue;
                    };
                    let life = f.stats.get_mut(sf_game::AttributeId::Life);
                    life.used = life.base.saturating_sub(1);
                    if flee {
                        f.flags |= sf_game::figure::figure_flags::RETREATING;
                    }
                }
                // The avatar stands by it, the view on both: the orc is drawn.
                {
                    let hero = game.hero();
                    let at = game.world_ref().figure(*slot).unwrap().cell;
                    let w = game.world_for_script();
                    let spot = w.stand_near(hero, at);
                    if let Some(h) = w.figure_mut(hero) {
                        h.cell = spot;
                        h.destination = spot;
                    }
                }
                game.refresh_view();
                for _ in 0..10 {
                    game.step_once();
                    game.frame_at(0, 5);
                }
                let start = game.world_ref().figure(*slot).unwrap().cell;
                let mut moved = false;
                for (dx, dy) in [
                    (14i32, 0i32),
                    (-14, 0),
                    (0, 14),
                    (0, -14),
                    (10, 10),
                    (-10, -10),
                ] {
                    let to = sf_game::Cell::new(
                        (i32::from(start.x) + dx).clamp(2, 500) as u16,
                        (i32::from(start.y) + dy).clamp(2, 500) as u16,
                    );
                    game.world_for_script().order_walk(*slot, to, false);
                    for _ in 0..4 {
                        game.step_once();
                    }
                    if game.world_ref().figure(*slot).unwrap().cell != start {
                        moved = true;
                        break;
                    }
                }
                if !moved {
                    eprintln!("  {phase}: the orc would not walk (blocked in): skipped");
                    continue;
                }
                let mut last: Option<[f32; 2]> = None;
                let (mut worst, mut resets) = (0.0f32, 0u32);
                let mut prev_time: Option<(ClipKind, f32)> = None;
                let mut kinds = std::collections::BTreeSet::new();
                for tick in 0..80u32 {
                    game.step_once();
                    for sub in 0..5u32 {
                        game.frame_at(sub, 5);
                        let pos = game.motion_of(*slot).map(|m| m.position());
                        let cell = game.world_ref().figure(*slot).unwrap().cell;
                        // The pose pass's pick for this figure's job row (walking_clip, what
                        // pose_updates asks for), resolved by the library like the model does;
                        // the window's own pose when the figure is posed.
                        let probe = game.pose_probe(*slot).or_else(|| {
                            let fig = game.world_ref().figure(*slot)?;
                            let kind = sf_render::figure_anim::walking_clip(fig, false)?;
                            let anim = art.clip(&[animset.as_str()], kind)?;
                            Some((kind, 0.0, kind, anim.duration))
                        });
                        if let (Some(a), Some(b)) = (last, pos) {
                            let step = (b[0] - a[0]).hypot(b[1] - a[1]);
                            worst = worst.max(step);
                            if step > 0.1 {
                                eprintln!(
                                    "    jump t{tick:02}.{sub}: {step:.3} cells {a:?} -> {b:?}, sim cell ({},{})",
                                    cell.x, cell.y
                                );
                            }
                        }
                        if let Some((kind, t, resolved, len)) = probe {
                            kinds.insert(format!("{kind:?}->{resolved:?} {len:.3}s"));
                            if let Some((pk, pt)) = prev_time {
                                if pk == kind && t + 0.5 < pt && pt < len - 0.5 {
                                    resets += 1;
                                }
                            }
                            prev_time = Some((kind, t));
                            if tick % 10 == 0 && sub == 0 {
                                eprintln!(
                                    "  {phase} t{tick:02}: cell ({},{}) drawn {:?} clip {kind:?} -> {resolved:?} len {len:.3}s at {t:.2}s",
                                    cell.x, cell.y, pos
                                );
                            }
                        }
                        last = pos;
                    }
                }
                eprintln!(
                    "  {phase}: worst drawn step per frame {worst:.4} cells, clip restarts {resets}, clips {kinds:?}"
                );
                // A swap with a neighbour sways a figure by a third of a cell (FIG-JOB-T7); the flee
                // hops of other races are listed above (`jump`), not asserted.
                if !flee && worst > 0.4 {
                    faults.push(format!("unit {unit} {phase}: a frame moved {worst} cells"));
                }
                let retreat = format!("{:?}", ClipKind::Retreat);
                let limps = |k: &&String| k.starts_with(&retreat);
                let on_walk = |k: &String| k.contains(&format!("{walk_len:.3}s"));
                if kinds.iter().filter(limps).any(|k| !on_walk(k))
                    || (!flee && !kinds.iter().any(|k| k.starts_with(&retreat)))
                {
                    faults.push(format!(
                        "unit {unit} {phase}: no Retreat clip of its walk's length {walk_len:.3}s among {kinds:?}"
                    ));
                }
                if resets > 3 {
                    faults.push(format!(
                        "unit {unit} {phase}: the clip restarted {resets} times"
                    ));
                }
            }
        }
        assert!(
            faults.is_empty(),
            "{} faults:\n{}",
            faults.len(),
            faults.join("\n")
        );
    }

    /// O2-1 round 3, the probe: a Leafshade goblin below 15 % life with its enemy (the avatar)
    /// four cells away takes the AI's retreat (`World::retreat_check`, job GOTO in walking mode 1)
    /// and flees; per frame the sim's job, step countdown and length, the cell and the drawn
    /// position are logged (`--nocapture`).
    #[test]
    #[ignore = "heavy: Leafshade through the app"]
    fn probe_a_fleeing_goblin_on_leafshade() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(corpus) = corpus() else {
            return;
        };
        let mut shell = start_campaign(&install, &corpus, "003_leafshade", "flee-probe");
        run_counting_cutscenes(&mut shell, 60, 10);
        let game = shell.game.as_deref_mut().unwrap();
        game.world_for_script().visibility.disable();
        let hero = game.hero();
        let found = game
            .world_ref()
            .figures()
            .find(|(_, f)| !f.is_free() && f.unit_id == 267)
            .map(|(s, f)| (s, f.cell));
        let Some((slot, at)) = found else {
            panic!("no goblin 267");
        };
        {
            let w = game.world_for_script();
            let spot = w.stand_near(hero, sf_game::Cell::new(at.x + 4, at.y));
            if let Some(h) = w.figure_mut(hero) {
                h.cell = spot;
                h.destination = spot;
            }
            if let Some(f) = w.figure_mut(slot) {
                let life = f.stats.get_mut(sf_game::AttributeId::Life);
                life.used = life.base.saturating_sub(life.base / 20);
                f.flags |= sf_game::figure::figure_flags::AGGROED;
                f.hate[0] = sf_game::figure::HateEntry {
                    figure: hero,
                    aggro: sf_game::rules::Rules::default().provoked_aggro,
                    hate: 50,
                };
            }
        }
        game.refresh_view();
        let mut last: Option<[f32; 2]> = None;
        for tick in 0..500u32 {
            if tick % 10 == 1
                && game.world_ref().figure(slot).unwrap().job.id != sf_game::JobId::GOTO
            {
                let flagged = game.world_for_script().retreat_check(slot);
                eprintln!("t{tick}: retreat_check -> {flagged}");
            }
            game.step_once();
            for sub in 0..5u32 {
                game.frame_at(sub, 5);
                let pos = game.motion_of(slot).map(|m| m.position());
                let f = game.world_ref().figure(slot).unwrap();
                let step = match (last, pos) {
                    (Some(a), Some(b)) => (b[0] - a[0]).hypot(b[1] - a[1]),
                    _ => 0.0,
                };
                if tick < 40 || step > 0.1 {
                    eprintln!(
                        "t{tick:03}.{sub} job {:?} mode {} cd {} len {} dir {:?} flags {:#x} cell ({},{}) drawn {pos:?} step {step:.3}",
                        f.job.id, f.job.walking_mode, f.countdown, f.anim_length, f.direction, f.flags, f.cell.x, f.cell.y
                    );
                }
                last = pos;
            }
        }
    }

    /// O2-1 round 3: one figure of EVERY unit type on Leafshade through `Game::frame` (five frames
    /// a tick, the avatar by it, the fog off), in three states - a healthy ordered walk, an ordered
    /// walk at 1 life, and the AI's real retreat (below 15 % life, AGGROED with the avatar four
    /// cells off; the battle hook decides the retreat inside the figure's own pass - job GOTO in
    /// walking mode 1, flags RETREATING and GOT_AGGRO, the job row's own step time; a decision
    /// made between passes would cut a step the engine never cuts, FIG-JOB-T12). The drawn
    /// position must glide: no
    /// frame moves more than 0.4 cells (a swap's sway is a third of a cell). Units whose frame
    /// step exceeds 0.1 cells are listed.
    #[test]
    #[ignore = "heavy: every unit type of Leafshade through the app, minutes"]
    fn every_unit_type_on_leafshade_walks_limps_and_flees_without_a_jump() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(corpus) = corpus() else {
            return;
        };
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
        let art = sf_render::Art::open(&install, &db).unwrap();
        let mut shell = start_campaign(&install, &corpus, "003_leafshade", "flee-all");
        run_counting_cutscenes(&mut shell, 60, 10);
        let game = shell.game.as_deref_mut().unwrap();
        game.world_for_script().visibility.disable();
        let hero = game.hero();
        let mut chosen: std::collections::BTreeMap<u16, u16> = Default::default();
        for (slot, f) in game.world_ref().figures() {
            if f.is_free() || slot == hero || chosen.contains_key(&f.unit_id) {
                continue;
            }
            if let Some(recipe) = art.recipe(f.unit_id) {
                if !recipe.animset.is_empty() {
                    chosen.insert(f.unit_id, slot);
                }
            }
        }
        let (mut runs, mut hops, mut listed) = (0usize, 0usize, 0usize);
        let mut faults = Vec::new();
        let only: Option<u16> = std::env::var("ONLY_UNIT").ok().and_then(|v| v.parse().ok());
        for (unit, slot) in &chosen {
            if only.is_some_and(|o| o != *unit) {
                continue;
            }
            for state in 0..3u8 {
                // The avatar stands by the figure; the view follows.
                {
                    let at = game.world_ref().figure(*slot).unwrap().cell;
                    let w = game.world_for_script();
                    let spot = w.stand_near(hero, sf_game::Cell::new(at.x.saturating_add(4), at.y));
                    if let Some(h) = w.figure_mut(hero) {
                        h.cell = spot;
                        h.destination = spot;
                    }
                    let Some(f) = w.figure_mut(*slot) else {
                        continue;
                    };
                    let life = f.stats.get_mut(sf_game::AttributeId::Life);
                    life.used = if state == 0 {
                        0
                    } else if state == 1 {
                        life.base.saturating_sub(1)
                    } else {
                        life.base.saturating_sub(life.base / 20)
                    };
                    if state == 2 {
                        f.flags |= sf_game::figure::figure_flags::AGGROED;
                        f.hate[0] = sf_game::figure::HateEntry {
                            figure: hero,
                            aggro: sf_game::rules::Rules::default().provoked_aggro,
                            hate: 50,
                        };
                    }
                }
                game.refresh_view();
                for _ in 0..6 {
                    game.step_once();
                    game.frame_at(0, 5);
                }
                let start = game.world_ref().figure(*slot).unwrap().cell;
                if state < 2 {
                    let mut moved = false;
                    for (dx, dy) in [(14i32, 0i32), (-14, 0), (0, 14), (0, -14)] {
                        let to = sf_game::Cell::new(
                            (i32::from(start.x) + dx).clamp(2, 500) as u16,
                            (i32::from(start.y) + dy).clamp(2, 500) as u16,
                        );
                        game.world_for_script().order_walk(*slot, to, false);
                        for _ in 0..4 {
                            game.step_once();
                        }
                        if game.world_ref().figure(*slot).unwrap().cell != start {
                            moved = true;
                            break;
                        }
                    }
                    if !moved {
                        continue;
                    }
                }
                let mut last: Option<[f32; 2]> = None;
                let mut worst = 0.0f32;
                let mut prev_desc = String::new();
                let mut prev_near = String::new();
                let ticks = if state == 2 { 150u32 } else { 70 };
                let mut was_walking = false;
                for tick in 0..ticks {
                    // The retreat is the battle hook's own decision inside the figure's pass (a
                    // decision between passes would cut a step in progress, which the engine
                    // never does): the figure is hurt, AGGROED and the avatar stands near.
                    let was_retreating = game
                        .world_ref()
                        .figure(*slot)
                        .unwrap()
                        .has_flag(sf_game::figure::figure_flags::RETREATING);
                    game.step_once();
                    if !was_retreating
                        && game
                            .world_ref()
                            .figure(*slot)
                            .unwrap()
                            .has_flag(sf_game::figure::figure_flags::RETREATING)
                    {
                        hops += 1;
                    }
                    let walking =
                        game.world_ref().figure(*slot).unwrap().job.id == sf_game::JobId::GOTO;
                    was_walking = walking || was_walking;
                    for sub in 0..5u32 {
                        game.frame_at(sub, 5);
                        let pos = game.motion_of(*slot).map(|m| m.position());
                        let fig = game.world_ref().figure(*slot).unwrap();
                        let desc = format!(
                            "state {state} t{tick}.{sub} job {:?} mode {} cd {} len {} dir {:?} flags {:#x} cell ({},{}) drawn {pos:?}",
                            fig.job.id, fig.job.walking_mode, fig.countdown, fig.anim_length, fig.direction, fig.flags, fig.cell.x, fig.cell.y
                        );
                        if let (Some(a), Some(b)) = (last, pos) {
                            let step = (b[0] - a[0]).hypot(b[1] - a[1]);
                            worst = worst.max(step);
                            if only.is_some() && step > 0.4 {
                                eprintln!("JUMP {step:.3}: before: {prev_desc}");
                                eprintln!("JUMP {step:.3}: after:  {desc}");
                            }
                        }
                        let near = if only.is_some() {
                            let me = fig.cell;
                            game.world_ref()
                                .figures()
                                .filter(|(s, g)| {
                                    *s != *slot
                                        && !g.is_free()
                                        && (i32::from(g.cell.x) - i32::from(me.x)).abs() <= 3
                                        && (i32::from(g.cell.y) - i32::from(me.y)).abs() <= 3
                                })
                                .map(|(s, g)| {
                                    format!(
                                        "[{s} u{} job {:?} cell ({},{}) fl {:#x}]",
                                        g.unit_id, g.job.id, g.cell.x, g.cell.y, g.flags
                                    )
                                })
                                .collect::<String>()
                        } else {
                            String::new()
                        };
                        if only.is_some() && last.is_some() {
                            if let (Some(a), Some(b)) = (last, pos) {
                                if (b[0] - a[0]).hypot(b[1] - a[1]) > 0.4 {
                                    eprintln!("JUMP near before: {prev_near}");
                                    eprintln!("JUMP near after:  {near}");
                                }
                            }
                        }
                        prev_near = near;
                        prev_desc = desc;
                        last = pos;
                    }
                }
                runs += 1;
                let name = ["healthy walk", "hurt walk", "retreat"]
                    .get(usize::from(state))
                    .copied()
                    .unwrap_or("?");
                if worst > 0.1 {
                    listed += 1;
                    eprintln!("unit {unit}: {name}: worst drawn step per frame {worst:.3} cells");
                }
                if worst > 0.4 {
                    faults.push(format!(
                        "unit {unit} {name}: a frame moved {worst:.3} cells"
                    ));
                }
                let _ = was_walking;
            }
        }
        eprintln!(
            "unit types {}, runs {runs}, real retreat decisions {hops}, runs above 0.1 cells: {listed}",
            chosen.len()
        );
        assert!(runs > 60, "{runs} runs");
        assert!(hops > 0, "no figure took the retreat");
        assert!(
            faults.is_empty(),
            "{} faults:\n{}",
            faults.len(),
            faults.join("\n")
        );
    }

    /// The avatar walks by orders toward `target` for at most `ticks` ticks (frames of ten ticks
    /// through the app's own loop); the distance it ends at is returned.
    fn walk_avatar_toward(shell: &mut Shell, target: sf_game::Cell, ticks: u64) -> u32 {
        let start = world_tick(shell);
        let hero = shell.game.as_ref().unwrap().hero();
        loop {
            let (here, dead) = {
                let w = shell.game.as_ref().unwrap().world_ref();
                let f = w.figure(hero).unwrap();
                (f.cell, f.has_flag(sf_game::figure::figure_flags::DEAD))
            };
            let dist =
                i32::from(here.x.abs_diff(target.x)).max(i32::from(here.y.abs_diff(target.y)));
            if dead || dist <= 6 || world_tick(shell) - start >= ticks {
                return dist as u32;
            }
            let idle = shell
                .game
                .as_ref()
                .unwrap()
                .world_ref()
                .figure(hero)
                .unwrap()
                .job
                .id
                != sf_game::JobId::GOTO;
            if idle {
                // The gate's own cell is blocked: the walk aims at the standing place beside it.
                let g = shell.game.as_deref_mut().unwrap();
                let w = g.world_for_script();
                let spot = w.stand_near(hero, target);
                w.order_walk(hero, spot, true);
            }
            // The way crosses monsters: the walk is about the gate, so the avatar is kept whole.
            if let Some(h) = shell
                .game
                .as_deref_mut()
                .unwrap()
                .world_for_script()
                .figure_mut(hero)
            {
                h.stats.get_mut(sf_game::AttributeId::Life).used = 0;
            }
            run_counting_cutscenes(shell, 5, 10);
        }
    }

    /// O2-11 round 3 (e)/(f): the owner's paths to Leafshade's gate through the app. (e) a copy of
    /// the retail Eloni save, three thousand ticks on Eloni, the real travel to Leafshade, the avatar
    /// ordered across the map toward the gate; (f) a quicksave written by OpenForce on Leafshade,
    /// loaded, the avatar ordered the same way; and the retail Leafshade save itself. At the end of
    /// each: every scripted gate holds the draw-state query (one live leaf of its state), the gate
    /// is closed and blocking (or open and walkable in the retail save), and the leaf the scene
    /// would draw (`gate_leaf_plan`) is the one its kind names.
    #[test]
    #[ignore = "heavy: Eloni -> Leafshade by the owner's route, minutes"]
    fn the_owners_paths_to_leafshades_gate_draw_it_in_its_state() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(corpus) = corpus() else {
            return;
        };
        let kinds = gate_leaf_by_kind(&corpus);
        let gate = sf_game::Cell::new(450, 242);
        let mut bad = Vec::new();
        let report = |shell: &Shell, label: &str, bad: &mut Vec<String>| {
            let game = shell.game.as_ref().unwrap();
            let w = game.world_ref();
            let hero = game.hero();
            let kind = w.map_objects.at(gate).map(|o| (o.kind, o.script_id));
            let at = w.figure(hero).map(|f| f.cell);
            let names: std::collections::BTreeMap<u16, String> = game
                .script()
                .map_or_else(Default::default, |s| s.gate_leaf_names());
            let plan =
                crate::effects_view::gate_leaf_plan(w, game.script().map(|s| s.cutscene()), &names);
            let drawn = plan.iter().find(|g| g.cell == gate).map(|g| g.name.clone());
            let routes_blocked = !w.grid.cell(gate).is_some_and(|c| c.path_bits != 0);
            eprintln!(
                "{label}: tick {}, avatar {at:?}, gate object {kind:?}, drawn leaf {drawn:?}, anchor blocked {routes_blocked}",
                w.tick
            );
            check_gate_leaves(shell, &kinds, label, bad);
            // The drawn state against the blocking state: a closed leaf blocks, an open one does not.
            if let Some(name) = drawn.as_deref() {
                if name.ends_with("Close") != routes_blocked {
                    bad.push(format!(
                        "{label}: the gate draws {name} but its anchor blocking is {routes_blocked}"
                    ));
                }
            }
            if let (Some((k, _)), Some(name)) = (kind, drawn) {
                if kinds.get(&k).map(|(want, _)| want) != Some(&name) {
                    bad.push(format!("{label}: gate kind {k} draws {name}"));
                }
            }
        };
        // (e) the retail Eloni save, the real travel, the walk.
        if let Some(save) = retail_save("o211-owner-e", "udo~002_eloni.sav") {
            let mut shell = load_shell(&install, save, "o211-owner-e");
            wait_in_game(&mut shell);
            run_counting_cutscenes(&mut shell, 300, 10);
            travel(&mut shell, 4, sf_game::Cell::new(91, 142));
            run_counting_cutscenes(&mut shell, 60, 10);
            report(&shell, "(e) arrived", &mut bad);
            let left = walk_avatar_toward(&mut shell, gate, 20_000);
            eprintln!("(e) the avatar ended {left} cells from the gate");
            report(&shell, "(e) after the walk", &mut bad);
        }
        // (f) a quicksave of OpenForce's own on Leafshade, far from the gate, loaded.
        {
            let mut shell = start_campaign(&install, &corpus, "003_leafshade", "o211-owner-f");
            run_counting_cutscenes(&mut shell, 300, 10);
            for _ in 0..400 {
                if !shell.game.as_ref().is_some_and(|g| g.in_cutscene()) {
                    break;
                }
                run_counting_cutscenes(&mut shell, 10, 10);
            }
            let save = shell.quicksave().expect("the quicksave writes");
            let mut again = load_shell(&install, save, "o211-owner-f");
            wait_in_game(&mut again);
            run_counting_cutscenes(&mut again, 60, 10);
            report(&again, "(f) loaded", &mut bad);
            let left = walk_avatar_toward(&mut again, gate, 20_000);
            eprintln!("(f) the avatar ended {left} cells from the gate");
            report(&again, "(f) after the walk", &mut bad);
        }
        // The retail Leafshade save: the gate there is open.
        if let Some(save) = retail_save("o211-owner-r", "MicRaving~003_leafshade.sav") {
            let mut shell = load_shell(&install, save, "o211-owner-r");
            wait_in_game(&mut shell);
            run_counting_cutscenes(&mut shell, 60, 10);
            report(&shell, "(retail Leafshade save)", &mut bad);
        }
        assert!(bad.is_empty(), "{} faults:\n{}", bad.len(), bad.join("\n"));
    }

    /// O2-11 round 2 (a) TIME: Leafshade's gate leaf over a long session. Every 5000 ticks the
    /// draw-state query must still hold: one live leaf, the one the gate's present type names.
    #[test]
    #[ignore = "heavy: 40 000 ticks of Leafshade, minutes"]
    fn leafshade_gate_leaf_survives_a_long_session() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(corpus) = corpus() else {
            return;
        };
        let kinds = gate_leaf_by_kind(&corpus);
        let mut shell = start_campaign(&install, &corpus, "003_leafshade", "long-leafshade");
        let mut bad = Vec::new();
        let mut checks = 0;
        let mut next = 0u64;
        while world_tick(&shell) < 45_000 {
            run_counting_cutscenes(&mut shell, 50, 10);
            let tick = world_tick(&shell);
            if tick >= next {
                next = tick + 5_000;
                checks += check_gate_leaves(&shell, &kinds, &format!("tick {tick}"), &mut bad);
                eprintln!(
                    "long session: tick {tick}, gate leaf faults so far {}",
                    bad.len()
                );
            }
        }
        assert!(checks >= 8, "{checks} checks");
        assert!(bad.is_empty(), "{} faults:\n{}", bad.len(), bad.join("\n"));
    }

    /// A right click at a canvas point through the window's own event path.
    fn right_click_at(shell: &mut Shell, at: (f32, f32)) {
        use sf_render::live_window::{LiveButton, LiveEvent};
        let viewport = (
            sf_ui::viewport::CANVAS_WIDTH,
            sf_ui::viewport::CANVAS_HEIGHT,
        );
        shell.event(LiveEvent::Cursor { x: at.0, y: at.1 }, viewport);
        for pressed in [true, false] {
            shell.event(
                LiveEvent::Button {
                    button: LiveButton::Right,
                    pressed,
                },
                viewport,
            );
        }
    }

    /// O2-4 round 2: orders after a retail load. A soldier takes a move order and an attack
    /// order, a worker goes to work at a building through the window's own right click, and a
    /// soldier is no worker: the command row of a selection offers building plans to the
    /// workers in it only.
    #[test]
    fn after_a_retail_load_soldiers_take_orders_and_workers_work() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(save) = retail_save("o24-orders", "udo~002_eloni.sav") else {
            return;
        };
        let mut shell = load_shell(&install, save, "o24-orders");
        wait_in_game(&mut shell);
        let (soldier, worker, enemy, building, far) = {
            let w = shell.game.as_ref().unwrap().world_ref();
            let soldier = w
                .figures()
                .find(|(i, f)| {
                    f.owner == 1
                        && f.unit_id == 1223
                        && f.job.task == sf_game::figure::KIND_UNIT
                        && w.grid.passable(f.cell)
                        && !w.is_worker(*i)
                })
                .map(|(i, _)| i)
                .expect("a retail soldier");
            let s_cell = w.figure(soldier).unwrap().cell;
            let worker = w
                .figures()
                .filter(|(i, f)| f.owner == 1 && w.is_worker(*i))
                .min_by_key(|(i, f)| (sf_game::buildings::engine_distance(f.cell, s_cell), *i))
                .map(|(i, _)| i)
                .expect("a retail worker");
            let mut enemy: Vec<(u16, u16)> = w
                .figures()
                .filter(|(_, f)| {
                    f.owner != 1
                        && !f.is_free()
                        && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                        && f.unit_id != 0
                })
                .map(|(i, f)| (sf_game::buildings::engine_distance(f.cell, s_cell), i))
                .collect();
            enemy.sort();
            let hero = w.avatar_of(1).expect("the avatar");
            let enemy: Vec<u16> = enemy
                .into_iter()
                .map(|(_, i)| i)
                .filter(|i| {
                    let cell = w.figure(*i).unwrap().cell;
                    matches!(
                        crate::looting::classify(w, hero, cell, Some(*i), &[hero], false),
                        crate::looting::Target::Enemy(_)
                    )
                })
                .take(12)
                .collect();
            let building = w
                .rts
                .records
                .iter()
                .filter(|(b, r)| {
                    r.owner == 1
                        && r.is_complete()
                        && sf_game::rts::construction::workplace(r.kind).is_some()
                        && r.workers < r.max_workers
                        && w.figure(worker)
                            .is_some_and(|f| f.building != **b && (r.race == 0 || r.race == f.race))
                })
                .map(|(b, r)| (*b, r.cell))
                .next();
            let far = (6..40u16)
                .map(|d| sf_game::Cell::new(s_cell.x.saturating_add(d), s_cell.y))
                .find(|c| w.grid.passable(*c) && w.grid.sector(*c) == w.grid.sector(s_cell))
                .expect("a walkable cell ahead");
            (soldier, worker, enemy, building, far)
        };
        println!(
            "soldier {soldier} worker {worker} enemy {enemy:?} building {building:?} far {far:?}"
        );
        // The command row: soldier alone offers none, the worker its plans, a mix the workers'.
        {
            let game = shell.game.as_deref_mut().unwrap();
            game.select_many(vec![soldier]);
            assert!(game.selected_workers().is_empty(), "a soldier is no worker");
            assert!(
                game.rts_view().buttons.is_empty(),
                "no worker actions for a soldier"
            );
            game.select_many(vec![worker]);
            assert_eq!(game.selected_workers(), vec![worker]);
            let plans = game.rts_view().buttons.len();
            assert!(plans > 0, "a worker is offered building plans");
            game.select_many(vec![soldier, worker]);
            assert_eq!(
                game.selected_workers(),
                vec![worker],
                "only the worker of a mix works"
            );
            assert_eq!(
                game.rts_view().buttons.len(),
                plans,
                "the mix shows the workers' row"
            );
        }
        // A move order.
        let before = shell
            .game
            .as_ref()
            .unwrap()
            .world_ref()
            .figure(soldier)
            .unwrap()
            .cell;
        {
            let game = shell.game.as_deref_mut().unwrap();
            game.select_many(vec![soldier]);
            game.world_click(far, None);
        }
        for _ in 0..200 {
            shell.tick();
        }
        let after = shell
            .game
            .as_ref()
            .unwrap()
            .world_ref()
            .figure(soldier)
            .unwrap()
            .cell;
        println!("move: {before:?} -> {after:?} (ordered to {far:?})");
        assert_ne!(before, after, "the soldier walked");
        // An attack order: the nearest figure the click classifies as an enemy.
        let mut attacked = None;
        for e in enemy.iter().copied() {
            let ecell = {
                let w = shell.game.as_ref().unwrap().world_ref();
                let hero = w.avatar_of(1).expect("the avatar");
                let f = w.figure(e).unwrap();
                if !matches!(
                    crate::looting::classify(w, hero, f.cell, Some(e), &[hero], false),
                    crate::looting::Target::Enemy(_)
                ) {
                    continue;
                }
                f.cell
            };
            {
                let game = shell.game.as_deref_mut().unwrap();
                game.select_many(vec![soldier]);
                game.world_click(ecell, Some(e));
            }
            for _ in 0..15 {
                shell.tick();
                let f = shell
                    .game
                    .as_ref()
                    .unwrap()
                    .world_ref()
                    .figure(soldier)
                    .unwrap();
                if f.job.target.kind == 1 && f.job.target.index == e {
                    break;
                }
            }
            let f = shell
                .game
                .as_ref()
                .unwrap()
                .world_ref()
                .figure(soldier)
                .unwrap()
                .clone();
            println!(
                "attack candidate {e}: job {:?} target {:?}",
                f.job.id, f.job.target
            );
            if f.job.target.index == e && f.job.id != sf_game::JobId::default() {
                attacked = Some(e);
                break;
            }
        }
        println!("attack: {attacked:?} of {enemy:?}");
        assert!(
            attacked.is_some(),
            "a hostile figure takes the soldier's attack order"
        );
        // A work order: the right click on an own finished building.
        {
            let viewport = (
                sf_ui::viewport::CANVAS_WIDTH,
                sf_ui::viewport::CANVAS_HEIGHT,
            );
            // The hero stands by the work place and the camera follows it, so the window shows it.
            if let Some((_, bcell)) = building {
                let game = shell.game.as_deref_mut().unwrap();
                let hero = game.world_ref().avatar_of(1).expect("the avatar");
                let spot = game.world_ref().stand_near(hero, bcell);
                game.world_for_script().figure_mut(hero).unwrap().cell = spot;
                game.set_follow_hero(true);
            }
            for _ in 0..60 {
                frame(&mut shell);
            }
            // Own buildings the window shows, a work place or a site first.
            type Seen = (bool, u16, u8, sf_game::Cell, (f32, f32));
            let mut onscreen: Vec<Seen> = Vec::new();
            {
                let game = shell.game.as_deref().unwrap();
                let w = game.world_ref();
                for (b, r) in &w.rts.records {
                    if r.owner != 1
                        || r.workers >= r.max_workers
                        || w.figure(worker).is_some_and(|f| f.building == *b)
                    {
                        continue;
                    }
                    let Some(at) = game.screen_of_cell(r.cell, viewport) else {
                        continue;
                    };
                    if at.0 > 40.0
                        && at.1 > 40.0
                        && at.0 < viewport.0 as f32 - 40.0
                        && at.1 < viewport.1 as f32 - 200.0
                    {
                        let useful = !r.is_complete()
                            || sf_game::rts::construction::workplace(r.kind).is_some();
                        onscreen.push((!useful, *b, r.kind, r.cell, at));
                    }
                }
            }
            onscreen.sort_by_key(|e| (e.0, e.1));
            println!("own buildings on screen (not-useful, id, kind, cell, at): {onscreen:?}");
            let shown = onscreen.first().map(|e| (e.1, e.3, e.4));
            println!("building {building:?}; the first one on screen: {shown:?}");
            let shown = shown.expect("an own work place is on screen at the load");
            let (b, _bcell, at) = shown;
            {
                let w = shell.game.as_ref().unwrap().world_ref();
                let r = w.rts.records.get(&b).expect("the building");
                let f = w.figure(worker).unwrap();
                println!(
                    "building {b}: kind {} race {} workers {}/{} complete {}; worker {worker}: race {} building {} task {} cell {:?}",
                    r.kind, r.race, r.workers, r.max_workers, r.is_complete(), f.race, f.building, f.job.task, f.cell
                );
            }
            {
                shell.game.as_deref_mut().unwrap().select_many(vec![worker]);
                right_click_at(&mut shell, at);
                for _ in 0..2000 {
                    shell.tick();
                    let w = shell.game.as_ref().unwrap().world_ref();
                    if w.figure(worker).is_some_and(|f| f.building == b) {
                        break;
                    }
                }
                let w = shell.game.as_ref().unwrap().world_ref();
                let f = w.figure(worker).unwrap();
                println!("work: worker building {} job {:?}", f.building, f.job.id);
                assert_eq!(f.building, b, "the worker went to work at the building");
            }
        }
    }

    /// The scriptable gate types' `(open, closed)` object kinds, from the official Lua.
    fn gate_pairs(install: &Path) -> Vec<(u16, u16)> {
        let path = install
            .parent()
            .map(|p| {
                p.join("lua_sources")
                    .join("script")
                    .join("GdsGlobalEventSystem.lua")
            })
            .filter(|p| p.is_file());
        let Some(path) = path else {
            return Vec::new();
        };
        let text = String::from_utf8_lossy(&std::fs::read(path).unwrap()).to_string();
        let num = |body: &str, key: &str| -> Option<u16> {
            let at = body.find(key)?;
            let rest = body[at + key.len()..]
                .trim_start()
                .strip_prefix('=')?
                .trim_start();
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        };
        text.lines()
            .filter_map(|l| {
                let (_, rest) = l.split_once('=')?;
                Some((num(rest, "Open")?, num(rest, "Closed")?))
            })
            .collect()
    }

    /// O2-11 (round 2): the owner's path - his retail Eloni save loaded in the app, then the
    /// real portal event to Leafshade. Every gate object of the map (the scriptable `Tore`
    /// pairs) near the exit portal is closed, blocks, and has its door leaf.
    #[test]
    fn leafshades_gates_are_closed_blocking_and_drawn_closed_after_the_portal_from_eloni() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(save) = retail_save("o211-portal", "udo~002_eloni.sav") else {
            return;
        };
        let mut shell = load_shell(&install, save, "o211-portal");
        wait_in_game(&mut shell);
        // The portal of Eloni that leads to Leafshade (platform 4): table 2053 by the map's own
        // portal property words.
        let eloni = shell.resolve_map_file("Campaign\\002_eloni").unwrap();
        let doc = sf_map::MapDocument::load(&eloni).unwrap();
        let tables = shell.boot.as_ref().unwrap().catalogs.campaign.clone();
        let portal_id = doc
            .views
            .portals
            .iter()
            .map(|p| p.prop)
            .find(|id| tables.target(*id).is_some_and(|t| t.platform == 4))
            .expect("Eloni has a portal to Leafshade");
        shell
            .begin_travel(sf_game::MapChange {
                portal_id,
                player: 1,
            })
            .expect("the portal event travels");
        shell.load_game().expect("Leafshade builds");
        run_counting_cutscenes(&mut shell, 300, 10);
        let game = shell.game.as_ref().unwrap();
        let world = game.world_ref();
        assert_eq!(world.platform, 4, "the shell runs Leafshade");
        let pairs = gate_pairs(&install);
        let mut gates = 0;
        for o in world.map_objects.iter() {
            let Some(&(open, closed)) = pairs.iter().find(|(a, b)| o.kind == *a || o.kind == *b)
            else {
                continue;
            };
            gates += 1;
            assert_eq!(
                o.kind, closed,
                "gate {} at {:?} is closed",
                o.script_id, o.cell
            );
            let blocked = (-4i32..=4)
                .flat_map(|dy| (-4i32..=4).map(move |dx| (dx, dy)))
                .filter(|(dx, dy)| {
                    let c = sf_game::Cell::new(
                        u16::try_from(i32::from(o.cell.x) + dx).unwrap(),
                        u16::try_from(i32::from(o.cell.y) + dy).unwrap(),
                    );
                    !world.grid.passable(c)
                })
                .count();
            assert!(blocked > 0, "gate {} at {:?} blocks", o.script_id, o.cell);
            let leaf = game
                .script()
                .and_then(|s| s.cutscene().object_effects.get(&o.script_id).cloned())
                .unwrap_or_default();
            assert!(
                leaf.iter().any(|e| e.stopped.is_none()),
                "gate {} at {:?} has its closed leaf ({open} is its open kind)",
                o.script_id,
                o.cell
            );
        }
        assert!(gates >= 1, "Leafshade has its gate");
        let flag = game
            .script()
            .and_then(|s| s.global_flag("Q18EinarToPortalFinal"));
        assert!(
            matches!(flag, None | Some(0)),
            "the quest flag that opens the gate is not set on arrival: {flag:?}"
        );
    }

    /// COMBAT-01-32 safety net: saves the app wrote BEFORE the kind byte landed in the world
    /// (the playtests' own saves under `target\playtest`) load with the byte the file holds - 11
    /// for a unit-table figure, 17 for a merchant - so their soldiers count as army, their workers
    /// as workers and their merchants as merchants, and the game plays on.
    #[test]
    fn older_own_saves_keep_their_kinds_and_play_on() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(base) = std::env::var_os("CARGO_TARGET_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            return;
        };
        let Some(play) = base.parent().map(|p| p.join("playtest")) else {
            return;
        };
        let cases = [
            "pt-bow5/bow5mid.sav",
            "pt-lia3/save/lia3_esc_mid.sav",
            "pt-lia3/save/start.sav",
            "pt-bow2/start.sav",
            "freefix-final/ff-1/save/MicRaving~Coop_08_light.sav",
        ];
        let mut seen = 0;
        for (n, rel) in cases.iter().enumerate() {
            let source = play.join(rel);
            if !source.is_file() {
                eprintln!("skipped: no save at {}", source.display());
                continue;
            }
            let tag = format!("kind-old-{n}");
            let copy = scratch(&tag).join(source.file_name().unwrap());
            std::fs::copy(&source, &copy).expect("the save copies under target");
            let mut shell = load_shell(&install, copy, &tag);
            wait_in_game(&mut shell);
            {
                let world = shell.game.as_ref().unwrap().world_ref();
                let units = world.units.as_ref().expect("the install's unit table");
                let (mut army, mut merchants, mut workers) = (0, 0, 0);
                for (i, f) in world.figures() {
                    if f.is_free() || f.unit_id == 0 {
                        if !f.is_free() && f.owner != 0 && world.is_worker(i) {
                            assert!(!world.is_army_figure(f), "a worker is no army figure");
                            workers += 1;
                        }
                        continue;
                    }
                    let kind = f.job.task;
                    // A tower crew (28) and the trades keep the kind of their post.
                    if kind == sf_game::rts::task::WAR_TOWER || sf_game::rts::is_civilian(kind) {
                        continue;
                    }
                    if matches!(
                        kind,
                        sf_game::figure::KIND_HERO
                            | sf_game::figure::KIND_AVATAR
                            | sf_game::figure::KIND_PET
                    ) {
                        continue;
                    }
                    assert_eq!(
                        kind,
                        units.kind_of(f.unit_id),
                        "{rel}: unit {} (owner {}, job {}) loads with the engine's kind",
                        f.unit_id,
                        f.owner,
                        f.job.id.0
                    );
                    if kind == sf_game::figure::KIND_MERCHANT {
                        assert!(!world.is_army_figure(f), "a merchant is no army figure");
                        merchants += 1;
                    } else if f.owner != 0 {
                        assert!(world.is_army_figure(f), "{rel}: unit {} is army", f.unit_id);
                        army += 1;
                    }
                }
                eprintln!("{rel}: army {army}, merchants {merchants}, workers {workers}");
            }
            // And the game plays on: a hundred frames, still in the game.
            for _ in 0..100 {
                shell.next_frame((1280, 720));
            }
            assert_eq!(shell.phase, Phase::InGame, "{rel} plays on");
            seen += 1;
        }
        eprintln!("older saves checked: {seen}");
    }
    /// O2-4: the original's save of Eloni holds 30 unit-table soldiers (kind 11) and 30 workers.
    /// The loader hands soldiers the world's creation kind (0), so the population counters read
    /// them as workers - the HUD said "59 workers and 0 warriors". Through the app's own load the
    /// counts must be the file's: 30 workers, 30 army, and no soldier is a worker.
    /// One backpack row as the inventory window lays it out: `(page, slot, item, count)`.
    type BagRow = (u8, u16, u16, u16);

    /// The hero's backpack as the inventory window lays it out (`(page, slot, item, count)`).
    fn bag_view(shell: &Shell) -> Vec<BagRow> {
        let world = shell.game.as_ref().unwrap().world_ref();
        let hero = shell.game.as_ref().unwrap().hero();
        let owner = world.figure(hero).map_or(1, |f| f.owner);
        let mut rows: Vec<_> = world
            .loot
            .inventory(owner)
            .map(|bag| {
                bag.entries
                    .iter()
                    .map(|e| {
                        let page = if e.page != 0 {
                            e.page
                        } else {
                            world
                                .loot
                                .catalog
                                .as_ref()
                                .and_then(|c| c.item(e.item))
                                .map_or(0, |i| i.page())
                        };
                        (page, e.slot, e.item, e.count)
                    })
                    .collect()
            })
            .unwrap_or_default();
        rows.sort_unstable();
        rows
    }

    /// B4 (SAVE-01-T39) with a game loaded from a RETAIL save: the load itself moves nothing, an
    /// item bought from a trader and one taken from a chest take their page's lowest free slot,
    /// and the backpack is the same after every quicksave + quickload.
    #[test]
    fn a_retail_loaded_backpack_keeps_its_slots_with_a_bought_and_a_looted_item() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        // (save, whether its fog planes are live: the chunk gives an explored map)
        for (name, live_fog) in [
            ("udo~002_eloni.sav", true),
            ("MicRaving~003_leafshade.sav", false),
        ] {
            let Some(save) = retail_save("b4-retail", name) else {
                continue;
            };
            let mut shell = load_shell(&install, save.clone(), "b4-retail");
            wait_in_game(&mut shell);
            // REVISIT-009 through the app: a retail save with live fog planes comes up with its
            // explored map (more than the ground in sight), one with the fog off with none.
            {
                let game = shell.game.as_ref().unwrap();
                let seat = game.world_ref().figure(game.hero()).map_or(1, |f| f.owner);
                let explored = game
                    .world_ref()
                    .visibility
                    .seat(seat)
                    .map(|f| f.explored_count());
                println!("{name}: explored cells after the load: {explored:?}");
                if live_fog {
                    assert!(explored.is_some_and(|n| n > 20_000), "{name}: {explored:?}");
                } else {
                    assert!(explored.is_none_or(|n| n < 20_000), "{name}: {explored:?}");
                }
            }
            let first = bag_view(&shell);
            // The retail file's own layout is what the window shows after the load.
            let file = sf_save::SaveFile::parse(&std::fs::read(&save).unwrap()).unwrap();
            let rows_in_file: usize = file
                .chunks
                .iter()
                .filter(|c| (0x07D7..=0x0814).contains(&c.base_id) || c.base_id == 0x07D8)
                .count();
            println!(
                "{name}: {} bag rows after the load ({rows_in_file} item chunks)",
                first.len()
            );
            // A purchase and a chest take.
            {
                let game = shell.game.as_deref_mut().unwrap();
                let hero = game.hero();
                let world = game.world_for_script();
                let owner = world.figure(hero).unwrap().owner;
                world.loot.set_copper(owner, 50_000_000);
                let catalog = world.trade.catalog.clone().expect("the trade catalogue");
                let mut bought = 0;
                'merchants: for m in 1..400u16 {
                    if catalog.unit_of_merchant(m).is_none() {
                        continue;
                    }
                    let goods: Vec<(u16, u16)> = catalog
                        .initial_goods()
                        .get(&m)
                        .into_iter()
                        .flatten()
                        .map(|(i, c)| (*i, *c))
                        .collect();
                    world.trade.install(catalog.clone());
                    for (item, _) in goods.into_iter().take(40) {
                        if world.trade_buy(hero, m, item, 1).is_ok() {
                            bought += 1;
                            if bought >= 4 {
                                break 'merchants;
                            }
                        }
                    }
                }
                assert!(bought > 0, "{name}: nothing could be bought");
                let chest = world.loot.chests().map(|(h, _)| h).next();
                if let Some(chest) = chest {
                    let at = world.map_objects.object(chest).unwrap().cell;
                    if let Some(f) = world.figure_mut(hero) {
                        f.cell = at;
                        f.destination = at;
                    }
                    let items: Vec<u16> = world
                        .loot
                        .chest_items(chest)
                        .map(<[u16]>::to_vec)
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| vec![1]);
                    world.loot.set_chest_items(chest, items);
                    let _ = world.open_chest(hero, chest);
                }
            }
            let before = bag_view(&shell);
            assert!(before.len() > first.len(), "{name}: the bag grew");
            // Slot per page: no two entries share one, and a new entry took a free low slot.
            let mut seen = std::collections::BTreeSet::new();
            for (page, slot, ..) in &before {
                assert!(
                    seen.insert((*page, *slot)),
                    "{name}: page {page:#x} slot {slot} twice"
                );
            }
            for round in 1..=3 {
                shell.quicksave().expect("the quicksave is written");
                shell.quickload().expect("the quicksave loads");
                assert_eq!(bag_view(&shell), before, "{name}: after quickload {round}");
            }
        }
    }
    #[test]
    fn a_retail_save_of_eloni_counts_its_soldiers_as_army_and_not_as_workers() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(save) = retail_save("o24-eloni", "udo~002_eloni.sav") else {
            return;
        };
        let mut shell = load_shell(&install, save, "o24-eloni");
        wait_in_game(&mut shell);
        let world = shell.game.as_ref().unwrap().world_ref();
        let side = sf_game::rts::goods::side_of_race(1);
        let (mut soldiers, mut workers) = (0, 0);
        for (i, f) in world.figures() {
            if f.is_free()
                || f.owner != 1
                || f.race != 1
                || f.unit_id == 0
                || f.job.task != sf_game::figure::KIND_UNIT
            {
                continue;
            }
            assert!(!world.is_worker(i), "unit {} is no worker", f.unit_id);
            assert!(world.is_army_figure(f), "unit {} is army", f.unit_id);
            soldiers += 1;
        }
        for (i, f) in world.figures() {
            if !f.is_free() && f.owner == 1 && f.race == 1 && world.is_worker(i) {
                workers += 1;
            }
        }
        assert_eq!(soldiers, 30, "the file holds 30 unit-table soldiers");
        assert_eq!(
            workers, 29,
            "and 29 out-of-doors workers (30 with the producer)"
        );
        assert_eq!(world.army_count(1, side), 30, "the HUD's army");
        assert_eq!(world.worker_count(1, 1), 30, "the HUD's workers");
    }

    /// The install's shipped effect library (the crystal's movie and rotation).
    fn effect_library(install: &Path) -> Option<sf_render::effects::EffectLibrary> {
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
        let art = sf_render::Art::open(install, &db).ok()?;
        sf_render::effects::EffectLibrary::load(&|p: &str| art.read(p)).ok()
    }

    /// The temple the proof places on Greyfell: a free cell `subparts_r22` uses, and a record id
    /// clear of the map's own buildings.
    const TEMPLE_CELL: sf_game::Cell = sf_game::Cell::new(178, 291);
    const TEMPLE_RECORD: u16 = 900;

    /// The turn of the temple crystal's drawn frame at `tick`, degrees about the vertical: the
    /// effect clock is the sim tick plus the frame's fraction (the values `effects_view` passes),
    /// so this is exactly what the window draws at that tick.
    fn temple_crystal_turn(
        lib: &sf_render::effects::EffectLibrary,
        world: &sf_game::World,
        tick: u64,
    ) -> Option<f32> {
        use sf_render::effects::eval::Draw;
        let object = lib.named("Temple")?;
        let frame = sf_render::building_effects::building_effect_frame(world, 17, TEMPLE_CELL, 0);
        let inst = sf_render::effects::EffectInstance {
            object,
            key: 7,
            begin: 0.0,
            end: 0.0,
            power: 1.0,
            alpha: 1.0,
            kind: 0,
            line: 0,
            target: sf_render::effects::Placement::Point(frame),
            source: None,
        };
        let mut out = sf_render::effects::Emitted::default();
        sf_render::effects::evaluate(lib, &inst, tick as f32 / 10.0, &|_, _| 0.0, &mut out);
        // The temple's effect is its crystal mesh (RENDER-01-47's rows); the frame's turn is
        // the movie's `Rotation{}` at this tick.
        let frame = out.draws.iter().find_map(|d| match d {
            Draw::Mesh { frame, .. } => Some(*frame),
            Draw::Decal { .. } | Draw::Billboard { .. } => None,
        })?;
        let x_axis = frame.rows.first()?;
        let x = *x_axis.first()?;
        let y = *x_axis.get(1)?;
        Some(y.atan2(x).to_degrees().rem_euclid(360.0))
    }

    /// moving23 / RENDER-01-47: the crystals' phase is the effect clock - the game tick and the
    /// frame's fraction (`0x007D70C0` builds it from the clock block's tick, `0x007D75E0` gives
    /// seconds) - and the tick is chunk `0x09` (SAVE-01-14). An open-ended sub-object starts at 0
    /// (`0x0086FBD0`), so the phase is the saved tick's, not a per-object start: a save and a load
    /// show the same turn at the same tick, an unchanged resave writes the same platform dump,
    /// and a map change's own dump keeps the clock and the temple.
    #[test]
    fn the_temples_crystal_keeps_its_phase_through_a_save_a_load_and_a_map_change() {
        let _frames = frame_lock();
        let Some(install) = install() else {
            return;
        };
        let Some(lib) = effect_library(&install) else {
            eprintln!("skipped: no effect library");
            return;
        };
        if lib.named("Temple").is_none() {
            eprintln!("skipped: the library has no Temple");
            return;
        }
        let mut shell = greyfell_shell(&install, "crystal-phase");
        let tick = 3_007u64;
        {
            let world = shell.game.as_mut().expect("a game").world_for_script();
            world.tick = tick;
            world.rts.records.insert(
                TEMPLE_RECORD,
                sf_game::rts::construction::BuildingRecord {
                    cell: TEMPLE_CELL,
                    owner: 1,
                    kind: 17,
                    race: 1,
                    flags: sf_game::rts::construction::building_flags::COMPLETE
                        | sf_game::rts::construction::building_flags::STANDING,
                    health: 100,
                    life_current_max: 100,
                    life_max: 100,
                    ..Default::default()
                },
            );
        }
        let before =
            temple_crystal_turn(&lib, shell.game.as_ref().expect("a game").world_ref(), tick)
                .expect("the temple's crystal draws");
        let dumps_before = shell.platform_dumps_for_save(shell.game.as_ref().expect("a game"));
        shell.quicksave().expect("the quicksave is written");
        // The world moves on: the load must return to the save's tick, not the load's moment.
        for _ in 0..3 {
            assert!(shell.tick(), "the world steps");
        }
        assert!(
            world_tick(&shell) > tick,
            "the world ran on before the load"
        );
        shell.quickload().expect("the quicksave loads");
        let world = shell.game.as_ref().expect("a game").world_ref();
        assert_eq!(
            world.tick, tick,
            "the save's clock is the tick it was taken at (chunk 0x09)"
        );
        assert!(
            world.rts.records.contains_key(&TEMPLE_RECORD),
            "the saved temple is back"
        );
        let after = temple_crystal_turn(&lib, world, world.tick).expect("the loaded crystal draws");
        assert!(
            (before - after).abs() < 0.01,
            "the crystal stands at the phase it had: {before} -> {after} degrees"
        );
        // And it goes on turning with the clock: one tick is a tenth of its one-second loop.
        let later =
            temple_crystal_turn(&lib, world, world.tick + 1).expect("the crystal draws a tick on");
        let step = (later - after).rem_euclid(360.0);
        let step = step.min(360.0 - step);
        assert!(
            (step - 36.0).abs() < 0.5,
            "the crystal turns with the clock: {step} degrees a tick"
        );
        // The world state the save carries is the same bytes on an unchanged resave.
        let dumps_after = shell.platform_dumps_for_save(shell.game.as_ref().expect("a game"));
        assert_eq!(
            dumps_after, dumps_before,
            "an unchanged resave writes the same platform dump"
        );
        // A map change keeps the clock and the temple: Greyfell's own dump carries both.
        shell
            .begin_travel(sf_game::MapChange {
                portal_id: 1117,
                player: 1,
            })
            .expect("portal 1117 leads to Liannon");
        shell.load_game().expect("Liannon builds");
        assert_eq!(platform_of(&shell), 1, "the portal arrives on Liannon");
        shell
            .begin_travel_to_start(63, "crystal proof".to_string())
            .expect("Greyfell's platform is back");
        shell.load_game().expect("Greyfell comes back");
        assert_eq!(platform_of(&shell), 63, "the revisit is Greyfell again");
        let back = shell.game.as_ref().expect("a game").world_ref();
        assert_eq!(back.tick, tick, "the map's dump kept the clock");
        let turn = temple_crystal_turn(&lib, back, back.tick).expect("the revisited crystal draws");
        assert!(
            (turn - before).abs() < 0.01,
            "the map change keeps the phase: {before} -> {turn} degrees"
        );
    }
}

/// The free game's computer seat across the app's own quicksave and quickload (SAVE-01-T19,
/// tracker row AI-LOAD; pt-free5 F5-5: no figure and no building for 4400 ticks after F9). The
/// seat lived beside the world, so a load recreated it with an empty brain and its wave clock and
/// build order started over. These tests start the free game the way the window does, let the
/// seat plan, save and load, and require the seat's next decisions to be those of a world that
/// never left.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod freegame_seat_tests {
    use super::*;
    use sf_game::sync::{Subsystem, SyncReport};

    fn install() -> Option<(PathBuf, PathBuf)> {
        let dir = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        match (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS")) {
            (Some(install), Some(corpus)) => Some((install, corpus)),
            _ => None,
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of-aisave-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The free game the playtester played (pt-free4/pt-free5): `stem` from the lobby's map list,
    /// the Ready-made avatar, "Enemies - less", through the app's free-game panel and loader, the
    /// map's own scripts running.
    fn free_game(stem: &str, install: PathBuf, corpus: PathBuf, save_dir: PathBuf) -> Shell {
        let mut shell = Shell::new(ShellOptions {
            start_map: None,
            install,
            campaign_dir: None,
            corpus: Some(corpus),
            map: None,
            audio: AudioMode::Off,
            mp: Default::default(),
            join_lan: None,
            border_scroll: false,
            config: Some(PathBuf::from("no-such-openforce-settings.cfg")),
            tuning: TuningSource::None,
            art: false,
            autostart: false,
            tutorial: false,
            talk: None,
            hero_at: None,
            hero_spells: None,
            run_dir: None,
            load: None,
            save_dir: Some(save_dir),
            save_sources: None,
            save_at: None,
            reload: false,
            no_scripts: false,
            loot: false,
            feedback: false,
            xp: false,
            rts: false,
            cast: false,
            effects: false,
            stress: false,
            quests: false,
            hud_shots: Vec::new(),
            charwin: None,
            shot: false,
            cutscene: false,
            cloak: false,
        });
        shell.boot().unwrap();
        shell.menu_action(MenuAction::FreeGame);
        shell.creation_outcome(Some(
            sf_ui::CharOutcome::Start(AvatarChoice::engine_start()),
        ));
        let panel = &mut shell.free_ui.as_mut().unwrap().panel;
        assert!(panel.select_stem(stem), "{stem} is in the free-game list");
        use sf_ui::freegame::Combo;
        // A coop map's other seats are CLOSED by default (owner decision 11-20, UI-01-66 round
        // 4); these tests need the enemy computer seat, so the player opens seat 1, as he would.
        panel.act(sf_ui::FreeGameAction::Pick(Combo::Seat(1), 0));
        panel.act(sf_ui::FreeGameAction::Box(Combo::Difficulty));
        panel.act(sf_ui::FreeGameAction::Pick(Combo::Difficulty, 0));
        panel.choose_first_ready_made();
        let Some(sf_ui::FreeGameEvent::Start(setup)) = panel.act(sf_ui::FreeGameAction::Start)
        else {
            panic!("the free game starts");
        };
        shell.start_free_game(setup);
        shell.load_game().unwrap();
        crate::shell::freegame_side_tests::quiet_creep_clans(&mut shell);
        shell
    }

    /// What a seat's decisions are made of, as the report can see it: its whole brain (plans,
    /// clocks, memory of the enemy, the build order's state) and its tally of the commands it
    /// sent. `next_step` and the APM window are private to `sf-ai` and prove themselves in the
    /// ticks that follow (a seat that looks at another tick issues other commands).
    struct Seen {
        brain: String,
        by_kind: std::collections::BTreeMap<&'static str, u64>,
        commands: u64,
        refused: u64,
        steps: u64,
    }

    fn seen(shell: &Shell) -> Seen {
        let seat = shell
            .game
            .as_deref()
            .unwrap()
            .computer()
            .and_then(|c| c.seats.first())
            .expect(
                "the free game's computer seat: a loaded free game has none here - the save's own \
                 seat record (SAVE-01-T19) did not restore it, and the save's AI chunk (0x31, the \
                 campaign clans) is refused by the loader's goal reader, so it cannot bring the \
                 seat either",
            );
        // The report of the last army step is no state: not saved, rebuilt by the next step.
        let mut brain = seat.brain.clone();
        brain.army_seen.clear();
        Seen {
            brain: format!("{brain:?}"),
            by_kind: seat.stats.by_kind.clone(),
            commands: seat.stats.commands,
            refused: seat.stats.refused,
            steps: seat.stats.steps,
        }
    }

    /// The commands a seat sent in the ticks since `before`, by kind (`before` is the same seat's
    /// own tally at the start of that span; a loaded seat's tally for the kinds starts at the
    /// load, so each side is measured against its own baseline).
    fn commands_since(
        now: &std::collections::BTreeMap<&'static str, u64>,
        before: &std::collections::BTreeMap<&'static str, u64>,
    ) -> std::collections::BTreeMap<&'static str, u64> {
        now.iter()
            .map(|(kind, n)| {
                (
                    *kind,
                    n.saturating_sub(before.get(kind).copied().unwrap_or(0)),
                )
            })
            .filter(|(_, n)| *n > 0)
            .collect()
    }

    fn parts(want: &SyncReport, got: &SyncReport) -> Vec<&'static str> {
        want.differing(got)
            .iter()
            .filter(|s| **s != Subsystem::Outputs)
            .map(|s| s.name())
            .collect()
    }

    fn tick(shell: &mut Shell, ticks: u64) {
        for _ in 0..ticks {
            if !shell.tick() {
                break;
            }
        }
    }

    /// The differing keys of two [`counts`] pictures, for a failure message (the hash names a
    /// subsystem, not the field that moved).
    fn diff_text(a: &[(String, String)], b: &[(String, String)]) -> String {
        a.iter()
            .zip(b)
            .filter(|((_, va), (_, vb))| va != vb)
            .map(|((k, va), (_, vb))| format!("{k}: {va} against {vb}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// A short, comparable picture of the world's dynamic state.
    fn counts(world: &sf_game::World) -> Vec<(String, String)> {
        let owners: Vec<(u16, usize)> = (0..5u16)
            .map(|o| (o, world.figures().filter(|(_, f)| f.owner == o).count()))
            .collect();
        vec![
            ("tick".into(), world.tick.to_string()),
            ("figures".into(), world.figures().count().to_string()),
            ("owners".into(), format!("{owners:?}")),
            (
                "top slot".into(),
                world
                    .figures()
                    .map(|(i, _)| i)
                    .max()
                    .map_or(String::new(), |i| i.to_string()),
            ),
            (
                "buildings".into(),
                world.buildings.iter().count().to_string(),
            ),
            ("records".into(), world.rts.records.len().to_string()),
            (
                "workers".into(),
                format!(
                    "{} {:?} {}",
                    world.rts.workers.len(),
                    world.rts.workers.keys().collect::<Vec<_>>(),
                    digest(&world.rts.workers)
                ),
            ),
            (
                "monuments".into(),
                format!(
                    "{:?}",
                    world
                        .rts
                        .monuments
                        .values()
                        .map(|m| (m.object, m.owner, m.queue.len()))
                        .collect::<Vec<_>>()
                ),
            ),
            // A seat whose goods are all spent holds an all-zero entry; the loader keeps "no entry"
            // for the same state (SAVE-01-T16), so the two are one picture.
            (
                "stocks".into(),
                format!(
                    "{:?}",
                    world
                        .rts
                        .stocks
                        .players
                        .iter()
                        .filter(|(_, s)| s.amounts.iter().flatten().any(|a| *a != 0))
                        .collect::<Vec<_>>()
                ),
            ),
            // The explicit full pair (10000, 10000) is the same state as no entry (SAVE-01-T16).
            (
                "power".into(),
                format!(
                    "{:?}",
                    world
                        .rts
                        .power
                        .iter()
                        .filter(|(_, p)| **p != (10_000, 10_000))
                        .collect::<std::collections::BTreeMap<_, _>>()
                ),
            ),
            ("army".into(), format!("{:?}", world.rts.army_level)),
            ("banks".into(), format!("{:?}", world.rts.banks)),
            (
                "objects".into(),
                format!(
                    "{} {}",
                    live_objects(world).len(),
                    digest(&live_objects(world))
                ),
            ),
            (
                "resources".into(),
                world.rts.objects.resources.len().to_string(),
            ),
            (
                "seats".into(),
                format!("free {} {:?}", world.is_free_game(), world.computer_seats()),
            ),
            // The claim list is chronological in a live world and slot order after a load, so
            // the comparison is by claim, not by position (the order itself is reported).
            (
                "claimed".into(),
                format!("{:?}", {
                    let mut v: Vec<(u16, u16, u16)> = world
                        .claimed_monuments
                        .iter()
                        .map(|m| (m.player, m.cell.x, m.cell.y))
                        .collect();
                    v.sort();
                    v
                }),
            ),
            // The counters, the two lobby words included (SAVE-01-T27): our start creates each
            // player's record with the engine's lobby team (100 for the human, `100 * owner` for
            // our seats, 0 in the lobby slot), the writer writes that record and a load reads it
            // back, so a reloaded game reads what the world holds.
            (
                "players".into(),
                format!("{:?}", world.player_stats.clone()),
            ),
            ("map_start".into(), format!("{:?}", world.map_start)),
            ("avatar".into(), format!("{:?}", world.avatar())),
            ("rng".into(), format!("{:?}", world.rng.words())),
            (
                "loot".into(),
                format!(
                    "{} chests, {} corpses, items {}",
                    world.loot.chests().count(),
                    world.loot.corpses().count(),
                    digest(
                        &world
                            .loot
                            .chests()
                            .map(|(h, items)| (h, items.to_vec()))
                            .collect::<Vec<_>>()
                    )
                ),
            ),
            // The strategy AI's saved part (item 3 / SAVE-01-T23): the clan goals and the sight
            // lists. The goals' own Debug is not comparable (the MP goal 7 continues as the
            // campaign aggressive, so the re-save writes goal 4), so the clan set and the sight
            // count stand for the chunk.
            (
                "ai clans".into(),
                format!("{:?}", world.ai.clans.keys().collect::<Vec<_>>()),
            ),
            ("ai sight".into(), format!("{}", world.ai.sight.seen.len())),
            // The hero parts of every player (HERO-01-10): the human's come from the player
            // database, the computer seats' ride in the extras image (SAVE-01-T26). The engine
            // and the retail corpus name only the human (100), so the database holds no row for
            // a second player and none is written.
            (
                "heroes".into(),
                format!(
                    "records {} boards {} memory {} equipment {} summoned {:?}",
                    digest(
                        &world
                            .heroes
                            .records
                            .iter()
                            .map(|((p, s), r)| (*p, *s, format!("{r:?}")))
                            .collect::<Vec<_>>()
                    ),
                    digest(
                        &world
                            .heroes
                            .boards
                            .iter()
                            .map(|(p, b)| (*p, format!("{b:?}")))
                            .collect::<Vec<_>>()
                    ),
                    digest(
                        &world
                            .heroes
                            .memory
                            .iter()
                            .map(|((p, c), m)| (*p, *c, *m))
                            .collect::<Vec<_>>()
                    ),
                    digest(
                        &world
                            .heroes
                            .equipment
                            .iter()
                            .map(|((p, c), w)| (*p, *c, *w))
                            .collect::<Vec<_>>()
                    ),
                    world.heroes.summoned
                ),
            ),
            ("spells".into(), digest(&world.handlers.spells)),
        ]
    }

    /// Run the seat up to the moment its brain is worth saving: a pool (its home crew and a
    /// scout) has formed, so the engine's attack clock (`first_pool`, AI-01-10) is running and
    /// the build order is placed.
    fn plan(shell: &mut Shell) -> u64 {
        for _ in 0..9000 {
            if !shell.tick() {
                break;
            }
            let pooled = shell
                .game
                .as_deref()
                .unwrap()
                .computer()
                .and_then(|c| c.seats.first())
                .is_some_and(|s| s.brain.first_pool.is_some());
            if pooled {
                // A few hundred ticks more, so a wave timer and a build order are under way.
                tick(shell, 400);
                return shell.game.as_deref().unwrap().world_ref().tick;
            }
        }
        panic!("the seat never formed a pool");
    }

    /// The workers a free game's first save keeps (F4-14, SAVE-01-T21): a worker's chain progress
    /// lives in the worker x-data (`rts.workers`, the engine's per-figure x-data packet of chunk
    /// `0x18`), whose id the figure's current job names at `+26`. The fresh builder wrote the
    /// MAP's packets only, so a worker the world made after the map was loaded had no packet and
    /// its progress was lost: three cutters at work 0/0/25 came back 0/0/0 (the playtest's
    /// staffed mine read 4/5 -> 3/5). The writer now gives every figure the world holds worker
    /// data for the pool's next key and writes its packet (`rtssave::assign_worker_keys` +
    /// `patch_xdata`).
    #[test]
    fn a_free_games_first_save_keeps_its_workers_chains() {
        let Some((install, corpus)) = install() else {
            println!("skip: no install/corpus");
            return;
        };
        let dir = temp_dir("workers");
        let mut shell = free_game("Coop_08_light", install, corpus, dir.clone());
        // Six workers the world makes (the monument's own crew: owner 1, race 1, the worker
        // task), three of them sent to the nearest trees to cut.
        let (workers, trees, start) = {
            let game = shell.game.as_deref_mut().unwrap();
            let world = game.world_for_script();
            let start = world.map_start.unwrap_or_default();
            let mut workers = Vec::new();
            for i in 0..6u16 {
                let at = sf_game::Cell::new(start.x.saturating_add(i), start.y.saturating_add(2));
                let Some(slot) = world.free_slot() else {
                    break;
                };
                world.insert(
                    slot,
                    sf_game::Figure {
                        cell: at,
                        destination: at,
                        owner: play::HERO_OWNER,
                        race: 1,
                        unit_id: 0,
                        level: 1,
                        scale: 100,
                        job: sf_game::job::JobRecord {
                            task: sf_game::rts::task::WORKER,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                );
                world.start_idle(slot);
                workers.push(slot);
            }
            let trees: Vec<u16> = {
                let mut near: Vec<(u16, u16)> = world
                    .rts
                    .objects
                    .resources
                    .iter()
                    .filter(|(_, o)| o.kind & 0xFF00 == 0x200)
                    .map(|(id, o)| (sf_game::buildings::engine_distance(o.cell, start), *id))
                    .collect();
                near.sort();
                near.into_iter().take(3).map(|(_, id)| id).collect()
            };
            for (worker, tree) in workers.iter().zip(&trees) {
                assert!(
                    world.order_gather(*worker, *tree),
                    "the worker walks to the tree"
                );
            }
            (workers, trees, start)
        };
        // They cut: the chain progress (work, phase) is in the x-data, not in the job record.
        for _ in 0..3000 {
            shell.tick();
            let cutting = shell
                .game
                .as_deref()
                .unwrap()
                .world_ref()
                .rts
                .workers
                .values()
                .any(|d| d.work > 0 || d.phase != 0);
            if cutting {
                break;
            }
        }
        let image = |shell: &Shell| {
            let world = shell.game.as_ref().unwrap().world_ref();
            (
                world.rts.workers.clone(),
                world
                    .figures()
                    .filter(|(_, f)| {
                        f.owner == play::HERO_OWNER && sf_game::rts::is_civilian(f.job.task)
                    })
                    .count(),
                workers
                    .iter()
                    .filter_map(|w| {
                        world
                            .figure(*w)
                            .map(|f| (*w, f.job.task, f.job.id, f.cell, f.good))
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let want = image(&shell);
        println!(
            "workers {} at {start:?}, trees {trees:?}; x-data before: {:?}",
            workers.len(),
            want.0
        );
        shell.quicksave().expect("the quicksave is written");
        assert!(shell.session.is_none(), "the first save: the fresh builder");
        shell.quickload().expect("the quicksave loads");
        let got = image(&shell);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got.1, want.1, "the worker figures come back");
        assert_eq!(
            got.0, want.0,
            "the worker x-data (the chain's progress) is the one that saved"
        );
        assert_eq!(got.2, want.2, "the workers' jobs are the ones that saved");
    }

    /// The object rows a save carries: every row of the world's object table (the writer walks
    /// the table as the engine's 0x0071DB20 does; a row leaves it only with the object's
    /// teardown 0x006BFC50, which the sim runs in the world - `World::cut_down`).
    fn live_objects(world: &sf_game::World) -> Vec<(u16, u16)> {
        world.map_objects.iter().map(|o| (o.id, o.kind)).collect()
    }

    /// A short, stable digest of a value's `Debug` picture, for the parts whose full text is too
    /// long to print (the hero catalogue, the spell catalogue, every chest's items).
    fn digest<T: std::fmt::Debug>(v: &T) -> String {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        format!("{v:?}").hash(&mut h);
        format!("{:016x}", h.finish())
    }

    /// A short, comparable picture of the world's dynamic state, as the item lists it: figures,
    /// buildings and everything a save carries that the world holds.
    fn picture_diff(want: &[(String, String)], got: &[(String, String)]) -> Vec<String> {
        let short = |s: &str| {
            if s.chars().count() <= 800 {
                s.to_string()
            } else {
                let head: String = s.chars().take(80).collect();
                format!("<{} chars: {head}...>", s.chars().count())
            }
        };
        want.iter()
            .zip(got)
            .filter(|((_, a), (_, b))| a != b)
            .map(|((k, a), (_, b))| format!("{k}: {} against {}", short(a), short(b)))
            .collect()
    }

    /// The workers a free game's first save keeps, in every state the world has: cutters mid-
    /// stroke (the chain progress lives in the x-data, not the job record), one walking to its
    /// tree, one idle, and the computer seat's own crew (produced by its monument, inside its
    /// buildings), beside the world's chests, map start, claimed monuments, hero records, seats
    /// and clan goals. F5 once (the fresh builder's file) then F9 must give that world back.
    #[test]
    fn a_free_games_first_save_is_the_world_that_never_left() {
        let Some((install, corpus)) = install() else {
            println!("skip: no install/corpus");
            return;
        };
        let dir = temp_dir("first-world");
        let mut shell = free_game("Coop_08_light", install, corpus, dir.clone());
        // The seat has built and produced for a while (its own crew is on the map), then the
        // player's crew works: three cutters, one walker, one idle.
        tick(&mut shell, 2000);
        let planned = shell.game.as_ref().unwrap().world_ref().tick;
        let (workers, trees) = {
            let game = shell.game.as_deref_mut().unwrap();
            let world = game.world_for_script();
            let start = world.map_start.unwrap_or_default();
            let mut workers = Vec::new();
            for i in 0..5u16 {
                let at = sf_game::Cell::new(start.x.saturating_add(i), start.y.saturating_add(2));
                let Some(slot) = world.free_slot() else {
                    break;
                };
                world.insert(
                    slot,
                    sf_game::Figure {
                        cell: at,
                        destination: at,
                        owner: play::HERO_OWNER,
                        race: 1,
                        unit_id: 0,
                        level: 1,
                        scale: 100,
                        job: sf_game::job::JobRecord {
                            task: sf_game::rts::task::WORKER,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                );
                world.start_idle(slot);
                workers.push(slot);
            }
            let trees: Vec<u16> = {
                let mut near: Vec<(u16, u16)> = world
                    .rts
                    .objects
                    .resources
                    .iter()
                    .filter(|(_, o)| o.kind & 0xFF00 == 0x200)
                    .map(|(id, o)| (sf_game::buildings::engine_distance(o.cell, start), *id))
                    .collect();
                near.sort();
                near.into_iter().take(3).map(|(_, id)| id).collect()
            };
            // Three cut; the fourth walks to a far tree (its chain has not begun); the fifth is
            // idle. All five are the world's own figures with the jobs a gather order sets.
            for (n, (worker, tree)) in workers.iter().zip(&trees).enumerate() {
                if n < 3 {
                    assert!(
                        world.order_gather(*worker, *tree),
                        "the worker walks to the tree"
                    );
                } else if n == 3 {
                    if let Some(far) = trees.last().copied() {
                        let _ = world.order_gather(*worker, far);
                    }
                }
            }
            (workers, trees)
        };
        assert_eq!(
            workers.len(),
            5,
            "the crew the monument's owner starts with"
        );
        // The chains run: a cutter mid-stroke, the seat's own crew at work.
        tick(&mut shell, 1200);
        let want = counts(shell.game.as_ref().unwrap().world_ref());
        let want_objects: Vec<(u16, u16)> = shell
            .game
            .as_ref()
            .unwrap()
            .world_ref()
            .map_objects
            .iter()
            .map(|o| (o.id, o.kind))
            .collect();

        let cutting = shell
            .game
            .as_ref()
            .unwrap()
            .world_ref()
            .rts
            .workers
            .values()
            .filter(|d| d.work > 0 || d.phase != 0)
            .count();
        assert!(
            cutting > 0,
            "a cutter is mid-stroke at tick {planned}, so the x-data is not empty"
        );
        // The first save of a game that was never loaded is the fresh builder's whole file.
        shell.quicksave().expect("the quicksave is written");
        assert!(shell.session.is_none(), "the first save: the fresh builder");
        shell.quickload().expect("the quicksave loads");
        let got = counts(shell.game.as_ref().unwrap().world_ref());
        let differ = picture_diff(&want, &got);
        let got_objects: Vec<(u16, u16)> = shell
            .game
            .as_ref()
            .unwrap()
            .world_ref()
            .map_objects
            .iter()
            .map(|o| (o.id, o.kind))
            .collect();
        let missing: Vec<(u16, u16)> = want_objects
            .iter()
            .filter(|o| !got_objects.contains(o))
            .copied()
            .collect();
        // Every row the world holds is written (the writer walks the object table, as the
        // engine's 0x0071DB20 does) and comes back: a cut tree's row was freed by the sim with
        // the object's teardown (0x006BFC50), so it is not in `want_objects` either.
        assert!(
            missing.is_empty(),
            "the load lost object rows the world holds: {missing:?}"
        );
        assert!(
            differ.is_empty(),
            "the first save at tick {} against the world at {planned}, the parts that differ: \
             {}; object rows the load lost: {missing:?}",
            shell.game.as_ref().unwrap().world_ref().tick,
            differ.join("; ")
        );
        let _ = trees;

        // And the seat goes on playing (owner report: after the first save and a load the seat
        // stood still): from the reloaded save, 3000 ticks must give the world that never left -
        // the same `sync_report` parts and the same commands per kind. (How many commands the
        // seat sends is the world's; that the two paths agree is this item's claim.)
        let baseline = seen(&shell);
        let held = shell.game.as_ref().unwrap().world_ref().sync_report();
        let live_counts = counts(shell.game.as_ref().unwrap().world_ref());
        tick(&mut shell, 3000);
        let stayed = seen(&shell);
        let stayed_report = shell.game.as_ref().unwrap().world_ref().sync_report();
        let stayed_cmds = commands_since(&stayed.by_kind, &baseline.by_kind);
        assert!(
            stayed.steps > baseline.steps,
            "the seat looked in the 3000 ticks the world stayed"
        );
        shell.quickload().expect("the quicksave loads again");
        let loaded = seen(&shell);
        let back = shell.game.as_ref().unwrap().world_ref().sync_report();
        let at_load = parts(&held, &back);
        assert!(
            at_load.is_empty(),
            "the reloaded world at tick {} against the saved tick {planned}: [{}] {}",
            back.tick,
            at_load.join(", "),
            diff_text(
                &live_counts,
                &counts(shell.game.as_ref().unwrap().world_ref())
            )
        );
        assert_eq!(
            loaded.brain, baseline.brain,
            "the loaded seat's brain is the one that saved"
        );
        tick(&mut shell, 3000);
        let after = seen(&shell);
        let after_report = shell.game.as_ref().unwrap().world_ref().sync_report();
        let loaded_cmds = commands_since(&after.by_kind, &loaded.by_kind);
        let differ = parts(&stayed_report, &after_report);
        let message = format!(
            "the seat at tick {} against the world that never left: parts [{}]; commands {:?} \
             against {:?}; {}/{} against {}/{} sent/refused",
            after_report.tick,
            differ.join(", "),
            loaded_cmds,
            stayed_cmds,
            after.commands,
            after.refused,
            stayed.commands,
            stayed.refused
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert!(differ.is_empty(), "{message}");
        assert_eq!(loaded_cmds, stayed_cmds, "{message}");
    }

    /// The AI chunk of a free game (item 3, SAVE-01-T23): the Coop scripts put every camp clan
    /// on goal 7, whose record the reader used to refuse, which dropped the whole `0x31` chunk -
    /// every clan, every sight list and the seats it names - on every free-game load.
    #[test]
    fn a_free_games_ai_chunk_is_read() {
        let Some((install, corpus)) = install() else {
            println!("skip: no install/corpus");
            return;
        };
        let dir = temp_dir("ai-chunk");
        let mut shell = free_game("Coop_08_light", install, corpus, dir.clone());
        tick(&mut shell, 200);
        let want = {
            let world = shell.game.as_ref().unwrap().world_ref();
            (
                world.ai.clans.keys().copied().collect::<Vec<u8>>(),
                world.ai.sight.seen.len(),
                world.ai.clans.len(),
            )
        };
        assert!(
            want.2 > 0 && want.1 > 0,
            "the Coop scripts give the world clans and sight lists ({want:?})"
        );
        shell.quicksave().expect("the first quicksave");
        shell.quickload().expect("the quicksave loads");
        let session = shell.session.as_ref().expect("a loaded game");
        assert!(
            session.ai().decoded(),
            "the save's AI chunk is read: {:?}",
            session.ai().note
        );
        let world = shell.game.as_ref().unwrap().world_ref();
        assert_eq!(
            world.ai.clans.keys().copied().collect::<Vec<u8>>(),
            want.0,
            "the clans of the chunk are the ones that saved"
        );
        assert_eq!(
            (world.ai.sight.seen.len(), world.ai.clans.len()),
            (want.1, want.2),
            "the sight lists and the clan count are the ones that saved"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// O4-1 (SAVE-01-T50, ours): the control groups survive a quicksave and F9, on the fresh
    /// builder's first file and on a loaded game's own write; a record that is not ours loads empty.
    #[test]
    fn control_groups_survive_quicksave_and_quickload() {
        let Some((install, corpus)) = install() else {
            println!("skip: no install/corpus");
            return;
        };
        let dir = temp_dir("ctrl-groups");
        let mut shell = free_game("Coop_08_light", install, corpus, dir.clone());
        tick(&mut shell, 50);
        let (hero, mate) = {
            let game = shell.game.as_mut().unwrap();
            let hero = game.hero();
            let owner = game.world_ref().figure(hero).map(|f| f.owner).unwrap();
            let mate = game
                .world_ref()
                .figures()
                .find(|(i, f)| *i != hero && f.owner == owner && !f.is_free())
                .map(|(i, _)| i);
            // Ctrl+1 stores the hero, Ctrl+3 the hero and a second figure (the tab click).
            game.select(Some(hero));
            game.control_group_click(0, true);
            if let Some(m) = mate {
                game.select_many(vec![hero, m]);
                game.control_group_click(2, true);
            }
            (hero, mate)
        };
        let want: Vec<Vec<u16>> = (0..6)
            .map(|s| shell.game.as_ref().unwrap().control_group(s).to_vec())
            .collect();
        let want_selection = shell.game.as_ref().unwrap().selection().to_vec();
        assert_eq!(
            want.first(),
            Some(&vec![hero]),
            "the first group holds the hero"
        );
        // Start over from an empty set, so the load is what puts them back.
        shell.quicksave().expect("the first quicksave");
        shell
            .game
            .as_mut()
            .unwrap()
            .restore_control_groups(vec![Vec::new(); 6]);
        assert!(shell.game.as_ref().unwrap().control_group(0).is_empty());
        shell.quickload().expect("the quicksave loads");
        let got = |shell: &Shell| -> Vec<Vec<u16>> {
            (0..6)
                .map(|s| shell.game.as_ref().unwrap().control_group(s).to_vec())
                .collect()
        };
        assert_eq!(got(&shell), want, "the fresh save's groups come back");
        assert_eq!(
            shell.game.as_ref().unwrap().selection(),
            want_selection.as_slice(),
            "the engine chunk's selection comes back too"
        );
        let _ = mate;
        // The next save is the loaded game's own write.
        assert!(shell.game.is_some());
        shell
            .game
            .as_mut()
            .unwrap()
            .restore_control_groups(vec![Vec::new(); 6]);
        shell
            .game
            .as_mut()
            .unwrap()
            .restore_control_groups(want.clone());
        shell.quicksave().expect("the second quicksave");
        assert!(shell.session.is_some(), "a loaded game saves its own world");
        shell
            .game
            .as_mut()
            .unwrap()
            .restore_control_groups(vec![Vec::new(); 6]);
        shell.quickload().expect("the second quicksave loads");
        assert_eq!(
            got(&shell),
            want,
            "the loaded game's own save keeps them too"
        );
        // A record of another version, or cut short, is no groups.
        assert!(decode_control_groups(&[]).is_none());
        assert!(decode_control_groups(&[2, 0, 0]).is_none());
        assert!(decode_control_groups(&[1, 5, 0, 1]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_free_games_seat_continues_the_match_a_quicksave_records() {
        let Some((install, corpus)) = install() else {
            println!("skip: no install/corpus");
            return;
        };
        let dir = temp_dir("seat");
        let mut shell = free_game("Coop_08_light", install, corpus, dir.clone());
        let saved_tick = plan(&mut shell);
        let before = seen(&shell);
        assert!(before.commands > 0, "the seat acted before the save");

        // The first save of a game that has never been loaded is the fresh builder's file, which
        // writes the world out of the map. That file loses parts of a FREE game's world a
        // campaign's start does not have (`target\briefs\WP-final-fix5.md` lane `aisave-final`
        // item 2; the same file drops worker x-data). The seat's record is independent of that:
        // the first save carries it too, and the load's seat is the seat that saved, not the
        // empty brain the loader makes.
        shell.quicksave().expect("the quicksave is written");
        assert!(
            shell.session.is_none(),
            "the game was never loaded: the fresh builder wrote the file"
        );
        shell.quickload().expect("the quicksave loads");
        let fresh = seen(&shell);
        assert_eq!(
            fresh.brain, before.brain,
            "the fresh save's seat record is the seat that saved (tick {saved_tick})"
        );

        // From here the game carries a session: this save is the world's own write, and the whole
        // world it writes comes back. This is the seat the player saves in a running free game
        // (F5 after any load, and every save of the session).
        let held_tick = shell.game.as_ref().unwrap().world_ref().tick;
        let want = shell.game.as_ref().unwrap().world_ref().sync_report();
        let baseline = seen(&shell);
        let live_counts = counts(shell.game.as_ref().unwrap().world_ref());
        shell.quicksave().expect("the quicksave is written");
        assert!(shell.session.is_some(), "a loaded game saves its own world");

        // F5, then play on: this world never leaves.
        tick(&mut shell, 600);
        let stayed = seen(&shell);
        let stayed_report = shell.game.as_ref().unwrap().world_ref().sync_report();
        let stayed_cmds = commands_since(&stayed.by_kind, &baseline.by_kind);
        assert!(
            stayed.steps > baseline.steps,
            "the seat looked in the 600 ticks the world stayed"
        );
        assert!(
            stayed.brain != baseline.brain,
            "the 600 ticks moved the seat's own state, so the comparison below is not vacuous"
        );

        // F9: the same tick comes back with the seat's own state.
        shell.quickload().expect("the quicksave loads");
        let loaded = seen(&shell);
        let got = shell.game.as_ref().unwrap().world_ref().sync_report();
        let at_load = parts(&want, &got);
        assert!(
            at_load.is_empty(),
            "the loaded world at tick {} against the saved tick {held_tick}: [{}] {}",
            got.tick,
            at_load.join(", "),
            diff_text(
                &live_counts,
                &counts(shell.game.as_ref().unwrap().world_ref())
            )
        );
        assert_eq!(
            loaded.brain, baseline.brain,
            "the loaded seat's brain is the one that never left"
        );

        tick(&mut shell, 600);
        let after = seen(&shell);
        let after_report = shell.game.as_ref().unwrap().world_ref().sync_report();
        let loaded_cmds = commands_since(&after.by_kind, &loaded.by_kind);
        let differ = parts(&stayed_report, &after_report);
        let message = format!(
            "the seat at tick {} against the world that never left: parts [{}]; commands {:?} \
             against {:?}; {}/{} against {}/{} sent/refused",
            after_report.tick,
            differ.join(", "),
            loaded_cmds,
            stayed_cmds,
            after.commands,
            after.refused,
            stayed.commands,
            stayed.refused
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert!(differ.is_empty(), "{message}");
        assert_eq!(loaded_cmds, stayed_cmds, "{message}");
        assert_eq!(
            after.brain, stayed.brain,
            "the seat that was loaded decided as the one that never left: {message}"
        );
        assert!(
            after.commands.saturating_sub(loaded.commands)
                == stayed.commands.saturating_sub(baseline.commands),
            "{message}"
        );
        assert_eq!(
            after.steps.saturating_sub(loaded.steps),
            stayed.steps.saturating_sub(baseline.steps),
            "the seat looked as often as it would have: {message}"
        );
    }
}

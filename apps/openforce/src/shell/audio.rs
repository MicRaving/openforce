// SPDX-License-Identifier: GPL-3.0-or-later
//! The shell's sound: the music, the fight sounds and the dialog voices.

use super::*;
use sf_sound::variety::step_cue;
use std::collections::BTreeSet;

/// Read a script of the install: the packed install's `base.ofpak` and any loose `script/` file,
/// the loose one last so it wins (its declarative text shadows the pak's compiled copy). The
/// retail install keeps `SndEnvSounds.lua`, `SndTracks.lua` and most of `script/` **inside the
/// paks**; a packed install has no `pak/` folder, so a plain `std::fs` read finds nothing.
///
/// One resolver for every layout: a run over the unpacked corpus (`corpus` set) reads the corpus'
/// own `script/` folder, an install reads its base data and then its loose `script/` folder - both
/// through a [`Vfs`](sf_io::vfs::Vfs), never a direct file read, so the read audit sees the lookup
/// and a name the mounts do not hold is a miss, not a second guess.
fn read_install_script(install: &Path, corpus: Option<&Path>, name: &str) -> Option<Vec<u8>> {
    let mut vfs = sf_io::vfs::Vfs::new();
    match corpus {
        Some(root) => {
            vfs.add_directory("script", &root.join("script")).ok()?;
        }
        None => {
            let _ = sf_assets::gamedata::mount_install_base(&mut vfs, install, "");
            let _ = vfs.add_directory("script", &crate::install::script_dir(install));
        }
    }
    vfs.read_virtual(&format!("script/{name}")).ok()
}

/// The map name the music script keys its tables by: `SndSetAvatarPosition`'s first argument
/// (SOUND-01-28), the retail path `map\<folder>\<file>.map` a save's game info also carries.
/// The script lowercases it for the plain-track table (`strlower(desc.Map)`) and uses it as
/// written for the location regions, which `SndTracks.lua` spells `map\Campaign\...`; the
/// retail spelling keeps the folders the install has (`campaign`, `lan`, `lanfreegame`, ...)
/// and the file's own case, so a free-game or LAN map finds its rows instead of being
/// mistaken for a campaign map named after its file.
fn map_music_key(map: &Path) -> String {
    retail_map_path(map)
}

impl Shell {
    /// The map's terrain ambience: the `SndEnvSounds.lua` category the ground under most of the
    /// map's land cells carries, and how many `AttachSound` rows that category has ready.
    ///
    /// The category is for the probe and the seed; the rows of every category go to the nodes: the
    /// engine's emitter is a terrain tile holding its landscape category
    /// (`SOUND-01-9`), which is the same `AttachTexture` chain. OURS: the engine's zones are per
    /// region; this is the map's most common landscape category.
    pub(super) fn map_ambience(
        &self,
        doc: Option<&sf_map::MapDocument>,
        world: &sf_game::World,
    ) -> Option<MapAmbience> {
        let doc = doc?;
        // The `SndEnvSounds.lua` categories live inside the paks on a retail install (a packed
        // install has `base.ofpak` instead of `pak/`), so read it through the install's mounts.
        let script = read_install_script(
            &self.options.install,
            self.options.corpus.as_deref(),
            "SndEnvSounds.lua",
        )?;
        // The script is declarative text in a corpus and a compiled chunk inside the paks (a
        // retail or packed install): `EnvScript` reads both.
        let env = sf_sound::ambience::EnvScript::parse(&script);
        let categories = env.textures;
        let numbers: Vec<u8> = doc
            .chunks_with(4)
            .into_iter()
            .next()?
            .payload
            .iter()
            .take(63)
            .copied()
            .collect();
        let side = world.grid.size();
        // Sum the ground's weight per **category** for the pick the probe uses,
        // and per **landscape number** for the one-shot nodes: the engine's terrain map holds one
        // sound block per landscape, so several landscapes that attach to one category (numbers
        // 2, 3, 4, 5, 6, 15, 22 are all `grass`) roll once each (SOUND-01-42).
        let mut counts: BTreeMap<String, u32> = BTreeMap::new();
        let mut landscapes: BTreeMap<u16, (String, u32)> = BTreeMap::new();
        for y in (0..side).step_by(4) {
            for x in (0..side).step_by(4) {
                let cell = sf_game::Cell::new(x, y);
                if world.grid.flags(cell) & sf_game::map::cell_flags::WATER != 0 {
                    continue;
                }
                let state = world.grid.cell(cell)?;
                let mix = sf_render::terrain_blend::tile_mix(
                    state.tile,
                    &world.grid.tile(state.tile).bytes,
                    &numbers,
                );
                for (ground, weight) in mix {
                    if let sf_render::terrain_blend::Ground::Landscape(n) = ground {
                        if let Some(category) = categories.get(&u16::from(n)) {
                            *counts.entry(category.clone()).or_default() += (weight * 100.0) as u32;
                            let entry = landscapes
                                .entry(u16::from(n))
                                .or_insert_with(|| (category.clone(), 0));
                            entry.1 += (weight * 100.0) as u32;
                        }
                    }
                }
            }
        }
        // The heaviest category; a tie goes to the alphabetically first, so the pick is stable.
        let mut sorted: Vec<(String, u32)> = counts.into_iter().collect();
        sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let (category, _) = sorted.first()?.clone();
        // How many rows the category has ready (the script's own `AttachSound` rows; a commented
        // row is not one, `attach_sounds` skips comments).
        let rows = env.sounds.iter().filter(|s| s.category == category).count() as u32;
        // The terrain table of the frame's sound counts (SOUND-01-59): the texture slots each
        // tile entry names and chunk 4's slot -> landscape number table.
        let slots = sf_sound::ambience::TerrainSlots::new(&numbers, |t| world.grid.tile(t).bytes);
        // Keep the heaviest categories for the probe: the weight table is how the pick is checked
        // (the script's own labels are deliberately arbitrary - `064_grassD` is `desert`).
        sorted.truncate(8);
        Some(MapAmbience {
            category,
            rows,
            weights: sorted,
            nodes: landscapes
                .into_iter()
                .map(|(n, (c, w))| (n, c, w))
                .collect(),
            sounds: env.sounds,
            slots,
        })
    }

    /// Whether the varied sounds are on (ours, SOUND-01-47..-52).
    fn varied(&self) -> bool {
        sf_ui::options_sound::enabled(&self.settings)
    }

    /// Read `DrwSound.lua`'s cue table for planning, without a mixer (`--no-audio` scenarios
    /// still log the cues the hooks ask for).
    pub(super) fn load_battle_cues(&mut self) {
        // The file is the install's own and does not change: read it once, not on every visit
        // to the menu (the window thread's Back paid the read and the parse each time).
        if self.battle_cues_read {
            return;
        }
        self.battle_cues_read = true;
        // The declarative cue table is a loose file; the pak's compiled copy is the fallback.
        let bytes = read_install_script(
            &self.options.install,
            self.options.corpus.as_deref(),
            "DrwSound.lua",
        );
        if let Some(bytes) = bytes {
            self.battle_cues = self.cue_table_of(&bytes);
        }
        // The varied sounds' cues are part of the same table when their recordings are present
        // (SOUND-01-47..-52). A run without a mixer (`--no-audio`, scenarios) never calls
        // `start_sound`, so the table is completed here from the folders that run mounts: the
        // log must still name the cue a hook asks for (e.g. `of_walk_snow`).
        let install = self.options.install.clone();
        let corpus = self.options.corpus.clone();
        let extra = sf_assets::GamedataDir::resolve().map(|g| g.root().join("audio_extra"));
        let present = |file: &str| {
            let rel = format!("sound/{file}.wav");
            extra.as_ref().is_some_and(|dir| dir.join(&rel).is_file())
                || corpus
                    .as_ref()
                    .is_some_and(|root| root.join(&rel).is_file())
                || install.join(&rel).is_file()
        };
        sf_sound::variety::add_cues(&mut self.battle_cues, &present);
    }

    /// The cue table of `DrwSound.lua`'s bytes. The declarative copy (the install's loose
    /// `script/DrwSound.lua`, a corpus) parses; the paks hold it compiled, which the text reader
    /// cannot read - an empty table says so once instead of leaving every cue silent unexplained.
    fn cue_table_of(&mut self, bytes: &[u8]) -> CueTable {
        let table = CueTable::from_script(&String::from_utf8_lossy(bytes));
        if table.is_empty() {
            // A compiled Lua chunk starts with ESC "Lua".
            let compiled = bytes.starts_with(b"\x1bLua");
            self.note(format!(
                "sound: script/DrwSound.lua gave no cues ({}): the effect and fight sounds are silent \
                 until the install's loose declarative copy is present",
                if compiled {
                    "this copy is compiled"
                } else {
                    "no cue table in it"
                }
            ));
        }
        table
    }

    /// The sound system over the corpus (or the install): the stream library is read from the
    /// loose script tree and the install's paks. A retail install ships `script/SndTracks.lua` and
    /// `script/SndTrackTransitions.lua` only **inside the paks** (its `script/` folder carries
    /// just `DrwFiles.lua` and `DrwSound.lua`), so the paks are mounted before the library is
    /// read; a corpus (the unpacked tree) holds the loose source already. The loose `script/`
    /// folder is mounted after the paks so its declarative `DrwSound.lua` wins over the pak's
    /// compiled copy (a later mount overrides a key).
    pub(super) fn start_sound(&mut self) -> Option<SoundSystem> {
        let install = self.options.install.clone();
        let corpus = self.options.corpus.clone();
        let mut vfs = sf_io::vfs::Vfs::new();
        if corpus.is_none() {
            // The base paks, or a packed install's `base.ofpak`: the sound effects that stay
            // WAV/MP3, the stream library's `script/SndTracks.lua` (the retail install ships it
            // only inside the paks) and the speech tags all come from there.
            match sf_assets::gamedata::mount_install_base(&mut vfs, &install, "") {
                Ok(_) => {}
                Err(e) => self.note(format!("sound: cannot mount the base data: {e}")),
            }
        }
        let mounted = match &corpus {
            Some(root) => vfs.add_directory("", root).map(|_| ()),
            None => vfs
                .add_directory("script", &crate::install::script_dir(&install))
                .map(|_| ()),
        };
        if let Err(e) = mounted {
            self.note(format!("no sound: cannot mount the script tree: {e}"));
            return None;
        }
        // The extra recordings of the varied sounds (ours, SOUND-01-47): a folder of their own beside
        // the converted audio, so they lie next to a packed `audio.ofpak` without hiding it.
        if let Some(gamedata) = sf_assets::GamedataDir::resolve() {
            let dir = gamedata.root().join("audio_extra");
            if dir.join("sound").is_dir() {
                match vfs.add_directory("", &dir) {
                    Ok(_) => self.note(format!("sound: extra recordings from {}", dir.display())),
                    Err(e) => self.note(format!("sound: cannot mount {}: {e}", dir.display())),
                }
            }
        }
        // The mods mount after the base paks and the loose script tree, so a mod's
        // `script/SndTracks.lua`, `script/DrwSound.lua` or `sound/` file shadows the base copy
        // (`docs/MODS.md` §4: the later mount wins). A run without mods mounts nothing.
        let mods = sf_mod::ModSet::resolve(&sf_mod::mods_root(&install));
        for note in mods.mount(&mut vfs) {
            self.note(format!("sound: {note}"));
        }
        let library = match load_stream_library(&vfs, sf_audio::ScriptFlags::platinum()) {
            Ok(library) => library,
            Err(e) => {
                self.note(format!("no music: {e}"));
                return None;
            }
        };
        self.note(format!(
            "music library: {} tracks, {} types",
            library.track_count(),
            library.type_count()
        ));
        // The loose script is the declarative source of the cues (the paks hold it compiled).
        match vfs.read_virtual("script/drwsound.lua") {
            Ok(text) => {
                self.battle_cues = self.cue_table_of(&text);
            }
            Err(e) => self.note(format!("no fighting sounds: {e}")),
        }
        // The setup's converted sounds (`<gamedata>/audio/sound/...opus`) mount last, so a cue
        // resolves to its `.opus` twin when one exists and to the original MP3 otherwise.
        if let Some(gamedata) = sf_assets::GamedataDir::resolve() {
            let dir = gamedata.root().join("audio");
            if dir.join("sound").is_dir() {
                match vfs.add_directory("", &dir) {
                    Ok(_) => self.note(format!(
                        "sound: converted Opus files from {}",
                        dir.display()
                    )),
                    Err(e) => self.note(format!("sound: cannot mount {}: {e}", dir.display())),
                }
            } else if let Some(mounted) =
                // The installer's "Pack data folders" turned `audio/` into `audio.ofpak`: the
                // same files, mounted at the same place (base data, below the mods).
                sf_assets::gamedata::mount_folder_pack(
                    &mut vfs, &gamedata, "audio", "",
                )
            {
                match mounted {
                    Ok(_) => self.note(format!(
                        "sound: converted Opus files from {}",
                        gamedata.folder_pack_path("audio").display()
                    )),
                    Err(e) => self.note(format!("sound: cannot mount the audio pack: {e}")),
                }
            }
        }
        // The enabled mods', the variant's and the campaign's converted audio mount over the base
        // audio, the later layer winning, so one cue plays the mod's track while it is on and the
        // base one once it is off (the one resolver, MOD-02-40).
        for note in mods.mount_audio(&mut vfs) {
            self.note(format!("sound: {note}"));
        }
        // The cues of the varied sounds (ours, `sf_sound::variety`); a missing recording leaves
        // the shipped sound.
        sf_sound::variety::add_cues(&mut self.battle_cues, &|file| {
            vfs.resolve_probe(&format!("sound/{file}.wav")).is_some()
        });
        // Remember the shipped fight tracks before the library moves into the sound system, so
        // the music director can ask for them from the combat status (SndSetCombatStatus). The
        // script's `random` is seeded from the clock; a run without a device repeats its picks.
        let seed = match self.options.audio {
            AudioMode::Device => std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
            _ => 0,
        };
        self.fight_music = sf_sound::variety::FightMusic::new(&library, seed);
        // The message clips the mount carries, for the mod voices' clip check (SOUND-01-MODS):
        // read here, once, while the mount is in hand; the game is handed the set when it runs.
        self.speech_bank = Some(speech_message_stems(&vfs));
        let config = SoundConfig::default();
        let loader = Box::new(VfsLoader::new(vfs));
        let result = match self.options.audio {
            AudioMode::Device => SoundSystem::with_device(config, loader, library),
            _ => SoundSystem::offline(config, loader, library),
        };
        match result {
            Ok(sound) => Some(sound),
            Err(e) => {
                self.note(format!("no sound: {e}"));
                None
            }
        }
    }

    pub(super) fn set_game_music(&mut self, map: &Path) {
        // A new game starts with no ambience of the last one: its loop voices are stopped and
        // forgotten, so `reconcile_ambience` starts the new map's loops instead of finding the old
        // ones "already playing" (audio17).
        if let Some(sound) = self.sound.as_mut() {
            for (voice, _) in std::mem::take(&mut self.ambient_voices).into_values() {
                sound.stop(voice);
            }
        }
        // The time of day goes in at once: a game loaded at night starts with the night's piece.
        // Moments of the game before the first look (none in practice) stay queued in it.
        let platform_time = self.game.as_deref().map_or(0.5, Game::time_of_day);
        if let Some(sound) = self.sound.as_mut() {
            sound.set_standard_camera(true);
            sound.set_music_state(MusicState {
                game_running: true,
                map: Some(map_music_key(map)),
                platform_time,
                ..MusicState::default()
            });
            sound.push_music_event(MusicEvent::PlatformEntered);
        }
    }

    /// The track id the fight music asks for, from the combat status and the shipped library
    /// (SOUND-01-52).
    fn follow_fight(&mut self) -> Option<u32> {
        let fight = self.game.as_deref().and_then(Game::combat_music);
        let battle = fight.map(|m| m == sf_game::ai::CombatMusic::Battle);
        let varied = self.varied();
        self.fight_music.follow(battle, varied)
    }

    /// Play the sounds this tick asked for: the fight's cues (SOUND-01-1..-4), the world's work,
    /// footsteps and spells, the UI's samples and the map's ambience loops (SOUND-01-5..-9).
    pub(super) fn fight_audio(&mut self) {
        let Some((battle, world, ui, voices, loops)) = self.game.as_deref_mut().map(|game| {
            let battle = game.take_battle_cues();
            let world = game.take_world_cues();
            let mut ui = game.take_world_ui_sounds();
            let voices = game.take_world_voices();
            if let Some(state) = game.ui_mut() {
                ui.extend(state.take_sounds());
            }
            let loops = game.ambient_loops();
            (battle, world, ui, voices, loops)
        }) else {
            return;
        };
        // The spoken message clips the mount carried, read once when the sound started: a mod
        // voice line checks its clip against this list (SOUND-01-MODS), so a figure whose set the
        // install does not carry is silent instead of logged as having spoken.
        if let Some(game) = self.game.as_deref_mut() {
            if !game.has_speech_bank() {
                if let Some(bank) = self.speech_bank.as_ref() {
                    game.set_speech_bank(bank.clone());
                }
            }
        }
        // Fight music: the combat status the sim derived (SndSetCombatStatus, AI-01-16).
        let wanted = self.follow_fight();
        // The music's other inputs: the time of day, the avatar's death, and the moments the
        // openers wait for (SOUND-01-53).
        let facts = self.game.as_deref_mut().map(Game::take_music_facts);
        if let (Some(sound), Some((time, dead, events))) = (self.sound.as_mut(), facts) {
            let state = sound.music_state_mut();
            state.combat_track = wanted;
            state.platform_time = time;
            state.avatar_dead = dead;
            for event in events {
                sound.push_music_event(event);
            }
        }
        // Region music: the avatar's cell, fed every tick as `CAppSound::Trigger` calls
        // `SndSetAvatarPosition(map, x, y)` per frame (0x005BCEA0, SOUND-01-28), so the
        // director can play the location region the avatar stands in. The map name is the
        // one `set_game_music` put in the state. (The same engine call also copies the
        // avatar's FEMALE flag bit into its speech-bank field +0x194 for the speech player
        // 0x005BEAC0; that bank selection is `dialog_audio`'s, below, and no "inside" bit
        // reaches the music.)
        let avatar_cell = self.game.as_deref().and_then(Game::avatar_cell);
        if let (Some(sound), Some(cell)) = (self.sound.as_mut(), avatar_cell) {
            sound.set_avatar_position(i32::from(cell.x), i32::from(cell.y));
        }
        if crate::perf_probe::profiling() && world.len() + battle.len() >= 8 {
            // A burst of cues in one tick (PERF-01-FIRST-61): what it is made of.
            let mut counts: BTreeMap<String, u32> = BTreeMap::new();
            for cue in &world {
                let key = match &cue.sfx {
                    crate::play::WorldSfx::Work(_) => "work".to_string(),
                    crate::play::WorldSfx::Ambience { cue, .. } => format!("ambience:{cue}"),
                    crate::play::WorldSfx::Arrow => "arrow".to_string(),
                    crate::play::WorldSfx::Step { .. } => "step".to_string(),
                    crate::play::WorldSfx::FigureIdle { cue } => format!("idle:{cue}"),
                    crate::play::WorldSfx::Effect { cue } => format!("effect:{cue}"),
                };
                *counts.entry(key).or_insert(0) += 1;
            }
            eprintln!(
                "profile: cue burst: {} world, {} battle: {counts:?}",
                world.len(),
                battle.len()
            );
        }
        let varied = self.varied();
        // What the hooks ask for, recorded even without a mixer (the scenario log reads this).
        let mut planned: Vec<String> = Vec::new();
        for (cue, model) in &battle {
            if let Some(name) = battle_cue_name(cue, model, &self.battle_cues, varied) {
                planned.push(name);
            }
        }
        for cue in &world {
            match &cue.sfx {
                crate::play::WorldSfx::Work(work) => planned.push(work.cue().to_string()),
                crate::play::WorldSfx::Ambience { cue, .. } => planned.push(cue.clone()),
                crate::play::WorldSfx::Arrow => {
                    planned.push(sf_sound::combat::arrow_shot_cue().to_string());
                }
                // A walk repeats one cue; the log counts steps instead of printing them.
                crate::play::WorldSfx::Step { avatar, ground } => {
                    let name = step_cue(&self.battle_cues, &cue.model, *avatar, *ground);
                    if let Some(name) = name {
                        self.steps_played = self.steps_played.saturating_add(1);
                        *self.step_cues.entry(name).or_insert(0) += 1;
                    }
                }
                crate::play::WorldSfx::FigureIdle { cue } => planned.push(cue.clone()),
                crate::play::WorldSfx::Effect { cue } => planned.push(cue.clone()),
            }
        }
        for cue in &ui {
            planned.push(cue.name().to_string());
        }
        // The mod voices' files are the speech bank's message clips (SOUND-01-MODS).
        for voice in &voices {
            planned.push(format!("speech_message:{}", voice.cue));
        }
        for loop_cue in &loops {
            planned.push(loop_cue.cue.clone());
        }
        for name in planned {
            self.record_sound(&name);
        }
        let mut errors: Vec<String> = Vec::new();
        {
            let Some(sound) = self.sound.as_mut() else {
                return;
            };
            for (cue, model) in battle {
                let Some(name) = battle_cue_name(&cue, &model, &self.battle_cues, varied) else {
                    continue;
                };
                // Game space is z up; the listener space is y up.
                let at = Vec3::new(cue.at[0], cue.at[2], cue.at[1]);
                match sound.play_battle(&self.battle_cues, &name, at) {
                    Ok(Some(_)) => {
                        if self.battle_played.len() < 256 {
                            self.battle_played.push(name);
                        }
                    }
                    Ok(None) => {}
                    Err(e) => errors.push(format!("{name}: {e}")),
                }
            }
            for cue in world {
                let at = Vec3::new(cue.at[0], cue.at[2], cue.at[1]);
                let result = match &cue.sfx {
                    crate::play::WorldSfx::Work(work) => sound
                        .play_work(&self.battle_cues, *work, at)
                        .map(|v| v.map(|_| work.cue().to_string())),
                    crate::play::WorldSfx::Ambience { cue, gain, pan } => sound
                        .play_env_one_shot(cue, *gain, *pan)
                        .map(|_| Some(cue.clone())),
                    crate::play::WorldSfx::Arrow => {
                        let name = sf_sound::combat::arrow_shot_cue();
                        sound
                            .play_battle(&self.battle_cues, name, at)
                            .map(|v| v.map(|_| name.to_string()))
                    }
                    crate::play::WorldSfx::Step { avatar, ground } => {
                        match step_cue(&self.battle_cues, &cue.model, *avatar, *ground) {
                            Some(name) => sound
                                .play_step(&self.battle_cues, &name, at)
                                .map(|v| v.map(|_| name)),
                            None => Ok(None),
                        }
                    }
                    crate::play::WorldSfx::FigureIdle { cue }
                    | crate::play::WorldSfx::Effect { cue } => sound
                        .play_script_cue(&self.battle_cues, cue, at, false)
                        .map(|v| v.map(|_| cue.clone())),
                };
                match result {
                    Ok(Some(_)) | Ok(None) => {}
                    Err(e) => errors.push(format!("{cue:?}: {e}")),
                }
            }
            for cue in ui {
                if let Err(e) = sound.play_ui(cue) {
                    errors.push(format!("{}: {e}", cue.name()));
                }
            }
            // The unit voice lines: the speech bank's message clips on the speech channel scale
            // (the same `VolumeSpeech` the dialog's lines take, UI-01-SETTINGS; SOUND-01-29).
            for voice in voices {
                if let Err(e) = sound.play_cue(CueKind::SpeechMessage, &voice.cue) {
                    errors.push(format!("speech_message {}: {e}", voice.cue));
                }
            }
            reconcile_ambience(&self.battle_cues, sound, &mut self.ambient_voices, &loops);
            for (kind, name) in sound.take_missing_cues() {
                errors.push(format!("{kind} '{name}' is not in the install"));
            }
        }
        for error in errors {
            self.report_sound_error(&error);
        }
    }

    /// Remember a played cue (bounded; the scenario log reads the last ones).
    fn record_sound(&mut self, name: &str) {
        if self.sounds_played.len() < 512 {
            self.sounds_played.push(name.to_string());
        }
    }

    /// Print a sound failure once by name.
    fn report_sound_error(&mut self, text: &str) {
        if self.sound_notes.insert(text.to_string()) {
            eprintln!("spellforce: note: sound {text}");
        }
    }

    /// Play the speech clips the dialog asks for, and tell it whether the current turn clip
    /// still plays (the turn lasts as long as the clip, DIALOG-01-06). Without a sound system, or
    /// for a clip that is missing, the dialog runs on its text-length timer.
    pub(super) fn dialog_audio(&mut self) {
        let Some(ui) = self.game.as_deref_mut().and_then(Game::ui_mut) else {
            return;
        };
        // faceF1-r41: the lines the speaking face follows (told to the game below).
        let mut face_cmds: Vec<(Option<(Speaker, String)>, bool)> = Vec::new();
        for cmd in ui.take_audio() {
            match cmd {
                DialogCmd::Speak { speaker, tag } => {
                    face_cmds.push((
                        Some((speaker, tag.clone())),
                        avatar_female(self.avatar.as_ref(), self.hero_look),
                    ));
                    if let (Some(sound), Some(old)) = (self.sound.as_mut(), self.voice.take()) {
                        sound.stop(old);
                    }
                    self.voice = None;
                    self.voice_pending = None;
                    let female = avatar_female(self.avatar.as_ref(), self.hero_look);
                    if let Some(sound) = self.sound.as_mut() {
                        sound.set_pc_female(female);
                        // The NPC lines are in the speech folder, the avatar lines in its voice
                        // bank (`sf_audio::CueKind::SpeechPc`).
                        let kind = match speaker {
                            Speaker::Npc => CueKind::Speech,
                            Speaker::Hero => CueKind::SpeechPc,
                        };
                        match sound.request_cue(kind, &tag) {
                            Ok(Some(id)) => {
                                self.voice = Some(id);
                            }
                            // Decoding on the cue thread: the voice starts in a later frame.
                            Ok(None) => self.voice_pending = Some(tag.clone()),
                            Err(e) => eprintln!("spellforce: note: no speech for '{tag}': {e}"),
                        }
                    }
                }
                DialogCmd::StopSpeech => {
                    face_cmds.push((None, false));
                    self.voice_pending = None;
                    if let (Some(sound), Some(old)) = (self.sound.as_mut(), self.voice.take()) {
                        sound.stop(old);
                    }
                }
                _ => {}
            }
        }
        let in_cutscene = ui.in_cutscene();
        self.info_audio(in_cutscene);
        let Some(ui) = self.game.as_deref_mut().and_then(Game::ui_mut) else {
            return;
        };
        if let Some(sound) = self.sound.as_mut() {
            if let Some((name, started)) = sound.poll_cue() {
                let info = self
                    .info_pending
                    .as_deref()
                    .is_some_and(|tag| tag.trim().eq_ignore_ascii_case(name.trim()));
                let wanted = self
                    .voice_pending
                    .as_deref()
                    .is_some_and(|tag| tag.trim().eq_ignore_ascii_case(name.trim()));
                if info {
                    self.info_pending = None;
                    match started {
                        Ok(id) => self.info_voice = Some(id),
                        Err(e) => eprintln!("spellforce: note: no speech for '{name}': {e}"),
                    }
                } else if !wanted {
                    // A line the dialog moved on from: its voice must not play.
                    if let Ok(id) = started {
                        sound.stop(id);
                    }
                } else if let Some(tag) = self.voice_pending.take() {
                    match started {
                        Ok(id) => {
                            self.voice = Some(id);
                        }
                        Err(e) => eprintln!("spellforce: note: no speech for '{tag}': {e}"),
                    }
                }
            }
        }
        let status = match (self.voice, self.sound.as_ref()) {
            _ if self.voice_pending.is_some() => VoiceStatus::Playing,
            (Some(id), Some(sound)) if sound.is_playing(id) => VoiceStatus::Playing,
            (Some(_), Some(_)) => VoiceStatus::Done,
            _ => VoiceStatus::Absent,
        };
        ui.set_voice(status);
        if let Some(game) = self.game.as_deref_mut() {
            for (line, female) in face_cmds {
                match line {
                    Some((speaker, tag)) => game.face_speak(speaker, &tag, female),
                    None => game.face_stop(),
                }
            }
        }
    }

    /// The speech of the tutorial's box (0x009E52C0 asks for it by the text's tag): start it, stop
    /// it with the text or when a cutscene takes the HUD (0x009F0300), and tell the box how it does.
    fn info_audio(&mut self, in_cutscene: bool) {
        let Some(game) = self.game.as_deref_mut() else {
            return;
        };
        let asked = game.take_info_speech();
        let Some(sound) = self.sound.as_mut() else {
            return;
        };
        if asked.is_some() || in_cutscene {
            self.info_pending = None;
            if let Some(old) = self.info_voice.take() {
                sound.stop(old);
            }
        }
        if let (Some(Some(tag)), false) = (asked, in_cutscene) {
            match sound.request_cue(CueKind::Speech, &tag) {
                Ok(Some(id)) => self.info_voice = Some(id),
                // Decoding on the cue thread: the voice starts in a later frame.
                Ok(None) => self.info_pending = Some(tag),
                Err(e) => eprintln!("spellforce: note: no speech for '{tag}': {e}"),
            }
        }
        let status = match self.info_voice {
            _ if self.info_pending.is_some() => VoiceStatus::Playing,
            Some(id) if sound.is_playing(id) => VoiceStatus::Playing,
            Some(_) => VoiceStatus::Done,
            None => VoiceStatus::Absent,
        };
        if status == VoiceStatus::Done {
            self.info_voice = None;
        }
        game.info_voice(status);
    }

    /// Headless runs have no device pulling audio: render one tick worth so clips play out.
    pub(super) fn advance_offline_audio(&mut self) {
        if self.options.audio != AudioMode::Offline || self.sound_renders_off {
            return;
        }
        if let Some(sound) = self.sound.as_mut() {
            let frames = usize::try_from(sound.sample_rate() / 10).unwrap_or(0);
            let mut out = vec![0i16; frames * 2];
            sound.render_i16(&mut out);
        }
    }

    pub(super) fn update_sound(&mut self, dt: Duration) {
        let pose = self.game.as_deref().map(Game::listener_pose);
        let Some(sound) = self.sound.as_mut() else {
            return;
        };
        // `OPENFORCE_SOUND_OFF=1` (ours, simcore-r46): the mixer and the music director are
        // advanced, nothing is rendered. A rig that measures the frame's CPU cost uses it, so
        // the offline mixer's per-tick render does not stand in for the audio device's own
        // thread (a scenario's `--no-audio` already leaves the device out).
        let render_off = std::env::var("OPENFORCE_SOUND_OFF").ok().as_deref() == Some("1");
        self.sound_renders_off = render_off;
        if let Some((eye, forward, up)) = pose {
            // The world is right-handed with z up; the listener is left-handed with y up
            // (`sf_audio::Listener`): (x, y, z) -> (x, z, y).
            let listener = Listener::new(
                Vec3::new(eye[0], eye[2], eye[1]),
                Vec3::new(forward[0], forward[2], forward[1]),
                Vec3::new(up[0], up[2], up[1]),
            );
            if let Ok(listener) = listener {
                sound.set_listener(listener);
            }
        }
        // The engine's pause is the window's state, not the history of focus events: the master
        // gain is set from it each frame (ROBUST-01-05), so it is 1 whenever the window has the
        // focus and 0 only while it has not, whatever order the events and the state changes came in.
        let master = if self.window_focused { 1.0 } else { 0.0 };
        if (sound.master_volume() - master).abs() > f32::EPSILON {
            sound.set_master_volume(master);
        }
        sound.update(dt);
        let notes = sound.take_notes();
        if crate::perf_probe::profiling() {
            let stats = sound.voice_stats();
            if stats != self.voice_stats_logged {
                self.voice_stats_logged = stats;
                eprintln!(
                    "profile: voices started {} stolen(3D cap) {} stolen(cap) {} refused {} inaudible {}, {} alive, track {:?}, clock {} ms",
                    stats.started,
                    stats.stolen_world,
                    stats.stolen_cap,
                    stats.refused,
                    stats.inaudible,
                    sound.voice_count(),
                    sound.current_track(),
                    sound.music_clock_ms()
                );
            }
        }
        for line in notes {
            self.note(line);
        }
    }
}

/// The message clips the sound system's mount carries, as file stems (`a_0105_00_1_1_01`): the
/// bank the mod voices check a line against (SOUND-01-MODS). Read once; a converted `.opus` twin
/// counts as the same clip.
fn speech_message_stems(vfs: &sf_io::vfs::Vfs) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for key in vfs.keys() {
        let Some(rest) = key.strip_prefix("sound/speech/messages/") else {
            continue;
        };
        if let Some((stem, _ext)) = rest.split_once('.') {
            if !stem.is_empty() {
                out.insert(stem.to_string());
            }
        }
    }
    out
}

/// The cue a fight event asks for, or the figure voice it resolves to (SOUND-01-1..-4, -7).
fn battle_cue_name(
    cue: &crate::feedback::BattleCue,
    model: &str,
    table: &CueTable,
    varied: bool,
) -> Option<String> {
    match cue.kind {
        crate::feedback::CueKind::Hit => sf_sound::hit_cue(cue.weapon).map(str::to_string),
        crate::feedback::CueKind::Miss => sf_sound::miss_cue(cue.weapon).map(str::to_string),
        crate::feedback::CueKind::Cast => Some(sf_sound::cast_cue(&cue.line).to_string()),
        crate::feedback::CueKind::SpellHit => Some(sf_sound::impact_cue(&cue.line).to_string()),
        crate::feedback::CueKind::Heal => Some("spell_hit_healing".to_string()),
        // A shot: the release movie's own sound row, which only the hero libraries carry
        // (object_figure_init.lua's `kGdJobHitTargetRange2`); no war cry on a bow.
        crate::feedback::CueKind::Shot => {
            sf_render::ranged_release_sound(model).map(str::to_string)
        }
        kind => {
            let voice = match kind {
                crate::feedback::CueKind::Attack => sf_sound::Voice::Attack,
                crate::feedback::CueKind::Scream => sf_sound::Voice::Scream,
                _ => sf_sound::Voice::Die,
            };
            // Ours (SOUND-01-50): a cry for an animal whose own cue is silence.
            let cry = sf_sound::variety::animal_cue(model, voice).filter(|_| varied);
            cry.map(str::to_string)
                .into_iter()
                .chain(sf_sound::voice_cues(model, voice))
                .find(|c| table.get(c).is_some())
        }
    }
}

/// Start, keep and stop the map's ambience loops so the playing set is the wanted one.
fn reconcile_ambience(
    table: &CueTable,
    sound: &mut SoundSystem,
    playing: &mut BTreeMap<String, (VoiceId, Option<[f32; 3]>)>,
    wanted: &[crate::play::AmbientLoop],
) {
    let keep: BTreeSet<String> = wanted.iter().map(|l| l.cue.clone()).collect();
    let stale: Vec<String> = playing
        .keys()
        .filter(|k| !keep.contains(*k))
        .cloned()
        .collect();
    for key in stale {
        if let Some((voice, _)) = playing.remove(&key) {
            sound.stop(voice);
        }
    }
    for loop_cue in wanted {
        // A loop whose voice died (stolen, or never started because the output was lost when it
        // asked) is started again; a live one at the same place keeps playing (audio20).
        if playing
            .get(&loop_cue.cue)
            .is_some_and(|(voice, at)| *at == loop_cue.at && sound.is_playing(*voice))
        {
            continue;
        }
        if let Some((old, _)) = playing.remove(&loop_cue.cue) {
            sound.stop(old);
        }
        let started = if loop_cue.cue.starts_with("atmo_") {
            sound.play_env_loop(&loop_cue.cue).ok()
        } else {
            let Some(at) = loop_cue.at else {
                continue;
            };
            let at = Vec3::new(at[0], at[2], at[1]);
            sound
                .play_place_loop(table, &loop_cue.cue, at)
                .ok()
                .flatten()
        };
        if let Some(voice) = started {
            playing.insert(loop_cue.cue.clone(), (voice, loop_cue.at));
        }
    }
}

/// The ground under each tile type of the map (ours, SOUND-01-47): the one most of the tile's
/// landscape textures show. A tile without a texture has none.
pub(super) fn tile_grounds(
    doc: Option<&sf_map::MapDocument>,
    world: &sf_game::World,
) -> Vec<Option<sf_sound::variety::Ground>> {
    let chunk = doc.and_then(|doc| doc.chunks_with(4).into_iter().next());
    let Some(chunk) = chunk else {
        return Vec::new();
    };
    let numbers: Vec<u8> = chunk.payload.iter().take(63).copied().collect();
    (0..=u8::MAX)
        .map(|tile| {
            let entry = world.grid.tile(tile).bytes;
            let mix = sf_render::terrain_blend::tile_mix(tile, &entry, &numbers);
            sf_render::terrain_blend::walked_ground(&mix).map(|(ground, _)| ground)
        })
        .collect()
}

/// The map's terrain ambience (see `Shell::map_ambience`).
pub(super) struct MapAmbience {
    /// The `SndEnvSounds.lua` category the map's ground carries most.
    pub category: String,
    /// The number of `AttachSound` rows attached to that category.
    pub rows: u32,
    /// The heaviest categories by ground weight, `(category, weight)`, for the probe.
    pub weights: Vec<(String, u32)>,
    /// The per-landscape ground table, `(landscape number, category, weight)`: one ambience
    /// node per landscape (the engine's terrain sound blocks).
    pub nodes: Vec<(u16, String, u32)>,
    /// Every category's `AttachSound` rows: each block takes those of its own category
    /// (SOUND-01-42).
    pub sounds: Vec<sf_sound::ambience::EnvSound>,
    /// The terrain slots of each tile and the slot -> landscape number table, for the
    /// visible frame's counts (SOUND-01-59).
    pub slots: sf_sound::ambience::TerrainSlots,
}

#[cfg(test)]
mod tests {
    use super::map_music_key;
    use std::path::Path;

    /// SOUND-01-28: the key is the map's own retail path, so a free-game, LAN or add-on map is
    /// not looked up under `campaign` by its file name.
    #[test]
    fn the_music_key_keeps_the_maps_own_folder() {
        assert_eq!(
            map_music_key(Path::new("D:\\sf\\map\\Campaign3\\P204_Empyria.map")),
            "map\\Campaign3\\P204_Empyria.map"
        );
        assert_eq!(
            map_music_key(Path::new("D:\\sf\\map\\lanfreegame\\Coop_02_dark.map")),
            "map\\lanfreegame\\Coop_02_dark.map"
        );
        assert_eq!(
            map_music_key(Path::new("D:\\sf\\map\\lan\\Ashvale.map")),
            "map\\lan\\Ashvale.map"
        );
        // A path with no map folder keeps the helper's campaign fallback.
        assert_eq!(
            map_music_key(Path::new("D:\\sf\\elsewhere\\custom.map")),
            "map\\Campaign\\custom.map"
        );
    }
}

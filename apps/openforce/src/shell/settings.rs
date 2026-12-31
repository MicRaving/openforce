// SPDX-License-Identifier: GPL-3.0-or-later
//! The settings: OpenForce's own config file, the options screen of the main menu, and what an
//! accepted dialog changes (sound here, the camera and input in `Game::apply_settings`).
//!
//! The file is `openforce.cfg` **beside the exe** (`sf_install::settings_file`), so a copy of the
//! game that carries its folder carries its settings; `--config` / `OPENFORCE_CONFIG` still name
//! another file and win. A player upgrading from the older layout has the file in
//! `Documents\OpenForce`; it is read once, copied beside the exe and used from there (a read-only
//! game folder keeps the old file, and the run says so). It is not the original's `config.lua`,
//! which OpenForce never reads or writes.
//!
//! Two keys are read by the boot itself, before the dialog exists (`sf_install`): `Game.Install`
//! names the player's installation, and `Game.Gamedata` the curated game folder the setup
//! programme converted into - so a player whose game is not beside the exe records it once here.
//! `Game.SaveDir` records where saves go; a copy with a `saves` folder beside the exe has it
//! written for the portable folder (`saves::portable_save_dir`).

use sf_ui::{OptionsContext, OptionsEvent, OptionsWindow, SaveLoadMode, Settings};

use super::*;

/// Where the settings file is for this run: `--config`, else `OPENFORCE_CONFIG`, else the file
/// beside the exe, else (no exe folder) the older per-user file. `None` only when there is
/// neither.
pub fn default_config_path() -> Option<PathBuf> {
    sf_install::default_config_path()
}

/// Read the settings file (missing or unreadable: the defaults).
pub fn read_settings(path: &Path) -> Settings {
    match std::fs::read_to_string(path) {
        Ok(text) => Settings::from_text(&text),
        Err(_) => Settings::defaults(),
    }
}

/// The ground's sampling options of a settings file (round 46): the mip bias (`GroundMipBias`,
/// default the sharp one) and the steep-face mapping (`GroundTriplanar`, default ON as the
/// renderer's own default: ground17, a file without the key must not draw the planar projection
/// that stretches the texture down every cliff).
pub fn ground_options_of(s: &Settings) -> sf_render::GroundOptions {
    sf_render::GroundOptions::parse(&format!(
        "{} {}",
        if s.int(
            "Graphic",
            "GroundMipBias",
            i32::from(sf_render::terrain::DEFAULT_SHARP_BIAS)
        ) != 0
        {
            "sharp"
        } else {
            "engine"
        },
        if s.int("Graphic", "GroundTriplanar", 1) != 0 {
            "triplanar"
        } else {
            "planar"
        }
    ))
}

/// Carry the graphics levels into the renderer's switches (r70, `UI-01-SETTINGS`): the mapping is
/// `sf_ui::options_levels::Graphics`, and each field has one switch here. The ones the samplers
/// and the sun's shadow map are built from act when the renderer is made (a start); the rest at
/// once.
pub fn apply_graphics(g: &sf_ui::options_levels::Graphics) {
    use sf_ui::options_levels::{Reflection, ShadowLevel};
    sf_render::classic::set_classic(sf_render::classic::ClassicLook {
        water: g.classic_water,
        sky: g.classic_sky,
        light: g.classic_light,
    });
    // `OPENFORCE_LIGHTING` (old / new) stands over the level, as it always did: the scenario
    // harness pins the calibrated light with it.
    if std::env::var_os("OPENFORCE_LIGHTING").is_none() {
        sf_render::quality::set_light_override(Some(g.modern_light));
    }
    sf_render::quality::set_modern_point_lights(g.modern_point_lights);
    sf_render::quality::set_extreme_lights(g.extreme_light);
    sf_render::quality::set_shadows(match g.shadows {
        ShadowLevel::Simple => sf_render::quality::Shadows::Simple,
        ShadowLevel::Normal => sf_render::quality::Shadows::Normal,
        ShadowLevel::High => sf_render::quality::Shadows::High,
    });
    sf_render::quality::set_mirror_off(g.mirror == Reflection::Simple);
    sf_render::set_mirror_half(g.mirror == Reflection::Half);
    sf_render::quality::set_texture_low(g.texture_low);
    sf_render::set_anisotropy(g.anisotropy);
    // The post-process rows (ours, V-10, RENDER-01-R28-visaa31-1): anti-aliasing and the
    // contrast-adaptive sharpening after it. Both act at once (the present chain reads them each
    // frame) and both are off by default.
    sf_render::quality::set_post_aa(g.post_aa);
    sf_render::quality::set_sharpness(g.sharpness);
    // The two weather looks of round 28 (V-04, V-05; ours): the leaves' backlight and the
    // detailed snow cover on the still objects. Both act on the next frame.
    sf_render::quality::set_foliage_backlight(g.foliage_backlight);
    sf_render::quality::set_object_snow_detail(g.object_snow);
    // RND-10: the ground foliage's density, an engine row the renderer reads (0x00875330). It
    // acts on a scene as it is built, so a change lands on the next map, as the engine
    // regenerates the map's foliage when the row changes.
    sf_render::objects::set_adorn_mode(g.adorn);
    // The generated normal-map look (ours, RENDER-01-90): a scene drawn after the
    // row changes reads it; the maps are made by `sfkit assets.convert normal_maps`.
    super::normalmaps::apply(g);
    // The "Ground texture sharpness" and "Ground detail distance" rows were removed in round 17
    // (GND-2, owner 2026-11-23): measured on a Greyfell ground slope at 1080p-scale with
    // sub-pixel camera nudges, the sharpest level gave 12 % more high-frequency energy for 35 %
    // more shimmering pixels (7.65 % against 5.69 % changing by more than 24 levels), and the
    // doubled detail distance extends the high-contrast overlay that shimmers most. Nothing
    // reads the levels now, so `quality`'s ground scale functions keep their 1.0 default.
    // The post chain (lane visao31): the ambient occlusion reads its switch every frame, so the
    // row acts at once; the bloom's window target is chosen when the window opens (the row asks
    // for a start, as the HDR row does).
    sf_render::quality::set_ao(g.ao);
    sf_render::quality::set_bloom(g.bloom);
}

/// Hand the window row and vsync to the window (r70): an open window changes at its next frame;
/// the resolution applies in windowed mode (borderless and fullscreen cover the monitor), and a
/// window not yet open starts with the request.
pub fn apply_window(s: &Settings) {
    let mode = match s.int("Graphic", "WindowMode", 1) {
        0 => sf_render::WindowMode::Windowed,
        1 => sf_render::WindowMode::Borderless,
        _ => sf_render::WindowMode::Fullscreen,
    };
    sf_render::request_window(sf_render::WindowRequest {
        mode,
        size: s.window_size(),
        vsync: s.int("Graphic", "VSync", 1) != 0,
    });
}

/// The background mesh of the pre-game screens for the installed expansions.
pub fn pregame_background(addons: AddOns) -> &'static str {
    if addons.addon2 {
        "ui_bgr_pregame_addon2_bg"
    } else if addons.addon1 {
        "ui_bgr_pregame_addon_bg"
    } else {
        "ui_bgr_pregame_landscape_bg"
    }
}

/// The mod options a settings file holds, as `"<mod id>.<key>"` -> value: the lines
/// `Mods.<id>.<key> = <number>` (the form `Settings::to_text` and the page write). A line that
/// is not a whole number is skipped.
pub(super) fn stored_mod_options(text: &str) -> std::collections::BTreeMap<String, i32> {
    text.lines()
        .filter_map(|line| line.trim().strip_prefix("Mods."))
        .filter_map(|rest| {
            let (key, value) = rest.split_once('=')?;
            Some((key.trim().to_string(), value.trim().parse::<i32>().ok()?))
        })
        .collect()
}

impl Shell {
    /// The settings file's path for this run.
    pub(super) fn config_path(&self) -> Option<PathBuf> {
        self.options.config.clone().or_else(default_config_path)
    }

    /// Read the settings file at boot: the one beside the exe (or `--config` / `OPENFORCE_CONFIG`),
    /// with a per-user file of the older layout copied beside the exe once when that is the only
    /// one. A portable copy (`saves` beside the exe) records its save folder in `Game.SaveDir`.
    pub(super) fn load_settings(&mut self) {
        let explicit = self.options.config.clone();
        let found = match explicit.clone() {
            Some(path) => Some(sf_install::SettingsFile::Local(path)),
            None => sf_install::settings_file(sf_install::exe_dir().as_deref(), None),
        };
        let found = match found {
            Some(sf_install::SettingsFile::Adopt { local, legacy }) => {
                // The older layout's file is read once and adopted beside the exe.
                match sf_install::adopt_settings(&local, &legacy) {
                    Ok(local) => {
                        self.note(format!(
                            "settings: {} is adopted as {}",
                            legacy.display(),
                            local.display()
                        ));
                        Some(sf_install::SettingsFile::Local(local))
                    }
                    Err(e) => {
                        self.note(format!(
                            "settings: cannot copy {} beside the exe ({e}); it is read where it is",
                            legacy.display()
                        ));
                        Some(sf_install::SettingsFile::PerUser(legacy))
                    }
                }
            }
            other => other,
        };
        // A portable copy with no file anywhere (a copy unpacked by hand: the setup writes both)
        // gets the file that names its `saves` folder. An explicitly named file is never touched,
        // and an adopted one is not either.
        if explicit.is_none()
            && std::env::var_os(sf_install::CONFIG_ENV).is_none_or(|v| v.is_empty())
            && crate::saves::portable_save_dir().is_some()
        {
            if let (Some(exe), Some(sf_install::SettingsFile::Local(path))) = (
                sf_install::exe_dir().map(|dir| sf_install::state_dir(&dir)),
                found.as_ref(),
            ) {
                if !path.is_file() {
                    match sf_install::ensure_portable_config(&exe) {
                        Ok(Some(path)) => self.note(format!(
                            "settings: the portable file is written at {}",
                            path.display()
                        )),
                        Ok(None) => {}
                        Err(e) => {
                            self.note(format!("settings: cannot write the portable file: {e}"));
                        }
                    }
                }
            }
        }
        self.settings = match found {
            Some(found) => {
                let path = found.path().to_path_buf();
                let s = read_settings(&path);
                self.note(format!("settings: {}", path.display()));
                s
            }
            None => Settings::defaults(),
        };
        // The menus' art is built before anything applies the settings.
        super::hdtextures::note(&self.settings);
        // The save folder is a setting too: a portable copy records the folder beside its exe, so
        // the file says where the copy keeps its saves (a moved copy corrects the stale value).
        if let Some(dir) = crate::saves::portable_save_dir() {
            let text = dir.to_string_lossy().into_owned();
            self.note(format!("saves: the portable folder is {}", dir.display()));
            if self.settings.get_str("Game", "SaveDir") != Some(text.as_str()) {
                self.settings.set_str("Game", "SaveDir", &text);
                self.save_settings();
            }
        }
    }

    /// The tuning file this run reads (`--tuning`, else `OPENFORCE_TUNING`, else the user's file),
    /// and the second candidate when both user files exist: the documented one
    /// (`%LOCALAPPDATA%\OpenForce\tuning.conf`) wins, and the one beside the settings file
    /// (`Documents\OpenForce\tuning.conf`) is reported and ignored.
    pub(super) fn tuning_paths(&self) -> (Option<PathBuf>, Option<PathBuf>) {
        match &self.options.tuning {
            TuningSource::None => (None, None),
            TuningSource::File(path) => (Some(path.clone()), None),
            TuningSource::Default => {
                if let Some(path) = std::env::var_os("OPENFORCE_TUNING")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                {
                    return (Some(path), None);
                }
                let local = sf_config::user_path();
                let beside_settings = self
                    .config_path()
                    .and_then(|p| p.parent().map(|dir| dir.join(sf_config::FILE_NAME)));
                match (local, beside_settings) {
                    (Some(local), Some(beside)) => {
                        let (has_local, has_beside) = (local.is_file(), beside.is_file());
                        match (has_local, has_beside) {
                            (true, true) => (Some(local), Some(beside)),
                            (false, true) => (Some(beside), None),
                            _ => (Some(local), None),
                        }
                    }
                    (Some(local), None) => (Some(local), None),
                    (None, Some(beside)) => (Some(beside), None),
                    (None, None) => (None, None),
                }
            }
        }
    }

    /// The one file this run reads (the tests' seam; see [`Shell::tuning_paths`]).
    #[cfg(test)]
    pub(super) fn tuning_path(&self) -> Option<PathBuf> {
        self.tuning_paths().0
    }

    /// Resolve the tuning keys (`docs/MODS.md` 6): a mod's `tuning.conf` in load order, then the
    /// player's file, over the registry defaults, and install the result for the whole process.
    ///
    /// Nothing here is fatal: an unknown key, a wrong value or an unreadable file is a note in the
    /// run log and the affected key keeps its value, so a typo cannot keep the game from starting.
    pub(super) fn load_tuning(&mut self) {
        let mut layers: Vec<sf_config::Layer> = Vec::new();
        // Every enabled mod (not only those with a tuning file): a save names the whole set.
        let mut mods: Vec<String> = Vec::new();

        // The mod layer: `mods.json` at the mount root (the install folder), read-only. A list that
        // does not validate is reported by the mod loader's own rules; it does not start a game
        // with a half-loaded set here, because the data path owns that decision.
        // `OPENFORCE_MODS_ROOT` points the layer at another root (a modder's test copy; the install
        // stays untouched).
        let mods_root = std::env::var_os("OPENFORCE_MODS_ROOT")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| self.options.install.clone());
        // The mod set as the session sees it: its ids and the game variant a save belongs to (the
        // first entry of its mod list, MOD-02-34). The set's content hash is **not** computed here:
        // this runs at boot, and hashing a package made before the index's `stream` line reads
        // every entry of it (lane modboot19). `Shell::mods_hash` answers it where a save or a load
        // asks for it.
        // The player's stored mod options (`Mods.<id>.<key>` of the settings file) as this
        // process starts: the snapshot a bound overlay folder is merged by, set once, so an
        // option changed on the Mods page later takes effect at the next start and is never
        // half-applied (`sf_mod::set_stored_options`).
        sf_mod::set_stored_options(stored_mod_options(&self.settings.to_text()));
        let resolved = sf_mod::ModSet::resolve(&mods_root);
        let variant_mark = resolved.session_ids();
        match sf_mod::LoadPlan::build(&mods_root) {
            Ok(Ok(plan)) => {
                // An inert mod (every contribution bound to an option that is off) is no
                // difference: a save does not name it and a load does not warn about it
                // (`sf_mod::ModSet::counts`). Its tuning files, if it had any, are not inert,
                // so it would count by the rule.
                mods = plan
                    .ids()
                    .into_iter()
                    .filter(|id| resolved.counts(id))
                    .map(str::to_string)
                    .collect();
                let tuning = sf_mod::tuning_layers(&plan);
                for note in &tuning.notes {
                    self.note(format!("tuning: {note}"));
                }
                if !tuning.is_empty() {
                    self.note(format!(
                        "tuning: {} mod file(s): {}",
                        tuning.layers.len(),
                        tuning.mod_ids().join(", ")
                    ));
                }
                layers.extend(tuning.layers);
            }
            Ok(Err(errors)) => {
                for error in &errors {
                    self.note(format!("tuning: mods.json: {}", error.describe()));
                }
            }
            Err(reason) => self.note(format!("tuning: mods.json: {reason}")),
        }
        // A bound overlay option that is on goes beside the mods ("restored-content (option
        // restored-wares)"): a save names it, and the mod-mismatch warning of a load with the
        // option off says which one differs.
        mods.extend(resolved.overlay_labels());
        mods.splice(0..0, variant_mark);

        let (path, second) = self.tuning_paths();
        if let Some(second) = second {
            self.note(format!(
                "tuning: {} wins over {} (the documented file); the second is ignored",
                path.as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                second.display()
            ));
        }
        if let Some(path) = path {
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    self.note(format!("tuning: {}", path.display()));
                    layers.push(sf_config::Layer::of_user(&path, text));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => self.note(format!("tuning: cannot read {}: {e}", path.display())),
            }
        } else if matches!(self.options.tuning, TuningSource::None) {
            self.note("tuning: none (the registry defaults)".to_string());
        }

        let resolution = sf_config::resolve(&layers);
        // A hand-edited file can be wrong on many lines; the log names the first ones and counts
        // the rest rather than burying the boot.
        const NOTED: usize = 20;
        for diagnostic in resolution.diagnostics.iter().take(NOTED) {
            self.note(format!("tuning: {}", diagnostic.render()));
        }
        if let Some(rest) = resolution.diagnostics.len().checked_sub(NOTED) {
            if rest > 0 {
                self.note(format!("tuning: and {rest} more warning(s)"));
            }
        }
        if resolution.applied_count() > 0 {
            self.note(format!(
                "tuning: {} value(s) set",
                resolution.applied_count()
            ));
        }
        // The rules the world will run (mod-layer values only: the resolver refuses a rules key
        // from the player's file) and the mods they came from; a save records both.
        self.tuning_rules = sf_game::Rules::from_config(&resolution.config);
        self.tuning_mods = mods;
        if !self.tuning_rules.is_default() {
            self.note(format!(
                "tuning: rules {:#018x}, mods: {}",
                self.tuning_rules.hash(),
                if self.tuning_mods.is_empty() {
                    "none".to_string()
                } else {
                    self.tuning_mods.join(", ")
                }
            ));
        }
        sf_config::install(resolution.config);
    }

    /// The running set's stable mod-set hash (`sf_mod::ModSet::hash`): what a save's tuning record
    /// carries and what a load compares (`docs/MODS.md` 6.2). Computed **where it is asked for** —
    /// a save, a load, the save list — and not at boot: hashing a package made before the index's
    /// `stream` line reads every entry of it, and a start must not read a package's payload (lane
    /// modboot19). A package built here answers from its index, and the per-mod content hash is
    /// cached for the process, so a second ask costs a stamp, not a read.
    pub(super) fn mods_hash(&self) -> String {
        sf_mod::ModSet::resolve(&sf_mod::mods_root(&self.options.install)).hash()
    }

    /// Write the settings file; a failure is logged and the run goes on.
    pub(super) fn save_settings(&self) {
        let Some(path) = self.config_path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match std::fs::write(&path, self.settings.to_text()) {
            Ok(()) => self.note(format!("settings saved to {}", path.display())),
            Err(e) => self.note(format!(
                "cannot save the settings to {}: {e}",
                path.display()
            )),
        }
    }

    /// The rows that steer the renderer rather than the game: the graphics levels (reflections,
    /// texture quality, lighting, shadows, anisotropy, the classic look), the ground's sampling
    /// and the HD models switch. Applied when a player starts the game (`shell/options.rs`) and
    /// whenever the settings are applied. Before settingsload20 a start reached them only through
    /// the sound system's start, so a run without a mixer (no audio device, `--no-audio`) drew
    /// the renderer's defaults whatever the file said. A scripted run applies them only when it
    /// names a settings file (`set config`): every other scenario, and so every golden, keeps
    /// the look it had.
    ///
    /// The window row is not here: [`apply_window`] must not run before a scripted run has marked
    /// its window as the harness's (`sf_render` reads that mark once and keeps the answer).
    pub(super) fn apply_render_settings(&self) {
        let s = &self.settings;
        apply_graphics(&sf_ui::options_levels::Graphics::of(s));
        // The ground's sampling options (round 46): the config's keys, with the environment
        // (`OPENFORCE_GROUND`, parsed by `GroundOptions::parse`) standing over the file for
        // the A/B runs.
        sf_render::set_ground_options(ground_options_of(s));
        // HD models (ours, ASSETS-03-9): the curated folder's refined meshes for every model that
        // loads from now on. Set at the start, before any map builds its models, so the first
        // load already honours it; the missing-folder warning is said once a map's art is open
        // (`hdmodels::apply`).
        super::hdmodels::switch(s);
    }

    /// Carry the settings into the sound system, the running game, the renderer and the window:
    /// an Accept, or a re-read of the file.
    pub(super) fn apply_settings(&mut self) {
        self.apply_sound_settings();
        // The graphics levels (the original's water, sky and light and the Modern light,
        // r70/RENDER-08), the ground's sampling and the HD models switch: one function, shared
        // with the start so a start and an Accept can never disagree. Then the window row.
        self.apply_render_settings();
        apply_window(&self.settings);
    }

    /// The rows a fresh sound system needs, and the running game's: what a mixer's start applies.
    ///
    /// Not the renderer's rows nor the window's (lakewave168): the program's start applied those
    /// already (`shell/options.rs`), and only when the run takes them from its settings file. A
    /// scripted run does not: the mixer's start once put the file's Lighting level over the
    /// scenario's `set lighting extreme` and its window row over `set window`, so the same
    /// scenario drew High with sound and Extreme with `--no-audio`.
    pub(super) fn apply_sound_settings(&mut self) {
        let s = self.settings.clone();
        super::hdtextures::note(&s);
        // The text and speech languages (ours, LANG-01) first: what rebuilds from the text table
        // must see the new language before the rest of the settings apply.
        self.apply_language();
        if let Some(sound) = self.sound.as_mut() {
            // The volumes (r70): each slider times the general volume; 0 is off, the on/reduced/off
            // switches are gone (an old file's switch is folded into its slider on reading). The
            // four Sound options land where the engine's `SetGlobalVolumes` puts them
            // (SOUND-01-29): SFX on the samples' creation scale, Music on the streams' global
            // volume, Env on the atmo samples' scale, Speech on the speech samples and the
            // streams' speech volume.
            sound.set_music_volume(sf_ui::options_levels::volume_of(&s, "VolumeMusic"));
            sound.set_sfx_volume(sf_ui::options_levels::volume_of(&s, "VolumeSFX"));
            sound.set_env_volume(sf_ui::options_levels::volume_of(&s, "VolumeEnv"));
            sound.set_speech_volume(sf_ui::options_levels::volume_of(&s, "VolumeSpeech"));
            // Varied sounds (ours, SOUND-01-48): the pitch change; the rest reads it where it acts.
            sound.set_varied(sf_ui::options_sound::enabled(&s));
            // The two rows that steered the mixer itself (SOUND-01-14, `0x005BBDD0`): the voice
            // count (Low/Normal/High = 8/16/24, `SOUND-01-34`) sizes the 3-D pool - always the
            // High one now (the quality switch is gone, owner 2026-11-18) - and `SpeakerType` is
            // the output layout the device distributes the stereo pair over (SOUND-01-14).
            let channels = sf_sound::Channels::from_value(2);
            sound.set_world_voice_cap(Some(channels.voices()));
            let speaker = sf_sound::SpeakerType::from_value(s.int("Sound", "SpeakerType", 1));
            sound.set_output_layout(speaker);
        }
        if let Some(game) = self.game.as_deref_mut() {
            game.apply_settings(&s, &self.tuning_rules);
        }
    }

    /// An accepted dialog: remember, write, apply.
    pub(super) fn accept_settings(&mut self, settings: Settings) {
        if settings != self.settings {
            self.settings = settings;
            self.save_settings();
        }
        self.apply_settings();
    }

    /// Re-read the file as a new start would (the scenario harness's `restart`).
    pub fn reload_settings(&mut self) {
        self.load_settings();
        self.load_tuning();
        self.options_ui = None;
        self.apply_settings();
    }

    /// The settings as the shell holds them.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// What the file holds now (a fresh read), for the scenario probes.
    pub fn settings_on_disk(&self) -> Option<Settings> {
        self.config_path().map(|p| read_settings(&p))
    }

    // ----- the options screen of the main menu -------------------------------------------------

    fn ensure_options_window(&mut self) -> R<()> {
        if self.options_ui.is_some() {
            return Ok(());
        }
        let Some(boot) = self.boot.as_ref() else {
            return Err(err(ErrorKind::Schema, "the options open after boot"));
        };
        let mut loader = self.asset_loader();
        let window =
            OptionsWindow::new(&mut loader, &boot.strings, pregame_background(boot.addons))?;
        let mut window = window;
        window.set_mods_button(super::mods::install_offers_mod_options(
            &self.options.install,
        ));
        self.options_ui = Some(OptionsUi {
            window,
            layout: FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS)?,
            picture: sf_ui::OptionsPicture::default(),
            warm_settings: None,
        });
        Ok(())
    }

    /// Build the options dialog and draw its picture ahead (J6): the first Options click of a
    /// session otherwise paid the dialog's art (~300 ms) and its first render (~175 ms) on the
    /// window thread. Called from the menu's first frame; the picture is reused while the
    /// settings are unchanged.
    pub(super) fn warm_options(&mut self, viewport: (u32, u32)) {
        if self.options_ui.is_some() {
            return;
        }
        // A windowed run builds and draws it on the warm worker (the first render of the
        // dialog's art is seconds at 4K); the headless smoke builds it in line.
        if let Some(warmer) = self.warmer.as_ref() {
            if !self.options_warm_asked {
                self.options_warm_asked = true;
                let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
                let mods = super::mods::install_offers_mod_options(&self.options.install);
                let _ = warmer.tx.send(super::warm::WarmRequest::Options(Box::new((
                    self.settings.clone(),
                    mods,
                    view,
                ))));
            }
            return;
        }
        if let Err(e) = self.ensure_options_window() {
            self.note(format!("cannot warm the options: {e}"));
            return;
        }
        let settings = self.settings.clone();
        if let Some(ui) = self.options_ui.as_mut() {
            ui.window.open(OptionsContext::MainMenu, &settings);
            ui.warm_settings = Some(settings);
        }
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        if let Err(e) = self.options_image(view) {
            self.note(format!("cannot warm the options picture: {e}"));
        }
    }

    /// The main menu's Options button (tag 5, UI-01-14): the settings page over the pre-game frame.
    pub(super) fn open_options_screen(&mut self) {
        if let Err(e) = self.ensure_options_window() {
            self.note(format!("cannot open the options: {e}"));
            return;
        }
        let settings = self.settings.clone().with_live_window(self.last_viewport);
        let cursor = Viewport::new(self.last_viewport.0.max(1), self.last_viewport.1.max(1))
            .to_canvas(self.cursor.0 as i32, self.cursor.1 as i32);
        if let Some(ui) = self.options_ui.as_mut() {
            // The warmed picture stands only while the settings are the ones it was drawn for.
            if ui.warm_settings.as_ref() != Some(&settings) {
                ui.picture.invalidate();
            }
            ui.window.open(OptionsContext::MainMenu, &settings);
            ui.warm_settings = Some(settings);
            if let Some((x, y)) = cursor {
                ui.window.pointer_move(x, y);
            }
        }
        self.enter(Phase::Options);
    }

    /// The window picture of the options screen.
    pub(super) fn options_image(
        &mut self,
        view: Viewport,
    ) -> R<std::sync::Arc<sf_render::gpu::Frame>> {
        self.fonts_for(view.height)?;
        let (Some(ui), Some((_, glyphs))) = (self.options_ui.as_mut(), self.ui_fonts.as_ref())
        else {
            return Err(err(ErrorKind::Schema, "no options screen"));
        };
        // The kept picture: what changed since the last frame is repainted under a clip
        // (UI-TREE-17); a pointer move that changes no look repaints nothing.
        ui.picture.image(&ui.window, &ui.layout, glyphs, view)
    }

    /// The options screen's pointer: move, press or release at the cursor.
    pub(super) fn options_pointer(&mut self, viewport: (u32, u32), pressed: Option<bool>) {
        self.last_viewport = viewport;
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let at = view.to_canvas(self.cursor.0 as i32, self.cursor.1 as i32);
        let (x, y) = at.unwrap_or((-1, -1));
        let mut event = None;
        if let Some(ui) = self.options_ui.as_mut() {
            // The kept picture compares looks itself: no event throws it away.
            match pressed {
                None => {
                    ui.window.pointer_move(x, y);
                }
                Some(true) => ui.window.pointer_down(x, y),
                Some(false) => event = ui.window.pointer_up(x, y),
            }
        }
        self.options_outcome(event);
    }

    /// Escape on the options screen.
    pub(super) fn options_escape(&mut self) {
        let event = self.options_ui.as_mut().and_then(|ui| ui.window.escape());
        self.options_outcome(event);
    }

    fn options_outcome(&mut self, event: Option<OptionsEvent>) {
        match event {
            Some(OptionsEvent::Accepted(settings)) => {
                self.note("options: accepted");
                self.accept_settings(settings);
                self.back_to_menu();
            }
            Some(OptionsEvent::Closed) => {
                self.note("options: closed");
                self.back_to_menu();
            }
            Some(OptionsEvent::OpenMods) => self.open_mods(),
            Some(OptionsEvent::GetMoreMods) => {
                // MODREPO-01-124: the setup's browser starts detached, the game keeps running.
                self.launch_setup(&["--mods", "--browse"]);
            }
            Some(_) | None => {}
        }
    }

    fn back_to_menu(&mut self) {
        if let Err(e) = self.open_menu() {
            self.note(format!("cannot reopen the menu: {e}"));
            self.exit = true;
        }
    }

    /// Where the debug screenshot chords write: `screenshots` next to the settings file (read by
    /// the scenario probe `screenshots`).
    pub(crate) fn screenshot_dir(&self) -> Option<PathBuf> {
        let config = self.options.config.clone().or_else(default_config_path)?;
        Some(
            config
                .parent()
                .map_or_else(|| PathBuf::from("screenshots"), |p| p.join("screenshots")),
        )
    }

    /// The debug screenshot chords (Shift+F12, Ctrl+P): the next presented window image is written
    /// as a PNG under `screenshots` next to the settings file, through the window's capture path
    /// (`LiveApp::capture_request`), as a scenario's capture is.
    fn request_screenshot(&mut self) {
        let Some(dir) = self.screenshot_dir() else {
            self.note("screenshot: no settings folder to write to");
            return;
        };
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.note(format!("screenshot: cannot create {}: {e}", dir.display()));
            return;
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let path = dir.join(format!("openforce-{stamp}.png"));
        self.screenshot = Some(path);
    }

    /// The debug chord Ctrl+Shift+L (0x00595580 writes the list of used shortcuts to
    /// `SHORTCUTS.TXT`): one line per action with its keys, next to the settings file.
    fn write_shortcut_list(&mut self) {
        let Some(config) = self.options.config.clone().or_else(default_config_path) else {
            self.note("shortcut list: no settings folder to write to");
            return;
        };
        let path = config.parent().map_or_else(
            || PathBuf::from("SHORTCUTS.TXT"),
            |p| p.join("SHORTCUTS.TXT"),
        );
        let Some(text) = self.game.as_deref().map(Game::shortcut_list_text) else {
            return;
        };
        match std::fs::write(&path, text) {
            Ok(()) => self.note(format!("shortcut list written to {}", path.display())),
            Err(e) => self.note(format!(
                "shortcut list: cannot write {}: {e}",
                path.display()
            )),
        }
    }

    /// The session flags the save/load shortcuts test (0x009EF770, 0x009EF1B0, 0x009EF3A0;
    /// `sf_ui::rtspanel::SaveMode`, UI-01-378): single player = no lockstep session (the engine's
    /// loopback network mode 1); the free-game/lobby flag (+0x230) = a free-game session (the
    /// LAN lobby is the free game's); the free-game session flag (+0x234) = a single-player free
    /// game (the engine sets it only on result code 8).
    fn save_shortcut_mode(&self) -> sf_ui::rtspanel::SaveMode {
        let single_player = !self.mp_session_running();
        let free_game = self.game_type == GameType::FreeGame;
        sf_ui::rtspanel::SaveMode {
            single_player,
            free_game,
            free_game_session: free_game && single_player,
        }
    }

    /// Show the mode refusal box in the running game (`load`: 0x15 text 0x1C7B, else 0x14 text
    /// 0x1C78). `false` when there is no game UI to show it in.
    fn show_refusal(&mut self, load: bool) -> bool {
        let Some(game) = self.game.as_deref_mut() else {
            return false;
        };
        if load {
            game.ask_load_refused()
        } else {
            game.ask_save_refused()
        }
    }

    /// What the game's menu asked for (the shell owns saving, the sound and the window).
    pub(super) fn game_menu_events(&mut self) {
        // The keyboard's quick save/load and save/load windows (F7, F9, F12, F10; INPUT-02-KEYS):
        // the game only records the request, the shell owns the files.
        match self.game.as_deref_mut().and_then(Game::take_quick_action) {
            // F7 (0x009EF770): the mode refuses quicksaving in a free game (the free-game session
            // flag +0x234) or outside the free game when not in a single-player session; the box
            // carries text 0x1C78 (UI-01-378).
            Some(QuickAction::Save) => {
                if self.save_shortcut_mode().refuses_quicksave() && self.show_refusal(false) {
                    // The mode's refusal box is up; nothing is saved.
                } else if let Err(e) = self.quicksave() {
                    self.note(format!("quicksave: {e}"));
                }
            }
            // F9 (0x009EF3A0): outside a single-player campaign the mode's refusal box 0x15
            // (text 0x1C7B) opens instead; otherwise it asks first (UI-01-370), with no
            // quicksave there is nothing to ask and the load itself says so.
            Some(QuickAction::Load) => {
                if self.save_shortcut_mode().refuses_quickload() && self.show_refusal(true) {
                    // The mode's refusal box is up; nothing is loaded.
                } else if self.quicksave_path().is_ok_and(|p| p.is_file())
                    && self.game.as_deref_mut().is_some_and(Game::ask_quickload)
                {
                } else if let Err(e) = self.quickload() {
                    self.note(format!("quickload: {e}"));
                }
            }
            Some(QuickAction::LoadConfirmed) => {
                if let Err(e) = self.quickload() {
                    self.note(format!("quickload: {e}"));
                }
            }
            // F12 (0x009EF1B0): the mode's refusal box 0x14 opens when not in a single-player
            // session and not in the free game (UI-01-378).
            Some(QuickAction::OpenSaveMenu) => {
                if self.save_shortcut_mode().refuses_save_menu() && self.show_refusal(false) {
                    // The mode's refusal box is up; the save window stays shut.
                } else if self.cutscene_blocks_save() {
                    self.refuse_save_window_in_cutscene();
                } else {
                    if let Some(ui) = self.game.as_deref_mut().and_then(Game::ui_mut) {
                        ui.close_menu();
                    }
                    self.saveload_request = Some(SaveLoadMode::Save);
                    self.saveload_armed = false;
                }
            }
            Some(QuickAction::OpenLoadMenu) => {
                if let Some(ui) = self.game.as_deref_mut().and_then(Game::ui_mut) {
                    ui.close_menu();
                }
                self.saveload_request = Some(SaveLoadMode::Load);
                self.saveload_armed = false;
            }
            Some(QuickAction::Screenshot) => self.request_screenshot(),
            Some(QuickAction::ShortcutList) => self.write_shortcut_list(),
            None => {}
        }
        let events = self
            .game
            .as_deref_mut()
            .map(Game::take_menu_events)
            .unwrap_or_default();
        for event in events {
            match event {
                OptionsEvent::Accepted(settings) => {
                    self.note("options: accepted");
                    self.accept_settings(settings);
                }
                OptionsEvent::Closed => {}
                OptionsEvent::OpenMods => {
                    self.open_mods();
                    return;
                }
                OptionsEvent::GetMoreMods => {
                    self.launch_setup(&["--mods", "--browse"]);
                }
                // Close the menu and open the window on the next frame: the frame this event
                // arrives in still carries the menu, and the save/load window's frozen
                // background must not show it.
                OptionsEvent::SaveGame => {
                    if let Some(ui) = self.game.as_deref_mut().and_then(Game::ui_mut) {
                        ui.close_menu();
                    }
                    self.saveload_request = Some(SaveLoadMode::Save);
                    self.saveload_armed = false;
                }
                OptionsEvent::LoadGame => {
                    if let Some(ui) = self.game.as_deref_mut().and_then(Game::ui_mut) {
                        ui.close_menu();
                    }
                    self.saveload_request = Some(SaveLoadMode::Load);
                    self.saveload_armed = false;
                }
                OptionsEvent::LeaveToMenu => {
                    self.note("menu: back to the main menu");
                    self.leave_running_game();
                    return;
                }
                OptionsEvent::QuitProgram => {
                    self.note("menu: leave the game");
                    // Quitting ends the session as leaving to the menu does: same autosave
                    // (SAVE-01-19).
                    self.autosave_on_session_end();
                    self.exit = true;
                    self.enter(Phase::Quit);
                    return;
                }
            }
        }
    }
}

/// The options dialog of the main menu, with the faces it measures its text with.
pub(super) struct OptionsUi {
    pub(super) window: OptionsWindow,
    pub(super) layout: FontSet,
    /// The kept picture (UI-TREE-17): what changed is repainted, nothing else.
    pub(super) picture: sf_ui::OptionsPicture,
    /// The settings the cached picture was drawn for (J6): `open_options_screen` throws the
    /// picture away when they changed since it was warmed.
    pub(super) warm_settings: Option<sf_ui::Settings>,
}

#[cfg(test)]
mod ground_options_tests {
    use super::*;

    /// A settings file without the keys (the installed 0.1.5's) gets the renderer's own defaults;
    /// before ground17 the app's fallback was planar while the renderer's was triplanar, which
    /// with the planar shader's slope weighting drew the steep faces black.
    #[test]
    fn a_file_without_the_ground_keys_gets_the_renderers_defaults() {
        let o = ground_options_of(&Settings::defaults());
        assert_eq!(o, sf_render::GroundOptions::default());
        assert!(o.triplanar && !o.sharp_bias);
        let planar = ground_options_of(&Settings::from_text("Graphic.GroundTriplanar = 0\n"));
        assert!(!planar.triplanar);
    }
}

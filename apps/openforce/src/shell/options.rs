// SPDX-License-Identifier: GPL-3.0-or-later
//! The entry points: the options from the command line and `run`.

use super::*;

pub(super) fn options_from(args: &Args, audio: AudioMode) -> R<ShellOptions> {
    // The settings file first: it is where an `install` (and the curated game folder) may be
    // recorded, and it is what a drop-in run reads after its own folder (`docs/DECISIONS.md`
    // D15, `sf_install::Search`).
    let config = args.value("config").map(PathBuf::from);
    let install = match args.value("install").map(PathBuf::from) {
        Some(path) => path,
        None => crate::install::install(None, config.clone())
            .map(|found| {
                eprintln!(
                    "spellforce: install: {} (found {})",
                    found.root.display(),
                    found.source.label()
                );
                found.root
            })
            .ok_or_else(|| {
                err(
                    ErrorKind::Schema,
                    "no game install found: pass --install DIR, or copy the exe into the \
                     SpellForce Platinum folder (the settings file, the registry and the Steam \
                     libraries are searched)",
                )
            })?,
    };
    let corpus = args
        .value("corpus")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("SPELLFORCE_CORPUS")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .filter(|p| p.is_dir());
    Ok(ShellOptions {
        install,
        corpus,
        map: args.value("map").map(PathBuf::from),
        start_map: args.value("start-map").map(PathBuf::from),
        audio,
        border_scroll: !args.flag("no-border-scroll"),
        join_lan: args.value("join-lan").map(str::to_string),
        mp: Default::default(),
        config,
        tuning: if args.flag("no-tuning") {
            TuningSource::None
        } else {
            args.value("tuning")
                .map(|v| TuningSource::File(PathBuf::from(v)))
                .unwrap_or_default()
        },
        campaign_dir: None,
        art: !args.flag("no-art"),
        autostart: args.flag("autostart"),
        tutorial: args.flag("tutorial"),
        talk: if args.flag("talk") || args.value("talk-npc").is_some() {
            Some(
                args.u64_of("talk-npc")?
                    .map_or(CAPTAIN_NPC, |n| u32::try_from(n).unwrap_or(CAPTAIN_NPC)),
            )
        } else {
            None
        },
        hero_at: args
            .value("hero")
            .map(|v| play::parse_cell(v, "hero"))
            .transpose()?,
        hero_spells: args
            .value("hero-spells")
            .map(|v| v.split(',').filter_map(|p| p.trim().parse().ok()).collect()),
        run_dir: args.value("run-dir").map(str::to_string),
        load: args.value("load").map(PathBuf::from),
        save_dir: args.value("save-dir").map(PathBuf::from),
        save_sources: args.value("save-sources").map(|v| {
            v.split(';')
                .filter(|p| !p.trim().is_empty())
                .map(|p| PathBuf::from(p.trim()))
                .collect()
        }),
        save_at: args.u64_of("save-at")?,
        reload: args.flag("reload"),
        no_scripts: args.flag("no-scripts"),
        loot: args.flag("loot"),
        feedback: args.flag("feedback"),
        xp: args.flag("xp"),
        rts: args.flag("rts"),
        cast: args.flag("cast"),
        effects: args.flag("effects"),
        stress: args.flag("stress"),
        quests: args.flag("quests"),
        hud_shots: args
            .value("hud-shots")
            .map(|v| {
                v.split(',')
                    .filter_map(|p| {
                        let reveal = p.trim().ends_with('r');
                        let (w, h) = p.trim().trim_end_matches('r').split_once('x')?;
                        Some((w.trim().parse().ok()?, h.trim().parse().ok()?, reveal))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        charwin: args.flag("charwin").then(|| {
            (
                args.u32_of("width").ok().flatten().unwrap_or(1920),
                args.u32_of("height").ok().flatten().unwrap_or(1080),
            )
        }),
        shot: args.flag("shot"),
        cutscene: args.flag("cutscene"),
        // The portal's cloaked map change is the game's transition (CAMPAIGN-01-20); it used to
        // be opt-in (`--cloak`), so a normal start never played it. `--no-cloak` turns it off.
        cloak: !args.flag("no-cloak"),
    })
}

/// O5-31: a played game starts with the wind pinned to the dev menu's default strength
/// (`DEFAULT_WIND_STRENGTH`, direction 0, the default gustiness), exactly the state the menu's
/// "Wind strength" row shows; the row at -1 gives the wind back to the weather machine. A
/// scenario run keeps the weather's own wind (its captures are compared with goldens).
fn pin_default_wind() {
    sf_render::set_wind_override(
        sf_render::environment::Wind {
            direction: [1.0, 0.0],
            speed: sf_render::devtweak::DEFAULT_WIND_STRENGTH,
        },
        sf_render::wind::GUSTINESS_DEFAULT,
    );
}

/// `openforce` / `openforce run`: the windowed game, or with `--smoke` the headless pass.
pub fn run(args: &Args) -> R<()> {
    if args.flag("smoke") {
        let audio = if args.flag("no-audio") {
            AudioMode::Off
        } else {
            AudioMode::Offline
        };
        let ticks = args.u64_of("steps")?.unwrap_or(50);
        let options = options_from(args, audio)?;
        crate::install::point_at_gamedata(Some(&options.install), options.config.as_deref());
        let report = smoke(options, ticks)?;
        println!("{report}");
        return Ok(());
    }
    let audio = if args.flag("no-audio") {
        AudioMode::Off
    } else {
        AudioMode::Device
    };
    // `--serve ADDR`: a live playtest session. The settings come from the player's `hello` (the
    // `set` lines of a scenario header), the steps from its requests; the GPU slot taken for it
    // is held until the function returns.
    let mut session = None;
    let mut _gpu_slots = Vec::new();
    let scenario = if let Some(addr) = args.value("serve") {
        if args.value("scenario").is_some() {
            return Err(err(
                ErrorKind::Schema,
                "--serve and --scenario are two sources of steps; pass one",
            ));
        }
        let live = crate::scenario::start_session(addr)?;
        _gpu_slots = live.slots;
        session = Some((live.serve, live.settings));
        Some(live.scenario)
    } else {
        crate::scenario::load(args)?
    };
    let mut shell_options = options_from(args, audio)?;
    crate::install::point_at_gamedata(
        Some(&shell_options.install),
        shell_options.config.as_deref(),
    );
    if let Some(s) = &scenario {
        crate::scenario::apply(s, &mut shell_options);
        crate::scenario::require_forced_material(s)?;
        scenario_save_folders(s, args, &mut shell_options)?;
        // A scenario never reads or writes the player's settings: its own file, fresh each run
        // (`--config` still names another one). `set config FILE` starts the run from a copy of
        // that file's rows, so a scenario can prove the player's settings are in effect.
        if args.value("config").is_none() {
            let cwd = std::env::current_dir()
                .map_err(|e| err(ErrorKind::Io, format!("no working directory: {e}")))?;
            let dir = rundir::run_root(&cwd, args.value("run-dir"), "scenario-settings")?;
            rundir::ensure(&dir)?;
            let file = dir.join(format!("{}.cfg", rundir::safe_component(&s.name)));
            let _ = std::fs::remove_file(&file);
            if let Some(base) = &s.settings.config {
                let base = if base.is_absolute() {
                    base.clone()
                } else {
                    cwd.join(base)
                };
                std::fs::copy(&base, &file).map_err(|e| {
                    err(
                        ErrorKind::Io,
                        format!("set config: cannot copy {}: {e}", base.display()),
                    )
                })?;
            }
            shell_options.config = Some(file);
        }
        // The same for the tuning keys (round 47): the machine's own `tuning.conf` must not change
        // a capture that is compared with a golden, so a scenario reads a fresh file that does not
        // exist (every key at its default). `--tuning` still names one; `--no-tuning` stays off.
        if args.value("tuning").is_none() && matches!(shell_options.tuning, TuningSource::Default) {
            let cwd = std::env::current_dir()
                .map_err(|e| err(ErrorKind::Io, format!("no working directory: {e}")))?;
            let dir = rundir::run_root(&cwd, args.value("run-dir"), "scenario-tuning")?;
            rundir::ensure(&dir)?;
            let file = dir.join(format!("{}.conf", rundir::safe_component(&s.name)));
            let _ = std::fs::remove_file(&file);
            shell_options.tuning = TuningSource::File(file);
        }
    }
    if scenario.is_none() {
        pin_default_wind();
    }
    // A scenario run's captures hold nothing of this machine or this commit (`screenpin`);
    // set before the boot builds the main menu. A `--serve` session is a player's view and shows
    // its own.
    if scenario.is_some() && session.is_none() {
        std::env::set_var(crate::scenario::screenpin::ENV, "1");
    }
    // `--start-map FILE` (or a scenario's `set start_map`): the full game on that map at once,
    // taken before the options move into the shell.
    let start_map = shell_options.start_map.clone();
    let mut shell = Shell::new(shell_options);
    shell.async_load = true;
    // The updater's background check (owner 2026-11-28): a real player's start only. A
    // scenario keeps its folder and network untouched; its banner fixture writes the marker.
    if scenario.is_none() {
        shell.start_updates();
    }
    if !args.flag("no-intro") && scenario.as_ref().is_none_or(|s| s.settings.intro) {
        let cwd = std::env::current_dir()
            .map_err(|e| err(ErrorKind::Io, format!("no working directory: {e}")))?;
        shell.enable_intro(rundir::run_root(&cwd, args.value("run-dir"), "intro")?);
    }
    shell.boot()?;
    // `--start-map FILE`: the full game on that map at once (the editor's Play) - the campaign
    // or free-game start without the menus, the map's scripts and HUD running.
    if let Some(map) = start_map.as_deref() {
        if args.value("freegame").is_some() {
            return Err(err(
                ErrorKind::Schema,
                "--start-map and --freegame are two starts; pass one",
            ));
        }
        shell
            .start_full_game(map)
            .map_err(|e| err(ErrorKind::Schema, e))?;
    }
    // `--freegame STEM`: start the free game on that map at once (the editor's "Try on a
    // skirmish map" launches a mod this way, EDT-04). No menu, no pre-game step: the ready-made
    // hero and the map's own seats.
    if let Some(stem) = args.value("freegame") {
        shell
            .start_try_free_game(stem)
            .map_err(|e| err(ErrorKind::Schema, e))?;
    }
    // The player's graphics rows, whether or not a mixer ever starts (settingsload20). A
    // scripted run takes them only from a settings file it names (`set config`); the window row
    // is the player's alone (the harness sizes its own window).
    if scenario
        .as_ref()
        .is_none_or(|s| s.settings.config.is_some())
    {
        shell.apply_render_settings();
    }
    if scenario.is_none() {
        super::settings::apply_window(shell.settings());
    }
    // The HDR row (`Graphic.Hdr`, RENDER-02, hdr-r51) configures the window's surface, which is
    // built once when the window opens.
    sf_render::set_hdr(sf_render::HdrOutput::from_setting(
        shell.settings().int("Graphic", "Hdr", 1),
    ));
    let options = WindowOptions {
        title: "OpenForce".to_string(),
        // The settings' window row (r70): the resolution, and borderless or fullscreen from the
        // start. `--width` / `--height` / `--fullscreen` stand over it.
        width: args
            .u32_of("width")?
            .unwrap_or_else(|| shell.settings().window_size().0),
        height: args
            .u32_of("height")?
            .unwrap_or_else(|| shell.settings().window_size().1),
        fullscreen: args.flag("fullscreen")
            || sf_render::window_request()
                .is_some_and(|r| r.mode != sf_render::WindowMode::Windowed),
    };
    let max_frames = args.u64_of("max-frames")?;
    if let Some(scenario) = scenario {
        return crate::scenario::run_with(args, scenario, &mut shell, max_frames, session);
    }
    // A save a crashed run left behind is offered before the window opens (ROBUST-01-06): the
    // player's answer starts the game; a decline keeps the file in the save list.
    shell.offer_crash_save();
    let report = guard_live(&mut shell, |shell| {
        let report = run_live(&Scene::empty(), &options, shell, max_frames);
        shell.say_goodbye();
        report
    })?;
    eprintln!(
        "spellforce: closed after {} frame(s) ({})",
        report.frames_presented, report.adapter
    );
    Ok(())
}

/// The player's window loop under the crash guard (ROBUST-01-06): a panic unwinds out of the
/// loop, which ends the borrow the shell's frame held, and only then writes the emergency save;
/// the panic is re-raised afterwards. The dialog, the crash file and the log line are the hook's
/// and the guard's. A GPU error is answered from the shell's own `frame` (ROBUST-01-04).
pub(super) fn guard_live<T>(shell: &mut Shell, run: impl FnOnce(&mut Shell) -> T) -> T {
    crate::crash::run_guarded(shell, run, Shell::emergency_save)
}

/// A scenario run's save folders (harness-r68, WP-11): the root it *writes* into (`--save-dir`,
/// else its own run folder) and the folders its save, load and import lists *read* besides that
/// root. It never writes or reads a folder of the player's own (`Documents\OpenForce`, the
/// original's `Documents\SpellForce`): without a fixture the lists hold the install's shipped
/// `save\` and the run's root, so a list and its capture are the same on every machine (r67's
/// removal of the read broke `save_load_menu`, which loaded `Hero~AUTOSAVE.sav` out of
/// `Documents`). A scenario that needs other saves names a fixture (`set save_fixture`).
///
/// Records what it chose for the probe (`saves`) and says it in the run's log; returns the folders
/// the lists read. Split out of [`run`] so the wiring is testable without a window.
pub(super) fn scenario_save_folders(
    scenario: &crate::scenario::Scenario,
    args: &Args,
    options: &mut ShellOptions,
) -> R<Vec<PathBuf>> {
    let cwd = std::env::current_dir()
        .map_err(|e| err(ErrorKind::Io, format!("no working directory: {e}")))?;
    if options.save_dir.is_none() {
        let dir =
            crate::scenario::run_save_root(&cwd, args.value("run-dir"), None, &scenario.name)?;
        rundir::ensure(&dir)?;
        options.save_dir = Some(dir);
    }
    if options.save_sources.is_none() {
        options.save_sources = Some(crate::scenario::default_save_sources(&options.install));
    }
    let root = options.save_dir.clone().unwrap_or_default();
    let sources = options.save_sources.clone().unwrap_or_default();
    crate::scenario::note_save_read(&root, &sources);
    eprintln!(
        "scenario {}: save lists read {} and [{}]; Documents\\OpenForce and Documents\\SpellForce \
         are not read",
        scenario.name,
        root.display(),
        sources
            .iter()
            .map(|d| d.display().to_string())
            .collect::<Vec<_>>()
            .join("; ")
    );
    Ok(sources)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A shell that never boots: enough options for the save-folder rules to answer.
    fn shell_for(options: ShellOptions) -> Shell {
        Shell::new(options)
    }

    fn options_for(install: PathBuf, save_dir: Option<PathBuf>) -> ShellOptions {
        ShellOptions {
            install,
            campaign_dir: None,
            corpus: None,
            map: None,
            start_map: None,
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
            save_dir,
            save_sources: None,
            save_at: None,
            reload: false,
            no_scripts: true,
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
        }
    }

    /// harness-r68, WP-11 (review): the wiring itself, not a constant. A scenario run's save and
    /// import lists read its own save root and the install's shipped `save\`, and no folder of the
    /// machine's own.
    #[test]
    fn a_scenario_run_lists_its_own_root_and_the_installs_saves() {
        // A scenario run's pins (`scenario::apply`) write the renderer's process-wide switches
        // and the normal-map force: the tests that assert them take turns with this one.
        let _settings = crate::test_locks::render_settings();
        let base =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/harness-r68/wiring");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        // Resolved: the run root must have no `..` in it (the clearance guard refuses to climb).
        let base = base.canonicalize().unwrap();
        let install = base.join("install");
        std::fs::create_dir_all(install.join("save")).unwrap();
        let others = crate::scenario::machine_save_folders();
        let args = Args::parse(&[
            "run".to_string(),
            "--scenario".to_string(),
            "wiring".to_string(),
            "--run-dir".to_string(),
            "target/harness-r68/wiring/run".to_string(),
            "--save-dir".to_string(),
            "target/harness-r68/wiring/run/wiring/save".to_string(),
        ])
        .unwrap();
        let scenario =
            crate::scenario::Scenario::parse("wiring", "set covers ui\nwait 1f\n").unwrap();
        let mut options = options_for(install.clone(), None);
        options.save_dir = Some(base.join("run").join("wiring").join("save"));
        let sources = scenario_save_folders(&scenario, &args, &mut options).unwrap();
        assert_eq!(sources, vec![install.join("save")]);
        let shell = shell_for(options.clone());

        // What the screens actually list: the run's own root first, then the read folders.
        let list = shell.save_list_dirs();
        let mut expected = vec![base.join("run").join("wiring").join("save")];
        expected.extend(sources.iter().cloned());
        assert_eq!(list, expected);
        // The pre-game import list is the read folders alone.
        assert_eq!(shell.import_dirs(), sources);
        // The panel lists the run's own root before them (SAVE-01-78).
        assert_eq!(shell.import_panel_dirs(), list);
        for dir in list.iter().chain(shell.import_dirs().iter()) {
            for machine in &others {
                assert!(
                    !crate::saves::same_or_inside(dir, machine),
                    "a scenario run must not list {} (a folder of the machine's own)",
                    dir.display()
                );
            }
            assert!(
                !crate::scenario::reads_machine_folder(dir),
                "a scenario run must not list a folder of the machine's own: {}",
                dir.display()
            );
        }
        // A fixture replaces the read folders: its `readonly/` part and nothing else.
        let fixture = base.join("fixture");
        std::fs::create_dir_all(fixture.join("readonly")).unwrap();
        let mut options = options_for(install, None);
        let text = format!("set save_fixture {}\nwait 1f\n", fixture.to_string_lossy());
        let scenario = crate::scenario::Scenario::parse("wiring", &text).unwrap();
        crate::scenario::apply(&scenario, &mut options);
        let shell = shell_for(options);
        assert_eq!(shell.import_dirs(), vec![fixture.join("readonly")]);
        // The panel's second pass folder is listed by name, after its root.
        let second = fixture.join("readonly").join("campaign2");
        std::fs::create_dir_all(&second).unwrap();
        let panel = shell.import_panel_dirs();
        assert!(panel.ends_with(&[fixture.join("readonly"), second]));
        let _ = std::fs::remove_dir_all(&base);
    }
}

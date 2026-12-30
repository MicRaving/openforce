// SPDX-License-Identifier: GPL-3.0-or-later
//! Loading a game: the background load, the build of the world and the hand-over.

use super::*;

/// The avatar's sex, which picks its speech bank for playback and for the cutscene speech clock:
/// the creation screen's choice, else the running avatar figure's creation flag (FIG-STAT-07,
/// SAVE-01-17) - the figure record is where a save keeps it.
pub(super) fn avatar_female(avatar: Option<&AvatarChoice>, look: sf_render::HeroLook) -> bool {
    look.female || avatar.is_some_and(|a| a.female)
}

/// The notice the HUD shows once a load is done (PERF-01-R27-perf240-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LoadNotice {
    /// A fresh game or a load behind the loading screen: no line.
    None,
    /// The in-game load of a named save: "Loaded".
    Loaded,
    /// F9: "Quickloaded", with the mods/rules warning when the save was played under others.
    Quickload,
}

/// A game built but not yet running.
pub(super) struct Built {
    pub(super) game: Game,
    pub(super) session: Option<SaveSession>,
    pub(super) map: PathBuf,
    /// The hero's display name the load resolved (the save's, the prologue template's, the creation
    /// screen's); empty when none: the shell keeps it for the HUD, dialogs and saves.
    pub(super) hero_name: String,
    /// The load's phases in ms, measured where they happened (the review's phase table; the
    /// shell keeps the latest build's).
    pub(super) phases: Vec<(String, f64)>,
    /// The avatar's face and sex this game runs with (the creation choice's, else the loaded
    /// save's record): the shell keeps it for later loads, the HUD and the speech bank.
    pub(super) look: sf_render::HeroLook,
    /// The scene the window uploads first (campload-r46): built here on the loading thread,
    /// so the window thread never clones the whole scene at the install.
    pub(super) scene: sf_render::Scene,
    /// State a map change could not restore (a dump part that did not apply, scripts that did not
    /// come back): shown to the player at the install (REVISIT-005/006), never only logged.
    pub(super) lost_state: Vec<String>,
    /// The mod-set hash the game was built with: what is mounted over the paks.
    pub(super) mods_hash: String,
}

/// The in-game menu being sampled on a thread of its own ([`build_game_ui`]): the dialog comes
/// back when it is done.
type MenuWarm = std::thread::JoinHandle<sf_ui::OptionsWindow>;
/// The hud job's result (campload-r46): the built UI, the dialog's prewarm still running and the
/// job's own ms.
pub(super) type HudJob = (Option<GameUi>, Option<MenuWarm>, f64);
/// The effects view built beside the scene build (`None`: reused, or no art).
type EffectsJob = Option<Result<crate::effects_view::EffectsView, String>>;
/// What the build's own thread hands out of the scope its side jobs run in: the HUD job, the
/// scene, the effects view, the map's script host and the computer players' names.
type Loaded = (
    HudJob,
    sf_render::LiveScene,
    EffectsJob,
    Option<sf_scriptapi::ScriptApi>,
    std::collections::BTreeMap<u16, String>,
);

/// The phase that runs beside the others, on its own thread: the interface is built while the
/// scene is. What the load waited for it is the phase "hud wait".
const BESIDE: &str = "hud";

/// How long a build took by the clock: the sum of its phases without the one that ran beside them
/// (PERF-01-R27-perf207-2).
pub(super) fn clock_ms(phases: &[(String, f64)]) -> f64 {
    phases
        .iter()
        .filter(|(name, _)| name != BESIDE)
        .map(|(_, ms)| *ms)
        .sum()
}

/// The phases of one build: the timer as the build progresses.
pub(super) struct PhaseTimer {
    since: Instant,
    /// `(name, ms)` per closed phase.
    pub(super) phases: Vec<(String, f64)>,
}

impl PhaseTimer {
    /// A fresh list; the timer runs from now.
    pub(super) fn new() -> Self {
        Self {
            since: Instant::now(),
            phases: Vec::new(),
        }
    }

    /// The phase that just closed.
    pub(super) fn done(&mut self, name: &str) {
        let ms = self.since.elapsed().as_secs_f64() * 1000.0;
        self.since = Instant::now();
        #[cfg(feature = "mem-count")]
        crate::mem_probe::mark(&format!("phase {name}"));
        self.phases
            .push((name.to_string(), (ms * 10.0).round() / 10.0));
    }

    /// A phase measured elsewhere (campload-r46): a job's own ms, recorded in the load's
    /// phase list in the order the log reads them.
    pub(super) fn record(&mut self, name: &str, ms: f64) {
        self.phases
            .push((name.to_string(), (ms * 10.0).round() / 10.0));
    }
}

/// The hero's ability slots: from the loaded save's hero block, else a template's own ten
/// slots, else the new character's sheet.
/// The script ids of the machines that wait on a dialog begin (a transition condition of class
/// `CGdsDialogBegin`): the NPCs and scripted map objects the player can talk to.
/// The script platform a started map runs, or `None` when it runs no platform scripts.
///
/// A map the platform table (2052) lists runs its own platform; the tutorial's fresh start runs
/// 78; any other campaign-convention map falls back to Greyfell's 63. A free game's map is not
/// in the table and has no platform scripts: the Greyfell fallback there started the first
/// campaign cutscene on every free-game map (r66 regression, UNIMPLEMENTED "free-game cutscene").
pub(super) fn script_platform_of(
    game_type: GameType,
    map_platform: u32,
    fresh_tutorial: bool,
) -> Option<u32> {
    if map_platform != 0 {
        Some(map_platform)
    } else if game_type == GameType::FreeGame {
        // A map the platform table does not list runs platform 6666 (0x0066CE80's fallback
        // 0x1A0A): every Coop map of the free game, whose `script\p6666\` holds the coop quests and
        // whose creep camps the coop spawn system drives (FREEGAME-01-02). Before r68 a free
        // game ran no platform scripts (r66, "ours (unread)").
        Some(super::freegame::UNLISTED_MAP_PLATFORM)
    } else if fresh_tutorial {
        Some(TUTORIAL_PLATFORM)
    } else {
        Some(GREYFELL_PLATFORM)
    }
}

/// The game type a built world runs as (FREEGAME-01-03): a free game's world (its saved session
/// kind) is the free game whichever list its savegame was picked from - the campaign's and the
/// free game's savegames share `save\`; a campaign world picked from a free game's in-game list is
/// the base campaign again. Any other session keeps the type it was started as.
pub(super) fn game_type_of_world(started: GameType, world: &sf_game::World) -> GameType {
    if world.is_free_game() {
        GameType::FreeGame
    } else if started == GameType::FreeGame {
        GameType::OrderOfDawn
    } else {
        started
    }
}

/// What a revisit's dump overlay did to the world (REVISIT-005/006).
pub(super) struct DumpOverlay {
    /// The dump that went onto the world; `None` when the map starts as a first visit.
    pub(super) applied: Option<PlatformDump>,
    /// What the player must be told: parts that did not restore, or why the dump was not used.
    pub(super) lost: Vec<String>,
}

/// Put a map's dump on its freshly built world, or leave the map a first visit whole.
///
/// The engine loads a dump whole and runs no init script over it (SCRIPT-01-02), so OpenForce has
/// exactly two outcomes and never a mixture:
/// - the dump applies (its parts that did not restore are listed in `lost`), or
/// - it does not: when the dump holds no script state while scripts are expected, it is not
///   applied; when its application fails the half-changed world is replaced by `rebuild`'s fresh
///   one. Either way the map is a first visit and `lost` says so.
pub(super) fn overlay_dump(
    world: &mut sf_game::World,
    dump: Option<&PlatformDump>,
    scripts_expected: bool,
    rebuild: &mut dyn FnMut() -> R<sf_game::World>,
) -> R<DumpOverlay> {
    let mut out = DumpOverlay {
        applied: None,
        lost: Vec::new(),
    };
    let Some(dump) = dump else {
        return Ok(out);
    };
    if scripts_expected && dump.scripts.is_none() {
        out.lost.push(format!(
            "{}: its script state was not saved, the map starts over as a first visit",
            dump.stem
        ));
        return Ok(out);
    }
    match sf_gamesave::platform::apply(world, dump) {
        Ok(problems) => {
            out.lost
                .extend(problems.into_iter().map(|p| format!("{}: {p}", dump.stem)));
            out.applied = Some(dump.clone());
        }
        Err(e) => {
            *world = rebuild()?;
            out.lost.push(format!(
                "{}: its saved state could not be applied, the map starts over as a first visit: {e}",
                dump.stem
            ));
        }
    }
    Ok(out)
}

/// How a map's scripts came back.
pub(super) enum ScriptRestore {
    /// The machines, variables and quests are the saved ones.
    Restored,
    /// State existed but did not restore: the host runs with no machines and no init script, over
    /// a world that is already the saved one (the reason).
    Empty(String),
    /// No state existed: the caller starts the map's scripts afresh (a first visit or a new game).
    Fresh,
}

/// Bring a map's scripts back from `saved` (`None`: no state ever existed; `Err`: state existed but
/// could not be read). A refused import leaves the host as it was, so the empty restart is clean.
/// `empty_state` is the player's variables and quest book that the empty host keeps.
pub(super) fn restore_scripts(
    api: &mut sf_scriptapi::ScriptApi,
    saved: Option<Result<sf_gamesave::scripts::ScriptChunks, String>>,
    empty_state: &sf_gamesave::scripts::ScriptChunks,
) -> ScriptRestore {
    let why = match saved {
        None => return ScriptRestore::Fresh,
        Some(Ok(chunks)) => match api.import_chunks(&chunks) {
            Ok(()) => {
                // The gate leaves' definitions are made now, not by the first pump.
                api.prepare_restore();
                return ScriptRestore::Restored;
            }
            Err(e) => e.to_string(),
        },
        Some(Err(e)) => e,
    };
    if let Err(e) = api.import_chunks(empty_state) {
        return ScriptRestore::Empty(format!("{why}; the empty restart failed too: {e}"));
    }
    ScriptRestore::Empty(why)
}
#[cfg(test)]
mod platform_tests {
    use super::*;

    /// The interface is built beside the scene: its own time is listed but not added up, the wait
    /// for it is.
    #[test]
    fn the_load_total_leaves_the_parallel_hud_build_out() {
        let phases: Vec<(String, f64)> = [
            ("map build", 1000.0),
            ("scene build", 4000.0),
            ("hud wait", 500.0),
            ("hud", 4400.0),
            ("effects", 250.0),
        ]
        .into_iter()
        .map(|(name, ms)| (name.to_string(), ms))
        .collect();
        assert!((clock_ms(&phases) - 5750.0).abs() < 1e-9);
        assert!(clock_ms(&[]).abs() < 1e-9);
    }

    #[test]
    fn a_free_games_unlisted_map_runs_the_coop_platform() {
        // r68: 0x0066CE80 falls back to 6666 for a map table 2052 does not list (r66 had none;
        // the Greyfell fallback of the campaign convention stays out of the free game).
        assert_eq!(script_platform_of(GameType::FreeGame, 0, false), Some(6666));
        assert_eq!(
            script_platform_of(GameType::OrderOfDawn, 0, false),
            Some(63)
        );
        assert_eq!(script_platform_of(GameType::OrderOfDawn, 0, true), Some(78));
        assert_eq!(script_platform_of(GameType::OrderOfDawn, 1, false), Some(1));
        assert_eq!(script_platform_of(GameType::FreeGame, 5, false), Some(5));
    }
}

fn dialog_wait_ids(api: &sf_scriptapi::ScriptApi) -> std::collections::BTreeSet<u32> {
    let model = api.model();
    model
        .machines
        .iter()
        .filter(|m| {
            m.states.iter().any(|s| {
                model.states.get(*s).is_some_and(|s| {
                    s.transitions.iter().any(|t| {
                        model.transitions.get(*t).is_some_and(|t| {
                            t.conditions.iter().any(|c| {
                                model.node(*c).is_some_and(|n| n.class == "CGdsDialogBegin")
                            })
                        })
                    })
                })
            })
        })
        .map(|m| m.npc_id)
        .collect()
}

pub(super) fn hero_abilities(
    session: Option<&SaveSession>,
    avatar: Option<&AvatarChoice>,
    template: Option<&play::TemplateHero>,
    imported: Option<&[[u8; 3]]>,
) -> Vec<[u8; 3]> {
    if let Some(slots) = session.and_then(|s| sf_gamesave::lootsave::hero_abilities(s.source())) {
        return slots;
    }
    // An imported hero (start mode 3) has the character save's own ten slots: its skill levels
    // are the block's, not a roll of the school's at the hero's level (SAVE-01-17).
    if let Some(slots) = imported.filter(|slots| !slots.is_empty()) {
        return slots.to_vec();
    }
    // A template's hero has its own ten slots (UI-01-41, PLAY-01-09): the prologue's white
    // magic and elemental magic levels, a SotP hero's `PDC3_…` build.
    if let Some(hero) = template {
        if hero.abilities.iter().any(|slot| *slot != [0xFF; 3]) {
            return hero.abilities.clone();
        }
    }
    avatar.cloned().unwrap_or_default().ability_slots().to_vec()
}

/// The hero of a loaded world: the figure the engine marks as the player's avatar ([`World::avatar`]:
/// kind 10, else a unit-less figure of race 0 - the player's produced workers are race 1, so a
/// worker can never be mistaken for it, X6/pt-grey3), else the highest-level owner-1 unit-less
/// figure (the T-001 save's level 2 avatar among level 1 workers), else the first live figure of
/// owner 1, else the first live figure. A loaded world is never given a new figure.
pub(super) fn hero_of_loaded(world: &sf_game::World) -> R<u16> {
    let live = |f: &sf_game::Figure| !f.is_free();
    let pick = world
        .avatar()
        .or_else(|| {
            world
                .figures()
                .filter(|(_, f)| live(f) && f.owner == play::HERO_OWNER && f.unit_id == 0)
                // A save whose avatar record carries no mark and no race 0 (an old world): the
                // highest level of the owner's unit-less figures (T-001 levelup: figure 167).
                .reduce(|best, next| {
                    if next.1.level > best.1.level {
                        next
                    } else {
                        best
                    }
                })
                .map(|(i, _)| i)
        })
        .or_else(|| {
            world
                .figures()
                .find(|(_, f)| live(f) && f.owner == play::HERO_OWNER)
                .map(|(i, _)| i)
        })
        .or_else(|| world.figures().find(|(_, f)| live(f)).map(|(i, _)| i));
    pick.ok_or_else(|| err(ErrorKind::Schema, "the save holds no figure to control"))
}

/// A value handed whole from the loading worker to the shell thread.
///
/// The built game holds `Rc`-shared script state, which is not `Send`. Every one of those `Rc`s
/// lives inside the one value that moves (the worker keeps no clone, and nothing else on the
/// shell thread can reach them), so moving it moves the whole graph and no count is ever touched
/// from two threads at once.
pub(super) struct Handoff<T>(T);

/// What the loading worker returns: the boot data it borrowed and the game it built.
pub(super) type LoadResult = Handoff<(Boot, R<Built>)>;

/// Everything boot loads.
pub(super) struct Boot {
    pub(super) catalogs: Catalogs,
    pub(super) strings: UiStrings,
    pub(super) addons: AddOns,
}

/// The loading screen (`sf_ui::loading`) and its last window-sized image.
pub(super) struct LoadingUi {
    pub(super) screen: Screen<()>,
    pub(super) cache: Option<(Viewport, std::sync::Arc<sf_render::gpu::Frame>)>,
}

/// The between-maps overlay (CAMPAIGN-01-06): the destination's small name and the thin bar over
/// the map being left. `frames` is the bar's own clock: the capture is deterministic (the same
/// frame number gives the same bar), and the world is not dimmed and has no box.
#[derive(Clone, Debug)]
pub(super) struct TravelBarState {
    pub(super) art: sf_ui::loading::TravelBarArt,
    pub(super) map: String,
    pub(super) frames: u32,
}

impl TravelBarState {
    /// The bar's percentage: a short ramp that stops at 90 % until the built world takes over.
    pub(super) fn progress(&self) -> u32 {
        (self.frames.saturating_mul(8)).min(90)
    }
}

/// The travel bar over the veil of the cloak's freeze.
///
/// The between-maps overlay as a `MarksLayer`: a transparent window-sized picture with the small
/// destination name and the thin bar, laid over the frozen world (under the old HUD, whose bottom
/// panel is below it).
pub(super) fn travel_bar_layer(
    fonts: &FontSet,
    viewport: (u32, u32),
    state: &TravelBarState,
) -> sf_render::MarksLayer {
    let mut surface = match sf_render::hud::Surface::new(viewport.0.max(1), viewport.1.max(1)) {
        Ok(surface) => surface,
        Err(_) => {
            return sf_render::MarksLayer::covering(sf_render::gpu::Frame {
                width: 1,
                height: 1,
                rgba8: vec![0, 0, 0, 0],
            })
        }
    };
    let mut paint = sf_ui::Paint::filling(&mut surface, fonts, fonts);
    sf_ui::loading::draw_travel_bar(&mut paint, &state.art, &state.map, state.progress());
    sf_render::MarksLayer::covering(surface.into_frame())
}

/// The cloak's veil as a `MarksLayer` (CAMPAIGN-01-20 draft): a window-sized dark layer the
/// window composites over the frame, at `alpha` (0 draws nothing). Premultiplied black: the
/// layer only darkens.
///
/// The veil's deepest alpha (0-255) while the freeze holds: the world is nearly gone, a hint of
/// the portal's effect stays over the frame. No plain black screen.
pub(super) const VEIL_DEEP: u8 = 225;
pub(super) fn veil_layer(viewport: (u32, u32), alpha: u8) -> Option<sf_render::MarksLayer> {
    if alpha == 0 {
        return None;
    }
    let mut surface = match sf_render::hud::Surface::new(viewport.0.max(1), viewport.1.max(1)) {
        Ok(surface) => surface,
        Err(_) => return None,
    };
    surface.fill([0, 0, 0, alpha]);
    Some(sf_render::MarksLayer::covering(surface.into_frame()))
}

/// The cloak's freeze (CAMPAIGN-01-20 draft): the veil at its deep alpha over the frozen
/// close-up, with the destination's small name and the thin bar on it (the between-maps
/// CAMPAIGN-01-06 rule's load indicator kept at its place).
pub(super) fn cloak_freeze_layer(
    fonts: &FontSet,
    viewport: (u32, u32),
    state: &TravelBarState,
) -> Option<sf_render::MarksLayer> {
    let mut surface = match sf_render::hud::Surface::new(viewport.0.max(1), viewport.1.max(1)) {
        Ok(surface) => surface,
        Err(_) => return veil_layer(viewport, VEIL_DEEP),
    };
    surface.fill([0, 0, 0, VEIL_DEEP]);
    let mut paint = sf_ui::Paint::filling(&mut surface, fonts, fonts);
    sf_ui::loading::draw_travel_bar(&mut paint, &state.art, &state.map, state.progress());
    Some(sf_render::MarksLayer::covering(surface.into_frame()))
}

/// The HUD and dialog UI over the install's art; a failure is logged and the game runs
/// without it. A free function (campload-r46): the load builds it on its own thread, beside
/// the scene build, so it takes exactly what it reads and never the shell.
// What the job reads, one input each: a struct would only relabel them.
#[allow(clippy::too_many_arguments)]
fn build_game_ui(
    boot: &Boot,
    install: &Path,
    corpus: Option<&Path>,
    minimap: Option<sf_ui::MinimapView>,
    abilities: Vec<[u8; 3]>,
    name: String,
    spells: &[u16],
    listable: &[u16],
    prewarm: Option<(u32, u32)>,
    sheets: sf_ui::SheetCache,
) -> Option<(GameUi, Option<MenuWarm>)> {
    // The HD sheets the windows draw are decoded once each, by whichever of the HUD's threads
    // asks first, and taken from the running game's HUD where it still holds them
    // (PERF-01-84).
    let mut loader = ui_loader(install, corpus).with_sheet_cache(sheets.clone());
    let mut lap = crate::perf_probe::Laps::new("hud build");
    // The character, trade, options and inventory windows are the HUD's longest steps and read
    // nothing the others make: they load on two threads of their own beside the rest
    // (PERF-01-84), over one art source and the same sheet cache.
    let art = super::shared_art(install, corpus);
    // (A loader is made on the thread that uses it: it is not `Send`.)
    let side = (std::sync::Arc::clone(&art), sheets.clone());
    let side_loader = move || {
        super::side_loader(std::sync::Arc::clone(&side.0), install).with_sheet_cache(side.1.clone())
    };
    let (char_loader, options_loader) = (side_loader.clone(), side_loader);
    std::thread::scope(|scope| {
        let characters = scope.spawn(move || {
            let mut loader = char_loader();
            let mut lap = crate::perf_probe::Laps::new("hud build, windows thread");
            let window = CharWindow::build(
                &mut loader,
                boot.catalogs.database.as_deref(),
                &boot.strings,
                FONTS,
            )
            .map_err(|e| eprintln!("spellforce: note: no inventory window: {e}"))
            .ok();
            lap.done("character window");
            // The merchant window (ITEM-01-8).
            let trade = sf_ui::TradeWindow::build(
                &mut loader,
                sf_ui::TradeTexts::from_strings(&boot.strings),
            )
            .map_err(|e| eprintln!("spellforce: note: no merchant window: {e}"))
            .ok();
            lap.done("trade window");
            (window, trade)
        });
        let options = scope.spawn(move || {
            let mut loader = options_loader();
            let mut lap = crate::perf_probe::Laps::new("hud build, options thread");
            // The game menu and the options (UI-01-26).
            let window = sf_ui::OptionsWindow::new(
                &mut loader,
                &boot.strings,
                super::settings::pregame_background(boot.addons),
            )
            .map_err(|e| eprintln!("spellforce: note: no options dialog: {e}"))
            .ok()
            .map(|mut window| {
                window.set_mods_button(super::mods::install_offers_mod_options(install));
                window
            });
            lap.done("options window");
            // The dialog's big skins are sampled for this window size before the first open
            // (menuperf-r59), on a thread of its own that starts as soon as the dialog exists:
            // the load joins it just before the game takes the UI, so nothing of the HUD build
            // waits for it (PERF-01-85). The grids are keyed by the art's name and
            // size, not by the loader.
            let fonts = prewarm.map(|(w, h)| {
                (
                    FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS),
                    FontSet::load(&mut loader, h, HUD_FONTS).map(|mut set| {
                        set.load_label(&mut loader, h);
                        set
                    }),
                    (w, h),
                )
            });
            let (window, warm) = match (window, fonts) {
                (Some(mut window), Some((Ok(layout), Ok(glyphs), (w, h)))) => {
                    let job = std::thread::spawn(move || {
                        let mut lap = crate::perf_probe::Laps::new("hud build, options thread");
                        if let Ok(mut scratch) = sf_render::hud::Surface::new(w, h) {
                            window.prewarm(&mut scratch, &layout, &glyphs);
                        }
                        lap.done("menu prewarm");
                        window
                    });
                    (None, Some(job))
                }
                (window, _) => (window, None),
            };
            let panel = InventoryPanel::build(&mut loader)
                .map_err(|e| eprintln!("spellforce: note: no inventory panel: {e}"))
                .ok();
            lap.done("inventory panel");
            (window, warm, panel)
        });
        let built = Hud::build(&mut loader, &boot.strings).and_then(|mut hud| {
            // A mod's HUD layout (M-E8), registered by the UI loader from the mod set.
            if let Some(layout) = sf_ui::mod_layout::registered("hud") {
                let report = hud.apply_layout(&layout);
                for name in report.unknown.iter().chain(report.refused.iter()) {
                    eprintln!("spellforce: mod ui layout hud: no movable control '{name}'");
                }
            }
            lap.done("hud");
            let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS)?;
            lap.done("fonts");
            let meshes = boot
                .catalogs
                .spells
                .as_ref()
                .map(|catalog| ingame::hero_spell_meshes(catalog, spells))
                .unwrap_or_default();
            hud.set_spell_icons(&mut loader, &meshes);
            if let Some(catalog) = boot.catalogs.spells.as_ref() {
                let lines: Vec<(u16, String)> = catalog
                    .lines()
                    .map(|l| (l.id, l.ui_handle.clone()))
                    .collect();
                hud.set_line_icons(&mut loader, &lines);
            }
            if let (Some(db), Some(catalog)) = (
                boot.catalogs.database.as_deref(),
                boot.catalogs.spells.as_ref(),
            ) {
                let tips = ingame::spell_tips(
                    db,
                    &boot.strings,
                    catalog,
                    spells,
                    sf_data::language::text_language(),
                );
                hud.set_spell_tips(&tips);
                hud.set_quick_spells(&mut loader, &meshes, &tips);
            } else {
                hud.set_quick_spells(&mut loader, &meshes, &[]);
            }
            lap.done("spell icons and tips");
            Ok((hud, fonts))
        });
        let (hud, fonts) = match built {
            Ok(built) => built,
            Err(e) => {
                eprintln!("spellforce: note: no HUD: {e}");
                return None;
            }
        };
        {
            let texts = boot
                .catalogs
                .database
                .as_ref()
                .map(|db| TagTexts::from_database(db, sf_data::language::text_language()))
                .unwrap_or_default();
            let mut ui = GameUi::new(hud, fonts, texts);
            ui.set_dialog_words(sf_ui::DialogWords::from_strings(&boot.strings));
            let mut monument_art = sf_ui::rtspanel::MonumentArt::load(&mut loader);
            // The building upgrades' button pictures (chunk 2036 `MeshName`, 0x00A46330).
            if let Some(table) = boot
                .catalogs
                .database
                .as_ref()
                .and_then(|db| db.table(2036))
            {
                let rows: Vec<(u16, String)> = table
                    .iter()
                    .filter_map(|r| {
                        let name = r.string("MeshName")?;
                        Some((r.u16("UpgradeID")?, name.trim_end_matches('\0').to_string()))
                    })
                    .collect();
                monument_art.load_upgrades(
                    &mut loader,
                    rows.iter().map(|(id, name)| (*id, name.as_str())),
                );
            }
            ui.set_monument_art(monument_art);
            lap.done("texts and monument art");
            ui.set_build_menu_art(sf_ui::BuildMenuArt::load(&mut loader));
            // The game's cursor: the shipped `cursor/` art and the engine's hotspot table
            // (UI-01-35); missing art leaves the OS cursor in place.
            lap.done("build menu art");
            ui.set_cursor_art(sf_ui::CursorArt::load(&mut loader));
            lap.done("cursor art");
            // The bind-point travel window (CUiTravel, CAMPAIGN-01-14) and its two strings
            // from the install's text table (0x11D1 / 0x1139).
            let (ok, cancel) = boot.catalogs.database.as_deref().map_or_else(
                || ("OK".to_string(), "Cancel".to_string()),
                |db| {
                    (
                        db.text(0x11D1, sf_data::language::text_language())
                            .unwrap_or_else(|| "OK".to_string()),
                        db.text(0x1139, sf_data::language::text_language())
                            .unwrap_or_else(|| "Cancel".to_string()),
                    )
                },
            );
            ui.set_travel_art(sf_ui::TravelArt::load(&mut loader), ok, cancel);
            lap.done("travel art");
            // A window thread that stopped (a panic) leaves the game without its HUD, as any
            // other failed HUD step does.
            let (options_window, menu_warm, panel) = options.join().ok()?;
            ui.set_options_window(options_window);
            let names = boot
                .catalogs
                .database
                .as_deref()
                .map(ingame::item_names)
                .unwrap_or_default();
            ui.set_inventory(panel, names);
            if let Some(db) = boot.catalogs.database.as_deref() {
                ui.set_scroll_placeholders(ingame::scroll_placeholders(db));
            }
            if let Some(db) = boot.catalogs.database.as_deref() {
                ui.set_unit_names(ingame::unit_names(db, sf_data::language::text_language()));
            }
            lap.done("names");
            let (window, trade) = characters.join().ok()?;
            lap.done("wait for the windows threads");
            // The merchant window (ITEM-01-8) and the set descriptions of the item tooltips.
            ui.set_trade_window(trade);
            if let Some(db) = boot.catalogs.database.as_deref() {
                ui.set_set_texts(ingame::set_texts(db, sf_data::language::text_language()));
            }
            let meta = boot
                .catalogs
                .database
                .as_ref()
                .map(|db| ingame::quest_meta(db, sf_data::language::text_language()))
                .unwrap_or_default();
            let notice = boot.strings.resolve(0x1B2C).map(str::to_string);
            ui.set_questbook(
                window,
                meta,
                QuestTexts::from_strings(&boot.strings),
                notice,
            );
            lap.done("set texts and questbook");
            ui.set_minimap(minimap);
            if let Some(db) = boot.catalogs.database.as_deref() {
                ui.set_character_data(
                    boot.catalogs.units.clone(),
                    sf_ui::AbilityNames::from_database(db, sf_data::language::text_language()),
                    ingame::item_requirements(db),
                    abilities,
                    name,
                );
                ui.set_sight_table(ingame::sight_table(db));
                ui.set_rune_catalog(boot.catalogs.heroes.clone());
                ui.set_plan_names(ingame::plan_names(db, sf_data::language::text_language()));
                if let Some(catalog) = boot.catalogs.spells.as_ref() {
                    let tipper = ingame::SpellTipper::new(
                        db,
                        &boot.strings,
                        catalog,
                        sf_data::language::text_language(),
                    );
                    ui.set_effect_texts(tipper.effect_texts());
                    ui.set_item_spell_tips(tipper.scroll_tips());
                }
            }
            // The art the HUD loads after its first frame (the spell icons of every re-listed
            // bar, the window-sized faces) comes from the same source the first frame's did: the
            // install's loose files and its paks, or the corpus. A bare folder reader found
            // none of the UI meshes in a shipped install (they are in its paks), and the command
            // row and the quick spell bar stayed empty (REGRESS hudreg19, the scenarios run with
            // a corpus and never saw it).
            let install_owned = install.to_path_buf();
            // The art source the font loads share (B3).
            let font_art = std::sync::Arc::clone(&art);
            if let Some(catalog) = boot.catalogs.spells.as_ref() {
                // The icon of each spell item, for the command row when the memory changes.
                let meshes = catalog
                    .item_spells()
                    .filter_map(|(item, spell)| {
                        let mesh = ingame::hero_spell_meshes(catalog, &[spell]).pop()??;
                        Some((item, mesh))
                    })
                    .collect();
                let source = std::sync::Arc::clone(&art);
                ui.set_spell_art(
                    std::sync::Arc::new(move || {
                        AssetLoader::new(super::SharedArt(std::sync::Arc::clone(&source)))
                            .with_hd_sheets(super::hdtextures::ui_sheets())
                    }),
                    meshes,
                );
                // What the heroes' memories hold is read here, not on the frame that selects the
                // hero (PERF-01-R27-perf207-6).
                ui.prepare_spell_icons(&mut loader, listable);
                lap.done("heroes' spell icons");
            }
            ui.set_font_source(Box::new(move |height| {
                // The faces load again on every window-height step and on a language switch; the
                // art source behind them is built once, not per load (B3: the paks were mounted
                // again each time).
                let mut loader =
                    super::font_loader(std::sync::Arc::clone(&font_art), &install_owned);
                let mut set = FontSet::load(&mut loader, height, HUD_FONTS).ok()?;
                set.load_label(&mut loader, height);
                Some(set)
            }));
            lap.done("tables");
            if crate::perf_probe::profiling() {
                let (read, decode, check, texels) = sf_ui::hd_sheet_cost();
                let (served, refused) = sf_ui::hd_sheet_counts();
                eprintln!(
                    "profile: HD UI sheets so far: {served} served, {refused} refused, {:.0} Mtexel, read {read:.0} ms, decode {decode:.0} ms, coverage check {check:.0} ms",
                    texels
                );
            }
            Some((ui, menu_warm))
        }
    })
}
impl Shell {
    pub(super) fn start_loading(&mut self) {
        // The prologue's hand-over (PLAY-01-17): a travel off the tutorial's map starts the
        // campaign with the hero the creation screen made, not the map's own avatar.
        self.prologue_hand_over();
        self.free_outcome = None;
        self.free_armed = false;
        self.free_teams_out = 0;
        self.free_fell.clear();
        self.free_fell_started = false;
        self.loading_shown = false;
        // A new load is a new map's scene, never the one still uploading for the map just left
        // (PERF-01-SCENE-47). Left set, it gated this load's worker off (`loading_step` returns
        // while it waits for the previous scene) and a third consecutive map change then never
        // built its world: `map.stem` stayed none for good.
        self.awaiting_scene = false;
        self.scene_handed_for_wait = false;
        // The campaign screen's inline save list belongs to that screen: a game started from it
        // must not keep its parsed rows for the next visit (a save written during the run was
        // missing from the hero list, round 47).
        if self
            .saveload
            .as_ref()
            .is_some_and(|ui| ui.window.style() == sf_ui::ListStyle::Pregame)
        {
            self.saveload = None;
        }
        // The screen's art is built for this load (a travel bar or the plain loading screen).
        self.loading_ui = None;
        // (A cloaked change keeps its freeze's picture: the prologue's hand-over leaves it no
        // travel, but the pan's last frame is still what the veil covers.)
        if self.travel.is_none() && self.cloak.is_none() {
            self.frozen_frame = None;
        }
        let art = if self.travel.is_some() {
            let mut loader = self.asset_loader();
            Some(sf_ui::loading::TravelBarArt::load(&mut loader))
        } else {
            None
        };
        self.travel_bar = self
            .travel
            .as_ref()
            .zip(art)
            .map(|(travel, art)| TravelBarState {
                art,
                map: travel.title.clone(),
                frames: 0,
            });
        self.profile_campaign_start("loading starts");
        self.prefetch_extro();
        self.enter(Phase::Loading);
    }

    /// Convert the campaign's extro in the background, once per campaign (VID-1): its Bink file
    /// has to become AV1 + Opus before it can play, minutes for the large ones, and the end of
    /// the campaign is where the player used to wait for that. Only a window run with a movie
    /// cache converts; a setup-converted install has nothing to do.
    fn prefetch_extro(&mut self) {
        if self.custom.is_some() {
            return;
        }
        let (Some(dir), Some(stem)) = (self.intro_cache.as_ref(), self.game_type.extro_stem())
        else {
            return;
        };
        if self
            .extro_prefetch
            .as_ref()
            .is_some_and(|(running, _)| running == stem)
        {
            return;
        }
        self.extro_prefetch = crate::intro::Prefetch::start(&self.options.install, dir, stem)
            .map(|p| (stem.to_string(), p));
        if self.extro_prefetch.is_some() {
            self.note(format!("videos/{stem}.bik is converted in the background"));
        }
    }

    /// The between-maps bar's destination and percentage, while it is up (the scenario probe
    /// reads it).
    pub(crate) fn travel_bar(&self) -> Option<(&str, u32)> {
        self.travel_bar
            .as_ref()
            .map(|b| (b.map.as_str(), b.progress()))
    }

    /// Loading -> InGame: the world, the avatar, the scene, the scripts, the game music.
    pub fn load_game(&mut self) -> R<()> {
        let load = self.load_request();
        let built = self.build_game(load.as_deref(), LoadNotice::None)?;
        self.finish_load(built);
        Ok(())
    }

    /// The save to load: `--load` for a start, never for a map change (CAMPAIGN-01-18).
    pub(super) fn load_request(&self) -> Option<PathBuf> {
        self.options.load.clone().filter(|_| self.travel.is_none())
    }

    /// The starter kit's building and unit plans, for the AI-player scenario fixture (RTS-01-17,
    /// AI-01-26): what a new game's board holds.
    pub(crate) fn plan_kit(&self) -> Option<sf_game::rts::PlanKit> {
        self.boot.as_ref()?.catalogs.plan_kit.clone()
    }

    /// The **mod's** loading-screen mesh for the map this load is building (DOC-05): the enabled
    /// mods' `sfsf/screens.json`, merged in load order, looked up by the map's stem
    /// (`sf_mod::screens::lookup`, SFSF's own name rule). `None`: no mod names this map, and the
    /// slot's campaign picture stands.
    ///
    /// The map is the one this load will build: a prepared map change's destination, else the
    /// start [`Shell::map_path`] resolves - which includes the campaign slot's own map when the
    /// menu started a campaign and `options.map` is still unset at the moment the screen is
    /// built.
    pub(crate) fn mod_loading_screen(&self) -> Option<String> {
        let map = match &self.travel {
            Some(travel) => travel.map.clone(),
            None => self.map_path(),
        };
        let stem = map.file_stem()?.to_string_lossy().to_string();
        let set = sf_mod::ModSet::resolve(&sf_mod::mods_root(&self.options.install));
        let entries = match set.sfsf_screens() {
            Ok(entries) => entries,
            Err(e) => {
                eprintln!("spellforce: note: the mods' loading screens are not read: {e}");
                return None;
            }
        };
        sf_mod::screens::lookup(&entries, &stem).map(str::to_string)
    }

    /// The plan board and rune board a free game's computer seat starts with: the multiplayer
    /// hero template's (`figure_template\predefined\pdm_*`, r68; AI-02-13b). A scenario's
    /// `setup computer` uses the same boards as the free game's own start, so a seat of a dark or
    /// orc race has plans to build and to train from - the campaign kit `SK_ALL` holds human
    /// plans only (PLAY-01-07).
    #[allow(clippy::type_complexity)]
    pub(crate) fn computer_seat_boards(
        &self,
        owner: u16,
    ) -> Option<(
        sf_game::rts::PlanKit,
        Vec<(sf_game::heroes::BoardSlot, u16)>,
    )> {
        let boot = self.boot.as_ref()?;
        let (hero, _) = super::freegame::computer_template(boot, owner)?;
        Some((hero.plans.clone(), hero.kit.runeboard.clone()))
    }

    /// The RTS tables a free-game seat builds from (`RTS-01`): the catalog of buildings, costs and
    /// units, and the footprints new buildings are stamped with. A map a scenario starts as a
    /// campaign carries the map's RTS objects but not these tables; `setup computer` fills them so
    /// the seat has a build order at all.
    pub(crate) fn rts_tables(
        &self,
    ) -> Option<(
        std::sync::Arc<sf_game::rts::RtsCatalog>,
        Option<std::sync::Arc<sf_game::footprint::FootprintCatalog>>,
    )> {
        let boot = self.boot.as_ref()?;
        // A campaign start may not have built the RTS catalogue (only a free game's start needs
        // it); it is derived from the same `GameData.cff` the rest of the tables come from.
        let rts = match boot.catalogs.rts.clone() {
            Some(rts) => rts,
            None => {
                let db = boot.catalogs.database.as_deref()?;
                std::sync::Arc::new(sf_game::rts::RtsCatalog::from_database(db))
            }
        };
        Some((rts, boot.catalogs.footprints_shared.clone()))
    }

    /// The shell the loading worker builds the game with: a fresh one that holds the player's
    /// `settings`, never the shipped defaults. The worker opens the art and reads the HD textures
    /// and HD models switches through them ([`super::hdtextures::apply`]).
    pub(super) fn load_worker(options: ShellOptions, settings: sf_ui::Settings) -> Shell {
        let mut worker = Shell::new(options);
        worker.settings = settings;
        worker
    }

    /// The HUD's sheet cache for a build with the current art: kept across loads while the
    /// layers, the HD setting and the mod set are the same, so a quickload or a map change takes
    /// the sheets the running game's HUD still holds. A change of any of them starts an empty
    /// one.
    pub(super) fn ui_sheet_cache(&self) -> sf_ui::SheetCache {
        let set = sf_mod::ModSet::resolve(&sf_mod::mods_root(&self.options.install));
        let key = format!(
            "{}|{}|{:?}|{:?}|{}|{set:?}",
            sf_assets::gamedata::layers_generation(),
            super::hdtextures::enabled(self.settings()),
            self.options.install,
            self.options.corpus,
            sf_data::language::text_language(),
        );
        let Ok(mut held) = self.ui_sheets.lock() else {
            return sf_ui::SheetCache::default();
        };
        if held.as_ref().is_none_or(|(k, _)| *k != key) {
            *held = Some((key, sf_ui::SheetCache::default()));
        }
        held.as_ref()
            .map(|(_, cache)| cache.clone())
            .unwrap_or_default()
    }

    /// Start building the game on a worker thread. The shell's boot data moves to the worker
    /// and comes back with the result; nothing else of the shell is touched meanwhile.
    pub(super) fn spawn_load(&mut self) {
        self.profile_campaign_start("load worker spawned");
        let Some(boot) = self.boot.take() else {
            self.note("loading failed: loading needs boot");
            self.exit = true;
            return;
        };
        let options = self.options.clone();
        let avatar = self.avatar.clone();
        let tutorial = self.tutorial;
        let travel = self.travel.clone();
        let game_type = self.game_type;
        let sotp_side = self.sotp_side;
        let sotp_template = self.sotp_template.clone();
        let start_template = self.start_template.clone();
        let imported = self.imported;
        let import_carry = self.import_carry.clone();
        let free_start = self.free_start.clone();
        let mp_resume_me = self.mp_resume_me;
        let mp_cards = self.mp_cards.clone();
        let load = self.load_request();
        // The window's size at the click: the worker paints the HUD once at it while the scene
        // uploads (PERF-01-FIRST-61).
        let viewport = self.last_viewport;
        let ui_sheets = self.ui_sheets.clone();
        // The player's settings go with the job: a fresh `Shell` holds the shipped defaults, and
        // the worker reads the HD textures and HD models switches while it opens the art. With the
        // defaults it built the art HD-on while the window then applied the file's HD-off, so the
        // scene's texture shapes (converted) disagreed with the files uploaded (HD) and every
        // streamed object drew as a black placeholder (round 48, vis-quality).
        let settings = self.settings.clone();
        // The tuning (the mods and the rules they resolved, `docs/MODS.md` 6.2) belongs to the
        // world the worker builds: it applies it before the first tick and every save of that
        // world records it. Without it, a worker-built game ran the shipped defaults while the
        // shell's save list compared against the player's mods (round 48).
        let tuning_rules = self.tuning_rules;
        let tuning_mods = self.tuning_mods.clone();
        let job = Handoff((boot, options, avatar));
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("loading".into())
            .stack_size(64 << 20)
            .spawn(move || {
                let Handoff((boot, options, avatar)) = job;
                let mut worker = Shell::load_worker(options, settings);
                worker.boot = Some(boot);
                worker.avatar = avatar;
                worker.tuning_rules = tuning_rules;
                worker.tuning_mods = tuning_mods;
                worker.tutorial = tutorial;
                worker.travel = travel;
                worker.game_type = game_type;
                worker.sotp_side = sotp_side;
                worker.sotp_template = sotp_template;
                worker.start_template = start_template;
                worker.imported = imported;
                worker.import_carry = import_carry;
                worker.free_start = free_start;
                worker.mp_resume_me = mp_resume_me;
                worker.mp_cards = mp_cards;
                worker.last_viewport = viewport;
                worker.ui_sheets = ui_sheets;
                let built = worker.build_game(load.as_deref(), LoadNotice::None);
                let Some(boot) = worker.boot.take() else {
                    return;
                };
                let _ = tx.send(Handoff((boot, built)));
            });
        match spawned {
            Ok(_) => self.load_job = Some(rx),
            Err(e) => {
                self.note(format!("loading failed: cannot start the worker: {e}"));
                self.exit = true;
            }
        }
    }

    /// Collect the worker's game when it is done. `None`: still building.
    pub(super) fn poll_load(&mut self) -> Option<R<Built>> {
        use std::sync::mpsc::TryRecvError;
        let rx = self.load_job.as_ref()?;
        match rx.try_recv() {
            Ok(Handoff((boot, built))) => {
                self.load_job = None;
                self.boot = Some(boot);
                Some(built)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.load_job = None;
                Some(Err(err(ErrorKind::Internal, "the loading worker stopped")))
            }
        }
    }

    /// Install a built game and enter InGame.
    pub(super) fn finish_load(&mut self, built: Built) {
        let traveling = self.travel.is_some();
        let load = self.options.load.clone();
        let map = built.map.clone();
        let total = clock_ms(&built.phases);
        self.profile_campaign_start("world built");
        self.note(format!(
            "load of {} in {} phases, {} ms: {}",
            map.display(),
            built.phases.len(),
            (total * 10.0).round() / 10.0,
            built
                .phases
                .iter()
                .map(|(name, ms)| format!("{name} {} ms", (ms * 10.0).round() / 10.0))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        self.install_game(built);
        // The cloaked transition's wall cost, pan to install (CAMPAIGN-01-20): the load's own
        // rows are the `load_phases` print, the presented seam is this number.
        if let Some(since) = self.cloak_since.take() {
            let ms = since.elapsed().as_secs_f64() * 1000.0;
            self.last_cloak_total_ms = ms;
            self.note(format!(
                "cloak cost: the map change took {ms:.0} ms of wall time (pan + freeze)"
            ));
        }
        if load.is_none() {
            if let Some(avatar) = &self.avatar {
                self.player = avatar.name.clone();
            }
        }
        // The hero played last is the next start's preselected one (r70).
        let played = self.player.clone();
        self.remember_avatar(&played);
        // The next campaign screen opens on that hero again, whatever the arrows showed before.
        self.pregame_heroes.touched = false;
        if traveling {
            // The new map is now the map: a quicksave is a fresh save of it (CAMPAIGN-01-18),
            // and `--load` must not drag the old save in on the next load.
            self.options.map = Some(map.clone());
            self.options.load = None;
            self.travel = None;
            self.loading_ui = None;
        }
        self.travel_bar = None;
        self.frozen_frame = None;
        // The cloak's pull back out to play (CAMPAIGN-01-20 draft): the new game gets its
        // arrival flight before its first frame draws. A travel not under the cloak is left to
        // the plain flow (`cloak_arrive` checks the option and the cloak leg).
        self.cloak_arrive();
        self.set_game_music(&map);
        if self.pending_scene.is_some() && self.async_load {
            // The map's scene goes to the window before the first 3-D frame: the loading screen
            // stays up while its textures upload in slices, and `scene_uploaded` enters the game
            // (PERF-01-SCENE-47). A headless run has no window to upload in: it enters at once
            // with the scene it built, exactly as before.
            self.awaiting_scene = true;
        } else {
            self.enter(Phase::InGame);
        }
    }

    /// The roots a save's or a portal's map path resolves under: the active custom campaign's
    /// payload, then each mod folder (the later mod first), then the unpacked tree and the
    /// install. A map only the campaign or a mod carries is found before the base copies.
    pub(super) fn map_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Some(c) = self.custom.as_ref() {
            roots.push(c.payload_root.clone());
        }
        let set = sf_mod::ModSet::resolve(&sf_mod::mods_root(&self.options.install));
        roots.extend(set.map_roots());
        roots.extend(self.options.corpus.iter().cloned());
        roots.push(self.options.install.clone());
        // OpenForce's own game folder holds the setup's `map.ofpak` (a copy of the install's maps
        // made by "Pack data folders"); the install's loose maps come first, the pack serves a
        // folder that has none.
        if let Some(gamedata) = sf_assets::GamedataDir::resolve() {
            let root = gamedata.root().to_path_buf();
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        roots
    }

    /// The bindstones' own names (UI-01-72): each platform's map carries its named places in
    /// chunk `0x37`; their texts come from the text table. A map that cannot be read names none.
    fn load_bind_labels(&self, game: &mut Game, boot: &Boot) {
        let Some(db) = boot.catalogs.database.as_deref() else {
            return;
        };
        for platform in game.bind_platforms() {
            let Some(file) = boot.catalogs.campaign.map_file(platform) else {
                continue;
            };
            let Ok(path) = self.resolve_map_file(file) else {
                continue;
            };
            let Ok(doc) = sf_map::MapDocument::load(&path) else {
                continue;
            };
            let entries: Vec<(u16, u16, u16)> = doc
                .views
                .start_points
                .iter()
                .map(|p| (p.w0, p.w1, u16::try_from(p.w2 & 0xFFFF).unwrap_or(0)))
                .collect();
            let texts = entries
                .iter()
                .filter_map(|&(_, _, id)| Some((id, db.text_now(id)?)))
                .collect();
            game.set_bind_labels(platform, sf_game::BindLabels::new(entries), texts);
        }
    }

    /// Build a game: from the save at `load`, else a fresh Greyfell. Nothing of the shell changes
    /// until [`Shell::install_game`], so a failed quickload leaves the running game alone.
    pub(super) fn build_game(&self, load: Option<&Path>, notice: LoadNotice) -> R<Built> {
        let Some(boot) = self.boot.as_ref() else {
            return Err(err(ErrorKind::Schema, "loading needs boot"));
        };
        let install = self.options.install.clone();
        // The running set's mod-set hash, which a save records and a load compares
        // (`docs/MODS.md` 6.2). It is asked for here — a game is starting, not a boot to the menu —
        // and never at boot, where hashing a package made before the index's `stream` line would
        // read every entry of it (lane modboot19).
        let mods_hash = self.mods_hash();
        let mut phases = PhaseTimer::new();
        // The dump a revisit overlaid (CAMPAIGN-01-09): the map's figures, buildings, RTS state,
        // clock and loot are in the world; the app restores its scripts and fog below.
        let mut applied: Option<PlatformDump> = None;
        // What the revisit could not restore, for the player (see [Built::lost_state]).
        let mut lost_state: Vec<String> = Vec::new();
        // The name a fresh start's hero carries when it does not come from the creation screen:
        // the tutorial template's `[Character] Name` ("Tahira"). A created hero's name is
        // `self.avatar`'s; a loaded save's is in the save.
        let mut start_name: Option<String> = None;
        // The template a fresh start's hero was built from (the SotP or free-game one): its
        // ability slots are the spell bar's (SPELL-01-03), as the prologue hero's are.
        let mut fresh_template: Option<play::TemplateHero> = None;
        // A custom campaign's `[Spells]` block, when it carries one (SAV-10): the spell preset the
        // start's bar and book are filled from.
        let mut custom_spell_kit: Option<sf_game::avatar::StarterKit> = None;
        // A multiplayer free game (MP-01-20b): owner 1's hero card as the creation screen's
        // choice, and this window's own owner. `None` / 1 in a single game.
        let mp_one_card = self
            .free_start
            .as_ref()
            .and_then(|s| s.mp.as_ref())
            .filter(|_| load.is_none() && self.travel.is_none())
            .and_then(|mp| mp.heroes.get(&1));
        // The character save that card carries, when owner 1's hero was imported (NET-04): the
        // hero is built from it on every peer, as a solo import is built from its file.
        let mp_one_import = mp_one_card.and_then(super::freegame::card_import);
        let mp_one: Option<AvatarChoice> = mp_one_card.map(super::lobby::choice_of_card);
        let (mut world, map, session, hero, placed) = match load {
            Some(path) => {
                let loaded = saves::load_save(path, &boot.catalogs, &self.map_roots())?;
                let (mut world, map) = (loaded.world, loaded.map);
                // The rules this run resolved (a save holds state, not rules): the loaded world
                // runs them, and a save made under another mod set is reported (`docs/MODS.md` 6.2).
                world.apply_tuning(
                    self.tuning_rules,
                    self.tuning_mods.clone(),
                    mods_hash.clone(),
                );
                if let Some(saved) = loaded.session.saved_tuning() {
                    // The allied-auras rule is part of the game, not of the player's file: the
                    // save's value runs (a mod's forced value still wins), so an old save runs
                    // the engine's rule and a save made with the row on keeps it. Restored
                    // before the comparison below, so a save made with the rule on matches.
                    world.rules.allied_auras = saved.allied_auras || self.tuning_rules.allied_auras;
                    if let Some(warning) = saved.mismatch(&world) {
                        self.note(format!("save: {warning}"));
                    }
                }
                // A free game's savegame is listed with the campaign's (FREEGAME-01-03: both lie
                // in `save\`): picked there it is still a free game - no platform scripts, its
                // computer seats, its outcome. Its world says so (the saved session kind), or an
                // older save's map lies in the free game's folder (`map\LanFreeGame\`); the shell
                // takes the game type from the world when it installs the game.
                if saves::is_free_game_map(&map.to_string_lossy()) {
                    world.set_free_game(true);
                }
                // A checkpoint of a multiplayer game (MP-01-21): the other humans' own records
                // are rebuilt from their cards (the same on every peer), and this window
                // controls its own owner's avatar, not the one the save marks as the player's.
                if self.mp_resume_me.is_some() {
                    self.restore_human_records(&mut world, boot);
                }
                let hero = match self.mp_resume_me.and_then(|me| world.avatar_of(me)) {
                    Some(own) => own,
                    None => hero_of_loaded(&world)?,
                };
                let placed = world.figures().filter(|(_, f)| !f.is_free()).count();
                (world, map, Some(loaded.session), hero, placed)
            }
            None => {
                if let Some(travel) = self.travel.clone() {
                    // A map change (CAMPAIGN-01-18): the portal's map, built from its `.map`,
                    // then the map's own dump if the campaign has been here (SAVE-01-09: map
                    // first, overlay second), then the player's carried state at the arrival
                    // cell (table 2053's target, CAMPAIGN-01-12).
                    let map = travel.map;
                    let dump = travel.dump.clone();
                    // What the map just left could not keep, told on this map's arrival.
                    lost_state.extend(travel.lost.iter().cloned());
                    let loaded = play::build_world(&map, &boot.catalogs)?;
                    let mut world = loaded.world;
                    world.apply_tuning(
                        self.tuning_rules,
                        self.tuning_mods.clone(),
                        mods_hash.clone(),
                    );
                    // The dump goes onto the world, or the map is a first visit whole: never a
                    // half-changed world with the init scripts run over it (REVISIT-005).
                    let overlay = overlay_dump(
                        &mut world,
                        dump.as_ref(),
                        !self.options.no_scripts,
                        &mut || {
                            let again = play::build_world(&map, &boot.catalogs)?;
                            let mut fresh = again.world;
                            fresh.apply_tuning(
                                self.tuning_rules,
                                self.tuning_mods.clone(),
                                mods_hash.clone(),
                            );
                            Ok(fresh)
                        },
                    )?;
                    for line in &overlay.lost {
                        self.note(format!("note: {line}"));
                    }
                    lost_state.extend(overlay.lost);
                    applied = overlay.applied;
                    // A kept map entered again: the engine tops its deposits up and lets cut
                    // trees grow back, for a map change only, never a savegame's load
                    // (0x005B8D60 -> 0x006BC680, RTS-01-16). Before the avatar arrives.
                    if applied.is_some() {
                        world.return_to_map();
                    }
                    let hero = world
                        .give_player_carry(travel.carry, travel.arrival)
                        .ok_or_else(|| {
                            err(
                                ErrorKind::Limit,
                                format!(
                                    "{}: the figure table is full; no room for the avatar",
                                    map.display()
                                ),
                            )
                        })?;
                    self.note(format!(
                        "map change: platform {} ({}), the avatar at ({}, {}){}",
                        travel.platform,
                        map.display(),
                        travel.arrival.x,
                        travel.arrival.y,
                        if applied.is_some() {
                            ", the map's dump overlaid"
                        } else {
                            ""
                        }
                    ));
                    (world, map, None, hero, loaded.placed)
                } else {
                    let map = self.map_path();
                    // A free game's seats play the races the stage chose (FACTION-02-4): their
                    // monuments are re-kinded before the world is built. Campaign maps never.
                    let seat_kinds: Vec<Option<u16>> = match (&self.game_type, &self.free_start) {
                        (GameType::FreeGame, Some(start)) => {
                            start.chosen_kinds(&super::freegame::mod_races(&boot.catalogs))
                        }
                        _ => Vec::new(),
                    };
                    let loaded = play::build_world_with(&map, &boot.catalogs, &seat_kinds)?;
                    let mut world = loaded.world;
                    world.apply_tuning(
                        self.tuning_rules,
                        self.tuning_mods.clone(),
                        mods_hash.clone(),
                    );
                    // The rule (SCRIPT-01-14): the avatar stands at the map's campaign start.
                    let hero_at = self
                        .options
                        .hero_at
                        .or_else(|| {
                            self.options
                                .talk
                                .map(|_| sf_game::Cell::new(T001_HERO_START.0, T001_HERO_START.1))
                        })
                        .or(loaded.start_point);
                    // The avatar of the creation screen (the default hero when it was skipped).
                    // A multiplayer game builds owner 1's hero from owner 1's lobby card on every
                    // peer, never from this window's own state (MP-01-20b) - and from the
                    // character save the card carries when it is an imported hero (NET-04).
                    let choice = mp_one_import
                        .as_ref()
                        .map(|carry| carry.choice.clone())
                        .or_else(|| mp_one.clone())
                        .or_else(|| self.avatar.clone())
                        .unwrap_or_default();
                    let origin = sf_game::Cell::new(0, 0);
                    let template: Option<(&play::TemplateHero, String)> =
                        if let Some(stem) = self.start_template.as_deref() {
                            // A predefined start (round 47, item 12): the hero is the picked
                            // shipped template, named by the creation screen's edit.
                            match boot.catalogs.predefined.get(stem) {
                                Some(hero) => Some((hero, choice.name.clone())),
                                None => {
                                    return Err(err(
                                        ErrorKind::Schema,
                                        format!(
                                        "the predefined template {stem}.des is not in the install"
                                    ),
                                    ))
                                }
                            }
                        } else {
                            match (&self.game_type, self.sotp_template.as_deref()) {
                                // A created SotP hero is given its own predefined template
                                // (PLAY-01-09: the level-28 `PDC3_…` family, the side's suffix).
                                (GameType::ShadowOfThePhoenix, Some(stem)) => {
                                    match boot.catalogs.predefined.get(stem) {
                                        Some(hero) => Some((hero, choice.name.clone())),
                                        None => {
                                            return Err(err(
                                                ErrorKind::Schema,
                                                format!(
                                "the predefined template {stem}.des is not in the install"
                            ),
                                            ))
                                        }
                                    }
                                }
                                // A free game starts on the hero of its hero step (UI-01-66: the
                                // created or imported avatar), or on the predefined template the
                                // lobby chose (PLAY-01-03 code 8); a launch that skipped both takes
                                // the first shipped template.
                                (GameType::FreeGame, _) => self
                                    .free_start
                                    .as_ref()
                                    .map(|f| f.setup.template.as_str())
                                    .filter(|t| !t.is_empty())
                                    .or((self.avatar.is_none() && mp_one.is_none())
                                        .then_some(FREE_GAME_TEMPLATE))
                                    .and_then(|t| {
                                        boot.catalogs.predefined.get(t).map(|hero| {
                                            let name = super::freegame::free_hero_name(
                                                boot.catalogs.database.as_deref(),
                                                t,
                                                &hero.choice.name,
                                            );
                                            (hero, name)
                                        })
                                    }),
                                // The other slots start from the creation screen's hero; an
                                // imported SotP hero (no template) does too (PLAY-01-10).
                                _ => None,
                            }
                        };
                    let figure = if let Some((hero, name)) = &template {
                        // The hero's label in the game is the template's name (r60: the free
                        // game's predefined avatar, in the install language).
                        start_name = Some(name.clone());
                        boot.catalogs.template_avatar(hero, name, origin)
                    } else if self.tutorial {
                        // The tutorial's hero: the template's sheet and the items it wears. Its
                        // `[Character]` name ("Tahira") is the hero's, not a fallback.
                        boot.catalogs
                            .tutorial_avatar(origin)
                            .map(|(figure, choice)| {
                                start_name = Some(choice.name);
                                figure
                            })
                            .or_else(|| boot.catalogs.new_avatar(&choice, origin))
                    } else {
                        // A custom campaign's own starter kit wears its `[Equipment]` over the
                        // school kit's (a slot the campaign names takes the campaign's item):
                        // SAV-10/MOD-02-24, the last preset read is the campaign's.
                        let custom_starter = self
                            .custom
                            .as_ref()
                            .and_then(|c| c.kit.as_ref())
                            .map(|k| &k.starter);
                        boot.catalogs
                            .new_avatar_with(&choice, custom_starter, origin)
                    };
                    // The campaign kit's `[Spells]` are the start's preset when it carries any
                    // (below, at the spell bar); an empty block keeps the school kit's.
                    custom_spell_kit = self
                        .custom
                        .as_ref()
                        .and_then(|c| c.kit.as_ref())
                        .map(|k| k.starter.clone())
                        .filter(|k| !k.spellbook.is_empty() || !k.memorized.is_empty());
                    let hero = play::choose_hero(&mut world, None, hero_at, figure)?;
                    // The first placement binds the player to the map's start and hands it the
                    // bindstone there (CAMPAIGN-01-13/-16b). A free game's start is the seat's own
                    // (below).
                    if !matches!(self.game_type, GameType::FreeGame) && world.platform != 0 {
                        if let Some(start) = world.map_start {
                            world.bind_at_start(play::HERO_OWNER, start);
                        }
                    }
                    // The player database's hero progress exists from the start (level 1, no
                    // experience): the engine's player has it, a save writes it into the hero
                    // block and a load reads it back, so a new game without it would gain the
                    // entry on the first load (SAVE-01-T18).
                    if world.xp.hero(play::HERO_OWNER).is_none() {
                        let level = world.figure(hero).map_or(1, |f| f.level.max(1));
                        world.xp.set_hero(
                            play::HERO_OWNER,
                            sf_game::experience::HeroProgress {
                                level,
                                ..Default::default()
                            },
                        );
                    }
                    // The character sheet's worn set exists from the start too: the engine's player
                    // database keeps the avatar's worn items (`0x7DA`), a save writes the sheet and
                    // a load reads it back, so a new game without it would gain the entry on the
                    // first load (SAVE-01-T18).
                    if !world.heroes.equipment.contains_key(&(play::HERO_OWNER, 0)) {
                        if let Some(worn) = world.figure(hero).map(|f| f.equipment) {
                            world.heroes.equipment.insert((play::HERO_OWNER, 0), worn);
                        }
                    }
                    // The player's statistics record exists from the start (SAVE-01-T27): the
                    // engine's avatar placement `0x006BA730` creates it and writes the lobby team
                    // from the player's global id (`0x0074CE10` with `0x006A26A0`; 100 for the
                    // human), a save writes the record and a load reads it back, so a new game
                    // without it would gain the entry on the first load. A free game's seats get
                    // theirs through `World::add_computer_seat`.
                    world.start_player_stats(play::HERO_OWNER);
                    // A free game binds its player to the **start point it was given** - the seat's
                    // own start cell: `AppMenu::StartGame` 0x00599040 tests the free-game flag
                    // (getter 0x00576530) and, when it is set, takes the initial bind point from the
                    // caller's start point (`LAB_005993fe`: local_58/local_54 = param_6/param_7)
                    // instead of the campaign's first chunk-`0x1E` `0x301` (CAMPAIGN-01-B3). Without
                    // it a death with no stone claimed had no place to return to at all (pt-free3
                    // F3-6: Esc did nothing, no rebirth; the campaign rule is skipped for a
                    // free-game map, whose platform is 0 until its scripts load).
                    if matches!(self.game_type, GameType::FreeGame) {
                        let seat = hero_at.or(world.map_start);
                        if let Some(cell) = seat {
                            world.map_start = Some(cell);
                            world.bind_at_start(play::HERO_OWNER, cell);
                        }
                    }
                    // An avatar of the original game keeps its sheet, worn items, purse, bag,
                    // experience and spells (SAVE-01-I1). The free game's hero step carries one
                    // too - a character save picked on its pre-load list is start code 7, start
                    // mode 3 (PLAY-01-03/-07; FREEGAME-01-03) - unless the stage's ready-made
                    // template replaced it (the lobby's "Ready-made" avatar). A multiplayer game
                    // builds owner 1's hero from owner 1's lobby card on every peer (MP-01-20b),
                    // and from the character save that card carries when the hero was imported
                    // (NET-04) - never from this window's own import.
                    let imported = self.imported && template.is_none() && mp_one.is_none();
                    // The avatar-type word the fresh save writes into the hero block (`+0xD2`,
                    // SAVE-01-63/-81): in a multiplayer lobby game every human player's hero
                    // record carries the lobby's type - 1 in a co-op game (the friendly group
                    // whose kill experience is shared; 0x005832D0 with the free-game flag set)
                    // and 2 on a versus map (the LAN versus lobby, 0x005969C0) - which is also
                    // the group key the kill reward reads (FIG-STAT-T6 rule 2). Otherwise 3/4/7
                    // for campaign slots 0/1/2 (0x00584FA0 -> 0x005A1A80), 7 for an imported hero
                    // (0x0058A140), the starter block's 3 in a single free game.
                    world.avatar_type = if mp_one.is_some() {
                        if saves::is_versus_map(&map) {
                            2
                        } else {
                            1
                        }
                    } else if imported {
                        7
                    } else {
                        match self.game_type {
                            GameType::OrderOfDawn => 3,
                            GameType::BreathOfWinter => 4,
                            GameType::ShadowOfThePhoenix => 7,
                            GameType::FreeGame => 3,
                        }
                    };
                    // The import fills the rune board and makes its heroes, so the hero tables
                    // come first.
                    world.heroes.catalog = boot.catalogs.heroes.clone();
                    if let Some(carry) = self.import_carry.as_deref().filter(|_| imported) {
                        crate::saves::apply_import(
                            &mut world,
                            hero,
                            boot.catalogs.units.as_deref(),
                            carry,
                        );
                    } else if let Some(carry) = mp_one_import.as_ref() {
                        // Owner 1's hero is the character save its lobby card carries (NET-04):
                        // the same sheet, level, worn set, purse, bag and spell bar every peer
                        // builds for the other humans from their cards.
                        crate::saves::apply_import(
                            &mut world,
                            hero,
                            boot.catalogs.units.as_deref(),
                            carry,
                        );
                    }
                    // A campaign game starts with the **slot's** kit on the board (PLAY-01-07's
                    // table: slot 0 `SK_ALL.des`, slot 1 `SK_all_addoncampaign.des`, co-op
                    // `SK_all_coop.des`), whatever way the hero was made - created on the screen
                    // or picked from the predefined panel; slot 2's own template carries its
                    // six-race set (PLAY-01-09). An imported hero takes none: it brings its own
                    // plan pages (start mode 3, PLAY-01-10, SAVE-01-81). The prologue uses the
                    // tutorial template's own `[Plans]`.
                    // The predefined base-campaign templates (`pds_*`/`pdc_*`) carry no `[Plans]`,
                    // so taking the template's set first left them with an empty board while a
                    // created hero had the slot's (bowfix report (a), pt-bow2 B3).
                    let custom_kit = self.custom.as_ref().and_then(|c| c.kit.as_ref());
                    let slot_kit = match self.game_type.kit_stem() {
                        Some("sk_all_addoncampaign") => boot.catalogs.plan_kit_addon.as_ref(),
                        _ => boot.catalogs.plan_kit.as_ref(),
                    };
                    let plans = if self.tutorial {
                        boot.catalogs.tutorial.as_ref().map(|t| &t.plans)
                    } else if imported || mp_one_import.is_some() {
                        None
                    } else if matches!(self.game_type, GameType::FreeGame) {
                        // Every free-game seat holds a plan board (R7): the lobby avatar's own,
                        // else the free-game template's; a created hero plays the seat's board
                        // too, since a free game has no campaign kit (see `free_game_plans`).
                        let seat = boot
                            .catalogs
                            .predefined
                            .get(FREE_GAME_TEMPLATE)
                            .or_else(|| {
                                boot.catalogs
                                    .predefined
                                    .values()
                                    .find(|hero| !hero.plans.is_empty())
                            });
                        super::freegame::free_game_plans(
                            template.as_ref().map(|(hero, _)| *hero),
                            seat,
                        )
                    } else if let Some(kit) = custom_kit {
                        // A custom campaign's own starter kit (MOD-02-24).
                        Some(&kit.plans).filter(|k| !k.is_empty())
                    } else if matches!(self.game_type, GameType::ShadowOfThePhoenix) {
                        // Slot 2: the character's own template carries the set (PLAY-01-07,
                        // PLAY-01-09); a template without one takes the add-on set.
                        template
                            .as_ref()
                            .and_then(|(hero, _)| Some(&hero.plans).filter(|k| !k.is_empty()))
                            .or(boot.catalogs.plan_kit_addon.as_ref())
                    } else {
                        slot_kit
                    };
                    if let Some(kit) = plans {
                        world.apply_plan_kit(play::HERO_OWNER, kit);
                    }
                    // A free game's board holds the six races' complete plans; a faction of the
                    // race table that plays another race's tables gets its own the same way
                    // (FACTION-01, ours; nothing without such a faction).
                    if matches!(self.game_type, GameType::FreeGame) {
                        world.give_faction_plans(play::HERO_OWNER);
                    }
                    // And the kit's rune board (HERO-01-02): the slot kit's, the SotP
                    // template's own five companions; an imported hero brought its own above, and
                    // a free game takes only its template's.
                    let runes = if self.tutorial {
                        None
                    } else if matches!(self.game_type, GameType::FreeGame) {
                        template.as_ref().map(|(hero, _)| &hero.kit.runeboard)
                    } else if self.imported {
                        None
                    } else if let Some(kit) = custom_kit {
                        Some(&kit.starter.runeboard)
                    } else if matches!(self.game_type, GameType::ShadowOfThePhoenix) {
                        template
                            .as_ref()
                            .map(|(hero, _)| &hero.kit.runeboard)
                            .filter(|b| !b.is_empty())
                            .or(Some(&boot.catalogs.rune_kit_addon))
                    } else {
                        match self.game_type.kit_stem() {
                            Some("sk_all_addoncampaign") => Some(&boot.catalogs.rune_kit_addon),
                            _ => Some(&boot.catalogs.rune_kit),
                        }
                    };
                    if let Some(board) = runes {
                        world.start_rune_board(play::HERO_OWNER, board);
                    }
                    // The template's own purse (PLAY-01-23): the engine's character loader
                    // (`0x0059E820`) reads `[Character] Gold`, `Silver` and `Copper` into the
                    // hero block's words `+0xA9`/`+0xA5`/`+0xA1`, so a predefined or SotP-template
                    // start carries the template's money (a created hero's template carries
                    // none of the three, and starts with an empty purse).
                    if let Some((hero, _)) = &template {
                        if hero.wallet_copper != 0 {
                            world.loot.set_copper(play::HERO_OWNER, hero.wallet_copper);
                        }
                    }
                    // The SotP side item (PLAY-01-09): the granted item of the chosen side, when
                    // the template does not already wear it (`pdc3_01p` carries the Phoenix Stone
                    // through `[Misc]`, whose semantics are open; the others wear theirs) and the
                    // imported hero did not bring it (SAVE-01-81).
                    if let Some(item) = self.game_type.side_item(self.sotp_side) {
                        let worn = world
                            .figure(hero)
                            .is_some_and(|f| f.equipment.contains(&item));
                        let carried = world
                            .figure(hero)
                            .and_then(|f| world.loot.inventory(f.owner))
                            .is_some_and(|bag| bag.entries.iter().any(|e| e.item == item));
                        if !worn && !carried {
                            let owner = world
                                .figure(hero)
                                .map(|f| f.owner)
                                .unwrap_or(play::HERO_OWNER);
                            let mut bag = world.loot.inventory(owner).cloned().unwrap_or_default();
                            bag.add(item, 1, false);
                            world.loot.set_inventory(owner, bag);
                        }
                    }
                    if self.game_type == GameType::FreeGame {
                        // The session is a free game (AI-01-27): a true AI player may be chosen.
                        world.set_free_game(true);
                        world.set_difficulty(self.free_engine_difficulty());
                        self.add_free_game_players(&mut world, boot);
                    }
                    fresh_template = template.map(|(hero, _)| hero.clone());
                    (world, map, None, hero, loaded.placed)
                }
            }
        };
        // The rest of the build reads the save's dumps again (the HUD's hero name, the camera,
        // the seats): they are kept until it ends (PERF-01-98).
        let _dumps = session.as_ref().map(|s| s.source().memo_dumps());
        // A new campaign got the loot tables from the world builder; a loaded world gets them
        // here (the save holds the purses and corpses, not the tables).
        phases.done(if load.is_some() { "save" } else { "map build" });
        if world.loot.catalog.is_none() {
            world.loot.catalog = boot.catalogs.loot.clone();
        }
        // The battle AI's rules and the spells, for a loaded world as for a new one.
        boot.catalogs.arm_world(&mut world);
        // The hero's spell bar (SPELL-01-03): a template hero's own ten slots (the prologue's
        // hero, the SotP family), an imported hero's ten slots from its character save (start
        // mode 3 keeps the ability levels the block carries), else the new character's sheet.
        let import_slots = self
            .import_carry
            .as_deref()
            .filter(|_| self.imported && fresh_template.is_none() && mp_one.is_none())
            .or(mp_one_import.as_ref())
            .map(|carry| carry.abilities.as_slice());
        let abilities = hero_abilities(
            session.as_ref(),
            mp_one.as_ref().or(self.avatar.as_ref()),
            self.tutorial
                .then_some(boot.catalogs.tutorial.as_ref())
                .flatten()
                .or(fresh_template.as_ref()),
            import_slots,
        );
        // The ability slots live in the world from here on (spent points change them).
        if world.xp.abilities(play::HERO_OWNER).is_none() {
            world.xp.set_abilities(play::HERO_OWNER, abilities.clone());
        }
        // A checkpoint of a multiplayer game teaches owner 1's avatar whichever owner this window
        // controls, or the world would depend on the window (MP-01-21).
        let teach_slot = if self.mp_resume_me.is_some() {
            world.avatar_of(play::HERO_OWNER).unwrap_or(hero)
        } else {
            hero
        };
        boot.catalogs.teach_hero(
            &mut world,
            teach_slot,
            &abilities,
            self.tutorial && load.is_none(),
            fresh_template
                .as_ref()
                .map(|hero| &hero.kit)
                .or(custom_spell_kit.as_ref()),
        );
        // The session's start sheet sync (SPELL-01-52): the engine's `0x1F46` pass installs the
        // combat art of every ability level the hero has, level 1 included, into its book and bar
        // (0x00628320 -> 0x00630340 -> 0x00624630). A new game otherwise waited for the next
        // level-up's sync - the owner's level-1 heavy fighter had no art. The engine sends it on
        // every start, a load included; a book that already holds every art its slots grant gains
        // nothing, so this only repairs a book written before the rule (0.2.2 and older) and is
        // silent otherwise.
        if self.options.hero_spells.is_none() {
            let owner = world
                .figure(teach_slot)
                .map_or(play::HERO_OWNER, |f| f.owner);
            if world.misses_ability_spells(owner) {
                world.start_sheet_sync(owner);
            }
        }
        if let Some(spells) = self.options.hero_spells.as_ref().filter(|_| load.is_none()) {
            boot.catalogs.memorise_spell_ids(&mut world, hero, spells);
        }
        if self.mp_resume_me.is_some() {
            self.teach_restored_humans(&mut world, boot);
        }
        // A multiplayer game's other humans learn theirs too, and this window controls its own
        // owner's avatar from here on (MP-01-20b).
        let hero = if mp_one.is_some() {
            self.teach_other_humans(&mut world, boot);
            let me = self
                .free_start
                .as_ref()
                .and_then(|s| s.mp.as_ref())
                .map_or(play::HERO_OWNER, |mp| mp.me);
            world.avatar_of(me).unwrap_or(hero)
        } else {
            hero
        };
        let bar = world.spellbook(hero).to_vec();
        let listable = ingame::listable_spells(&world);
        let (art, mut doc) = match boot.catalogs.database.as_deref() {
            Some(db) if self.options.art => play::open_art_with(&map, &install, db),
            _ => (None, None),
        };
        // The renderer draws the monuments the world plays (FACTION-02-4).
        if let Some(doc) = doc.as_mut() {
            sf_game::rts::substitute::apply(doc, &world.rts.rekinds);
        }
        if let Some(art) = art.as_ref() {
            super::hdtextures::apply(art, self.settings());
            super::hdmodels::apply(art, self.settings());
        }
        phases.done("art files");
        // The hero is drawn with its head and sex: the creation screen's choice for a new game,
        // else what the loaded save kept - the head word the figure record carries (`+180`,
        // the hero block's `+0x9F`) and the figure's creation FEMALE flag (FIG-STAT-07,
        // SAVE-01-17). Neither is a render-time guess: both come from the game data.
        let look = match self.avatar.as_ref().filter(|_| load.is_none()) {
            Some(a) => sf_render::HeroLook {
                head: a.head,
                female: a.female,
            },
            None => {
                // A loaded avatar: the head word the figure record carried (+180). 0 there means
                // unknown (the hero block had none), so the avatar figure's own head is the
                // fallback - no `.max(1)`, which would turn "none" into head 1 (r64: head 0 is
                // not a head, chunk 2049 holds the ids 1..32).
                let from_figure = world
                    .avatar()
                    .and_then(|h| world.figure(h))
                    .map_or(0, |f| f.head);
                sf_render::HeroLook {
                    head: if world.avatar_head != 0 {
                        world.avatar_head
                    } else {
                        from_figure
                    },
                    female: world.avatar_female(),
                }
            }
        };
        // The head the run draws with is the head its next save writes: the player database's hero
        // block (`DB 0x7D0` `+0x9F`) and, from it, the avatar's figure record (`+180`,
        // SAVE-01-17). A loaded world already carries the save's word.
        world.avatar_head = look.head;
        let live_art = art.as_ref().zip(doc.as_ref()).map(|(a, d)| {
            LiveArt::from_map(a, d)
                .with_hero(look)
                .with_world_placements(play::render_placements(&world), d)
        });
        phases.done("art build");
        let chests = looting::chests_in_doc(doc.as_ref(), world.loot.catalog.as_ref());
        let minimap = ingame::minimap_for(&world, doc.as_ref(), art.as_ref());
        // (campload-r46) The hud does not read the scene build's result: it runs beside it on
        // its own thread while the scene builds, and the load joins it before the game
        // assembles. The world is only read there; the hud's one mutation, the hero name, is
        // set on this thread after the join. What the game attaches and when the world changes
        // is exactly as before - only the wall time shrinks. The scripts and the effects stay
        // on this thread: the scripts' api holds Rc-shared runtime state (not Send) and the
        // effects read the art, which is not shared across threads either.
        let corpus = self.options.corpus.clone();
        let sheets = self.ui_sheet_cache();
        // The hud job's inputs, taken before the scene build starts; the install is lent, not
        // moved (the scripts build still reads it on this thread).
        let install_ref = &install;
        let warm_viewport = self.last_viewport;
        // The hero's display name, in the engine's order: the loaded save's, a fresh start's own
        // template (the prologue's "Tahira"), the creation screen's, the player database's (a map
        // change carries it in the player carry, SAVE-01-T17), the running game's, else empty.
        let hero_name = session
            .as_ref()
            .and_then(|s| sf_gamesave::lootsave::hero_name(s.source()))
            .or_else(|| start_name.clone())
            .or_else(|| self.avatar.as_ref().map(|a| a.name.clone()))
            .or_else(|| (!world.player_name().is_empty()).then(|| world.player_name().to_string()))
            .or_else(|| (!self.hero_name.is_empty()).then(|| self.hero_name.clone()))
            .filter(|name| !name.is_empty())
            .unwrap_or_default();
        // The name has **one** source from here on: the built world's player-database name (the
        // engine's hero block, SAVE-01-T17). The HUD, the probe, the save dialog and the saved
        // file all read it (or the shell field set from it), and a map change carries it in the
        // player carry. Without this the in-game load (`load_save_in_game`, which builds on the
        // shell itself) left the fresh world's name empty while the shell kept an older one - and
        // the next portal rebuilt the HUD from the empty name as the player folder's "OpenForce"
        // (pt-bow4 Z1: the second `load <save>` is the in-game path).
        world.set_player_name(hero_name.clone());
        let hud_name = hero_name.clone();
        let job_name = hud_name.clone();
        // The effects view is the install's effect scripts and meshes plus this map's anchored
        // objects: it needs the art and the document, not the world, so it builds on a thread of
        // its own beside the scene build instead of after the scripts (PERF-01-LOAD-61). A
        // reload of the map the running game shows reuses its view (PERF-01-QUICKLOAD-50).
        let same_map = self.game.as_deref().is_some_and(|game| {
            let running = game.map_path();
            running == map.as_path()
                || (running
                    .canonicalize()
                    .is_ok_and(|a| map.canonicalize().is_ok_and(|b| a == b)))
        });
        let reuse = if load.is_some() && same_map {
            self.game
                .as_deref()
                .and_then(Game::effects_view)
                .map(std::sync::Arc::clone)
        } else {
            None
        };
        let effects_started = Instant::now();
        let ((mut ui, menu_warm, hud_ms), live, built_effects, script, avatar_names) =
            std::thread::scope(|scope| -> R<Loaded> {
                let effects_job = if reuse.is_none() {
                    art.as_ref().map(|a| {
                        let reader = a.clone();
                        let doc_ref = doc.as_ref();
                        scope
                            .spawn(move || crate::effects_view::EffectsView::load(&reader, doc_ref))
                    })
                } else {
                    None
                };
                let hud = {
                    scope.spawn(move || {
                        let began = Instant::now();
                        let built = build_game_ui(
                            boot,
                            install_ref,
                            corpus.as_deref(),
                            minimap,
                            abilities,
                            job_name,
                            &bar,
                            &listable,
                            std::env::var_os("OPENFORCE_NO_HUD_WARM")
                                .is_none()
                                .then_some(warm_viewport),
                            sheets,
                        );
                        let (mut ui, menu_warm) = match built {
                            Some((ui, warm)) => (Some(ui), warm),
                            None => (None, None),
                        };
                        // The first HUD paint reads the dialog skins, builds the fonts and
                        // decodes the icons: 4-6 s at 4K, the owner's freeze in the first in-game
                        // seconds. Done here, beside the 15 s scene build that follows the HUD
                        // build, so the first frame in game only repaints (PERF-01-FIRST-61).
                        if std::env::var_os("OPENFORCE_NO_HUD_WARM").is_none() {
                            if let Some(ui) = ui.as_mut() {
                                let warmed = Instant::now();
                                // The world is not shareable with the scene build, and the paint
                                // only needs a world to read: a scratch one loads the same art.
                                let scratch = sf_game::World::new(
                                    sf_game::MapGrid::flat(16),
                                    sf_game::JobTable::from_millis(&[]),
                                );
                                // The in-game menu's dialog (3 s at 4K) is sampled by the
                                // HUD's options thread (PERF-01-85), not here.
                                ui.defer_menu_prewarm(warm_viewport);
                                // This thread's own laps: the parts of the first paint.
                                crate::perf_probe::begin_frame();
                                let _ = ui.hud_layer(warm_viewport, &scratch, 0);
                                let laps = crate::perf_probe::end_frame();
                                if crate::perf_probe::profiling() {
                                    let parts: Vec<String> = laps
                                        .iter()
                                        .filter(|(_, ms)| *ms >= 1.0)
                                        .map(|(name, ms)| format!("{name} {ms:.1}"))
                                        .collect();
                                    eprintln!(
                                        "profile: HUD warm paint, ms by part: {}",
                                        parts.join(", ")
                                    );
                                    eprintln!(
                                        "profile: HUD warmed at {}x{} in {:.1} ms",
                                        warm_viewport.0,
                                        warm_viewport.1,
                                        warmed.elapsed().as_secs_f64() * 1000.0
                                    );
                                }
                            }
                        }
                        (ui, menu_warm, began.elapsed().as_secs_f64() * 1000.0)
                    })
                };
                let live = build_live_scene_with(&world, Some(hero), live_art.as_ref())?;
                phases.done("scene build");
                // The scene build's own stages, into the log (campload-r46): the phase above
                // is the whole; the stages say where its time went (terrain, objects,
                // figures, textures).
                for note in &live.scene.notes {
                    if note.starts_with("scene build stages") {
                        self.note(note.clone());
                    }
                }
                // The names the HUD gives the computer players, read before the scripts run.
                let avatar_names = super::freegame::computer_avatar_names(&world, boot);
                // A save restores the scripts as the engine does (SCRIPT-01-T2): the machines come from
                // the save's state-machine table and no nXXXX.lua runs. A save whose chunks cannot be
                // read, or a new game, loads the map's scripts afresh over the figures.
                let script_platform = script_platform_of(
                    game_type_of_world(self.game_type, &world),
                    world.platform,
                    self.tutorial && load.is_none(),
                );
                let mut script_lap = crate::perf_probe::Laps::new("scripts");
                let script = if self.options.no_scripts || script_platform.is_none() {
                    None
                } else {
                    // The map's own platform (table 2052): Greyfell 63, Liannon 1, the tutorial 78
                    // (CAMPAIGN-01-03; the tutorial's scripts are `script/P78`). A map the table does
                    // not know runs the convention's platform (a free game's map runs none).
                    let platform = script_platform.unwrap_or(GREYFELL_PLATFORM);
                    // A custom campaign's own files shadow the install's scripts and kits (MOD-02-20).
                    // A campaign payload is a folder (the overlay) or one `.ofpak` (mounted right after the
                    // mods, which is where the overlay sits: the later mount wins).
                    let payload = self.custom.as_ref().map(|c| c.payload_root.clone());
                    let pack_payload = payload.clone().filter(|p| sf_mod::is_pack_path(p));
                    let overlay = payload.as_deref().filter(|p| !sf_mod::is_pack_path(p));
                    // The mod set's script folders and packages sit between the paks and the campaign
                    // payload, in load order (docs/MODS.md 4).
                    let mod_set = sf_mod::ModSet::resolve(&sf_mod::mods_root(&install));
                    let mount_mods = |vfs: &mut sf_io::vfs::Vfs| {
                        for note in mod_set.mount_scripts(vfs) {
                            eprintln!("{note}");
                        }
                        if let Some(pack) = pack_payload.as_deref() {
                            if let Err(e) = sf_mod::mount_payload(vfs, pack) {
                                eprintln!(
                                    "spellforce: note: the campaign pack {} is not mounted: {e}",
                                    pack.display()
                                );
                            }
                        }
                    };
                    match sf_scriptapi::ScriptApi::new_mounted(
                        &install,
                        &mount_mods,
                        overlay,
                        platform,
                    ) {
                        Ok(mut api) => {
                            script_lap.done("new host (mounts and platform scripts)");
                            // The mod layers (RESTORE-01, docs/MODS.md 4a): the add-on definitions of
                            // this platform whose option the player switched on (default off). An empty
                            // list, the plain game, changes nothing. The id is the layer's position in
                            // the platform's list in key order (a toggle moves no other layer's id), so a
                            // save's machine names the same definition when it comes back.
                            let settings = &self.settings;
                            let layers = mod_set.addon_layers(platform, &|id, key| {
                                let value = settings.int("Mods", &format!("{id}.{key}"), i32::MIN);
                                (value != i32::MIN).then_some(value)
                            });
                            let addons: Vec<(u32, String)> = layers
                                .into_iter()
                                .filter(|layer| layer.enabled)
                                .map(|layer| (layer.id, layer.key))
                                .collect();
                            if !addons.is_empty() {
                                let names: Vec<&str> =
                                    addons.iter().map(|(_, key)| key.as_str()).collect();
                                eprintln!(
                                    "spellforce: mod add-on scripts on platform {platform}: {}",
                                    names.join(", ")
                                );
                            }
                            api.set_addon_scripts(addons);
                            // The mods' event scripts (`docs/spec/EVENTS-01.md` §4.9): the manifest
                            // `scripts` of this platform, in load order. A key the install itself
                            // serves is skipped - the mounted copy already runs at the platform load,
                            // and a second run would register its handlers twice.
                            let event_scripts: Vec<String> = mod_set
                                .event_scripts(platform)
                                .into_iter()
                                .filter(|key| !api.base_script_exists(key))
                                .collect();
                            if !event_scripts.is_empty() {
                                eprintln!(
                                    "spellforce: mod event scripts on platform {platform}: {}",
                                    event_scripts.join(", ")
                                );
                            }
                            api.set_event_scripts(event_scripts);
                            // The avatar's cutscene lines are timed from the same bank its voice plays
                            // from (CUTSCENE-01-05).
                            // The build's own look decides (new game: the creation choice; load: the
                            // save's flag), never the previous game's `self.hero_look` (audit r63 A).
                            if look.female {
                                if let Ok(clock) =
                                    sf_scriptapi::cutscene::InstallSpeech::open(&install, true)
                                {
                                    api.set_speech_clock(Box::new(clock));
                                }
                            }
                            // A revisit restores the map host's machines and its own run state from the
                            // platform dump, over the live player database (CAMPAIGN-01-09): no nXXXX.lua
                            // runs, as on a load. The dump's variables and quest book are the player's
                            // and come from the carried state; only the host's run-state row is the
                            // map's.
                            // The map's npc table (SCRIPT-01-45), for the spawns below and the check of a
                            // restored machine table. The art load has the document; without art it is
                            // read here.
                            let table = match doc.as_ref() {
                                Some(d) => sf_scriptapi::loader::npc_placements_of(d),
                                None => sf_map::MapDocument::load(&map)
                                    .map(|d| sf_scriptapi::loader::npc_placements_of(&d))
                                    .unwrap_or_default(),
                            };
                            // A restored table that lacks machines of the map's scripted npcs was made by
                            // a host that started the map half (r67): the machines the platform's first
                            // load builds are taken from a scratch host that loads it afresh, and only
                            // the missing ones are added (SCRIPT-01-45).
                            let scripted = api.script_npcs();
                            let objects = sf_scriptapi::loader::object_scripts_of(&world);
                            let complete =
                                |chunks: &mut sf_gamesave::scripts::ScriptChunks| -> usize {
                                    let missing = sf_scriptapi::persist::missing_npc_machines(
                                        &chunks.machines,
                                        &scripted,
                                        &table,
                                    );
                                    if missing.is_empty() {
                                        return 0;
                                    }
                                    let Ok(mut scratch) = sf_scriptapi::ScriptApi::new_mounted(
                                        &install,
                                        &mount_mods,
                                        overlay,
                                        platform,
                                    ) else {
                                        return 0;
                                    };
                                    let figures: Vec<sf_scriptapi::loader::FigureScript> = table
                                        .iter()
                                        .map(|p| sf_scriptapi::loader::FigureScript {
                                            npc_id: p.npc_id,
                                            x: u32::from(p.cell.x),
                                            y: u32::from(p.cell.y),
                                        })
                                        .collect();
                                    scratch.load_with(&figures, &objects);
                                    match scratch.export_chunks() {
                                        Ok(fresh) => sf_scriptapi::persist::graft_machines(
                                            &mut chunks.machines,
                                            &fresh.machines,
                                            &missing,
                                        ),
                                        Err(_) => 0,
                                    }
                                };
                            let mut grafted = 0;
                            let mut restored = false;
                            // The state the map's world came back with, as `restore_scripts` takes it: the
                            // world and its scripts come from the same dump or save, so a world that was
                            // restored never gets the map's init scripts run over it (REVISIT-005; the
                            // engine runs no nXXXX.lua on a dump or a load, SCRIPT-01-02). `None` is a map
                            // that never had state: a first visit, a new game, a save with no table.
                            let player_state = self.travel.as_ref().and_then(|t| t.script.as_ref());
                            let saved: Option<Result<sf_gamesave::scripts::ScriptChunks, String>> =
                                if let Some(dump) = applied.as_ref() {
                                    let merged = match player_state {
                                        Some(player) => dump
                                            .script_chunks(player, sf_scriptapi::persist::PUMP_VAR),
                                        None => dump.scripts.as_deref().cloned(),
                                    };
                                    Some(
                                        merged
                                            .ok_or_else(|| {
                                                "the dump holds no script state".to_string()
                                            })
                                            .map(|mut chunks| {
                                                grafted += complete(&mut chunks);
                                                chunks
                                            }),
                                    )
                                } else if self.travel.is_some() {
                                    None
                                } else {
                                    session.as_ref().filter(|s| s.has_script_state()).map(|s| {
                                        s.script_chunks().map_err(|e| e.to_string()).map(
                                            |mut chunks| {
                                                grafted += complete(&mut chunks);
                                                chunks
                                            },
                                        )
                                    })
                                };
                            // A map change carries the player database's script variables and quest book
                            // into the new platform before its scripts run (CAMPAIGN-01-12), as a load
                            // finds them already in the database.
                            if saved.is_none() {
                                if let Some(state) = player_state {
                                    api.import_player_state(state);
                                }
                            }
                            let empty_state = player_state
                                .cloned()
                                .unwrap_or_else(|| api.export_player_state());
                            match restore_scripts(&mut api, saved, &empty_state) {
                                ScriptRestore::Restored => {
                                    restored = true;
                                    // What the scripts had started in a save of the original.
                                    let running = match (applied.as_ref(), session.as_ref()) {
                                        (Some(dump), _) => dump.script_effects(&world),
                                        (None, Some(s)) => s.script_effects(&world),
                                        (None, None) => Vec::new(),
                                    };
                                    api.adopt_script_effects(&running);
                                    if let Some(dump) = applied.as_ref() {
                                        // A map change into a visited platform sets the platform-loaded
                                        // flag as a first visit does; a savegame load does not
                                        // (SAVE-01-R1), so this is the travel branch only.
                                        api.platform_entered();
                                        self.note(format!(
                                            "scripts: {} machines restored from the map's dump",
                                            dump.scripts
                                                .as_ref()
                                                .map_or(0, |s| s.machines.entries.len())
                                        ));
                                    }
                                }
                                ScriptRestore::Empty(why) => {
                                    restored = true;
                                    lost_state.push(format!(
                                        "{}: the saved script state was not restored ({why}); the map's scripts do not run",
                                        map.display()
                                    ));
                                }
                                ScriptRestore::Fresh => {}
                            }
                            if grafted > 0 {
                                self.note(format!(
                                    "scripts: {grafted} machines the restored table lacked were added from the map's first load"
                                ));
                            }
                            script_lap.done("restore");
                            if !restored {
                                // The figures and the map objects that carry a script id of their own
                                // (the tutorial's chain is an object's script, SCRIPT-01-04).
                                api.load_with(
                                    &sf_scriptapi::loader::figures_of(&world),
                                    &sf_scriptapi::loader::object_scripts_of(&world),
                                );
                                // A free game's creep camps (FREEGAME-01-02): a fresh single-player map
                                // runs the coop spawn once (0x008CEC50); a save brings its spawn
                                // machines back with the others.
                                if game_type_of_world(self.game_type, &world) == GameType::FreeGame
                                {
                                    self.start_coop_spawns(&mut api, &map, self.coop_skill());
                                }
                                // The animals of a map on platform 6666 come back after their death
                                // (SCRIPT-01-100). Fresh maps only, like the camps: a save brings the
                                // machines with it.
                                let animals = sf_scriptapi::loader::animals_of(&world);
                                let respawning = api.start_animal_spawns(&animals);
                                if respawning > 0 {
                                    self.note(format!(
                                        "animal respawn: {respawning} of {} animals",
                                        animals.len()
                                    ));
                                }
                            }
                            // A restored platform ran no map script, but a mod's event scripts are code:
                            // they register again on every load (`EVENTS-01` §4.6). A fresh load already
                            // ran them at the end of `load_with`, so this is a no-op there.
                            api.run_event_scripts();
                            // The mod add-on definition files are code too (`RESTORE-01-2`): a restored
                            // platform ran no `load_with`, so they run here, after the save's machines
                            // (a machine the restored table already holds is not built a second time; a
                            // layer switched on since the save is). Also a no-op after a fresh load.
                            api.run_addon_scripts();
                            // The map's npc table, which the engine's spawns resolve their own unit, cell
                            // and clan against (SCRIPT-01-45): a load or a revisit has no live figure for
                            // the npcs the scripts vanished before (Liannon's portal troops), so their
                            // spawns need it from the map. The art load has the document; without art it
                            // is read here.
                            script_lap.done("load/addon scripts");
                            api.seed_npc_table(&table);
                            // The mods' event state (EVENTS-01 4.6, section 0xF043): read once the scripts
                            // have registered their handlers. A save without the section keeps the empty
                            // state (a mod-free save).
                            if let Some(s) = session.as_ref() {
                                match sf_gamesave::modstate::mod_state_of(s.source()) {
                                    Ok(Some(state)) => {
                                        if let Err(e) = api.import_mod_state(&state) {
                                            self.note(format!(
                                                "note: the mods' event state is not restored: {e}"
                                            ));
                                        }
                                    }
                                    Ok(None) => {}
                                    Err(e) => self.note(format!(
                                        "note: the mods' event state is not read: {e}"
                                    )),
                                }
                            }
                            // A scripted map object whose machine waits on a dialog begin is one the avatar
                            // can talk to (the record's flag byte 8, INPUT-01-07): mark them for the
                            // right-click pick and the talk order.
                            let marked = world.map_objects.mark_dialogs(&dialog_wait_ids(&api));
                            if marked > 0 {
                                self.note(format!("scripts: {marked} map objects carry a dialog"));
                            }
                            // A map script that raised inside its `CreateStateMachine` is logged, not a
                            // load failure (SCRIPT-02-02); name it so a silent chain has a cause.
                            for w in api.warnings() {
                                self.note(format!(
                                    "script warning: {} (platform {}): {}",
                                    w.file, w.platform, w.message
                                ));
                                crate::ledger::script_warning(&w.file, w.platform, &w.message, 0);
                            }
                            // A script that failed while the platform loaded says where, in which NPC's
                            // machine, and its traceback (crate::console, owner item round 70).
                            for message in api.take_faults() {
                                crate::console::write(&message.text);
                                crate::ledger::lua_fault(&message.text, message.repeat, 0);
                            }
                            Some(api)
                        }
                        Err(e) => {
                            self.note(format!("note: no scripts: {e}"));
                            None
                        }
                    }
                };
                script_lap.done("rest");
                phases.done("scripts");
                // The HUD job ends here, not at the scene build: its thread reads nothing
                // of the world, so the scripts above run beside its last steps
                // (PERF-01-87).
                // A job that stopped (a panic) fails the load, as the inline code would have.
                let ui = hud
                    .join()
                    .map_err(|_| err(ErrorKind::Internal, "the hud build stopped"))?;
                let fx = effects_job.and_then(|job| job.join().ok());
                phases.done("hud wait");
                Ok((ui, live, fx, script, avatar_names))
            })?;
        phases.record(BESIDE, hud_ms);
        if let Some(ui) = ui.as_mut() {
            // The hero block's name (a save) or the creation screen's wins over the player folder's.
            let block_name = hud_name.clone();
            ui.set_hero_name(if block_name.is_empty() {
                self.player.clone()
            } else {
                block_name
            });
            // A free game's computer players: each avatar under its player's name (freegame-r68).
            ui.set_avatar_names(avatar_names);
            // The bust rasterises the model's textures on the CPU: a streaming load answers them
            // shape-only (PERF-01-RAM), so it reads real files for this one call.
            let streaming = art.as_ref().is_some_and(sf_render::Art::streaming);
            if let Some(a) = art.as_ref() {
                a.set_streaming(false);
            }
            // With its class: a bust is a man's until told, and a woman avatar framed as a man
            // sat a third of a unit too low in every view of her (0x00A33120, UI-01-241).
            let class = ingame::figure_class(&world, hero, hero);
            let bust = ingame::hero_bust(&live, art.as_ref(), hero);
            ui.set_bust(bust.map(|b| b.with_class(class)));
            if let Some(a) = art.as_ref() {
                a.set_streaming(streaming);
            }
        }
        // The models of the units the scripts can spawn (their spawn actions' unit lists), read
        // with their textures' pixels behind the loading screen (perf-r68, the owner's call): a
        // cutscene's spawns then only attach them, and no frame shows a placeholder texture. A
        // spawned figure is built from its unit (owner 0, as the spawn action makes it), so it
        // dresses as the spawn will.
        let mut live = live;
        if let (Some(art), Some(api)) = (art.as_ref(), script.as_ref()) {
            let began = Instant::now();
            let units = api.spawn_units();
            let figures: Vec<sf_game::Figure> =
                world.units.as_ref().map_or_else(Vec::new, |table| {
                    units
                        .iter()
                        .filter_map(|u| table.build_figure(*u, sf_game::Cell::new(0, 0), 0, 0))
                        .collect()
                });
            let streaming = art.streaming();
            art.set_streaming(false);
            let (models, bytes) = live.preload_models(art, look, &world, &figures);
            art.set_streaming(streaming);
            if crate::perf_probe::profiling() {
                eprintln!(
                    "profile: spawn models read ahead: {} units, {models} models, {:.1} MiB of textures in {:.0} ms",
                    units.len(),
                    bytes as f64 / f64::from(1u32 << 20),
                    began.elapsed().as_secs_f64() * 1000.0
                );
            }
        }
        phases.done("spawn models");
        // The dressings the player's workers take later (the plain body, the employed body with
        // each tool pair the building types hand out), read now with the pixels (hitch-final,
        // HITCH-LOAD B): the first worker to start work at a new kind of building used to load
        // its model synchronously in the game (190-280 ms in one frame). The variants of one
        // race share their textures and movies, so each further one is a few milliseconds.
        if let Some(art) = art.as_ref() {
            let began = Instant::now();
            let mut races: std::collections::BTreeSet<u8> = std::collections::BTreeSet::new();
            let mut figures: Vec<sf_game::Figure> = Vec::new();
            for (_, template) in world.figures().filter(|(_, f)| {
                !f.is_free() && f.owner != 0 && sf_game::rts::is_civilian(f.job.task)
            }) {
                if races.insert(template.race) {
                    let mut template = template.clone();
                    template.good = 0;
                    figures.extend(world.worker_dressings(&template));
                }
            }
            if !figures.is_empty() {
                let streaming = art.streaming();
                art.set_streaming(false);
                let (models, bytes) = live.preload_models(art, look, &world, &figures);
                art.set_streaming(streaming);
                if crate::perf_probe::profiling() {
                    eprintln!(
                        "profile: worker models read ahead: {} races, {models} models, {:.1} MiB of textures in {:.0} ms",
                        races.len(),
                        bytes as f64 / f64::from(1u32 << 20),
                        began.elapsed().as_secs_f64() * 1000.0
                    );
                }
            }
        }
        phases.done("worker models");
        // The figures the scripts spawn later are dressed from this art, and their models' own
        // textures are read ahead of the first spawn while the rest of the load runs (PERF-01,
        // perf-r44): the load's own scene has only the map's figures.
        if let Some(art) = art.as_ref() {
            // One read of each distinct dressing (perf-r68: a map's 164 figures wear a few dozen;
            // each figure parsed its model's files again, 2.2 s of the load's critical path).
            let mut recipes: Vec<sf_render::Recipe> = Vec::new();
            for (_, figure) in world.figures().filter(|(_, f)| !f.is_free()) {
                if let Some(recipe) =
                    art.dress_colour(figure, look, world.body_colour(figure.owner))
                {
                    if !recipes.contains(&recipe) {
                        recipes.push(recipe);
                    }
                }
            }
            let mut names: Vec<String> = Vec::new();
            for recipe in &recipes {
                names.extend(sf_render::FigureModel::texture_names(art, recipe));
            }
            // The worker only reads the art (the shared borrow `&Art` it is given), which the
            // game holds for the map's whole life.
            art.prefetch_textures_async(names);
        }
        drop(live_art);
        // The names and plan items of the RTS panel (RTS-01), read before the game's clock starts.
        let rts_texts = boot
            .catalogs
            .database
            .as_deref()
            .map(play::RtsTexts::from_database);
        // The visual effects (EFFECT-01): built beside the scene build above, or the running
        // game's own view for a reload of its map.
        let reused_effects = reuse.is_some();
        let effects = reuse.or_else(|| {
            built_effects.and_then(|result| {
                result
                    .map(std::sync::Arc::new)
                    .map_err(|e| eprintln!("spellforce: note: no effects: {e}"))
                    .ok()
            })
        });
        if crate::perf_probe::profiling() {
            eprintln!(
                "profile: effects view {} ({:.1} ms since the scene build began)",
                if reused_effects { "reused" } else { "built" },
                effects_started.elapsed().as_secs_f64() * 1000.0
            );
        }
        phases.done("effects");
        // The free game's computer players are sf-ai seats (AI-02, H14): the fresh game's from
        // the lobby, a loaded free game's from its save, each at its own level.
        let computers = super::freegame::computer_seats(&world);
        // Each seat's race may carry a profile (AI-02-40, owner D1/D3): a mod's
        // `ai/profiles.json`, folded in load order. A seat of a race the section does not name
        // plays Automatic, which is the game before profiles existed. A section that does not
        // read is a note here and changes no seat: a broken profile never stops a free game.
        // Only a game with a seat reads it (a campaign's clans play the engine's AI, AI-01).
        let mut profiles = sf_ai::AiProfileSet::automatic();
        if !computers.is_empty() {
            let (read, notes) = sf_mod::read_ai_profiles(&sf_mod::ModSet::resolve(
                &sf_mod::mods_root(&self.options.install),
            ));
            profiles = read;
            for note in notes {
                self.note(note);
            }
        }
        // The line the HUD shows when the load is done (the in-game load's "Loaded", the
        // quickload's "Quickloaded" and the mods/rules warning): set before the warm paint below,
        // so the warmed picture carries it and the first frame does not repaint the notice's band
        // (PERF-01-R27-perf240-1). A load behind the loading screen says none.
        let load_notice: Option<String> = match notice {
            LoadNotice::None => None,
            LoadNotice::Loaded => Some("Loaded".to_string()),
            LoadNotice::Quickload => Some(
                match session
                    .as_ref()
                    .and_then(|s| s.saved_tuning())
                    .and_then(|saved| saved.mismatch(&world))
                {
                    Some(warning) => format!("Quickloaded: {warning}"),
                    None => "Quickloaded".to_string(),
                },
            ),
        };
        // The window's first scene, snapshotted before the game takes the live scene
        // (campload-r46): the clone is the hand-over's cost, paid here on the loading thread
        // instead of on the window thread at the install.
        let mut install_lap = crate::perf_probe::Laps::new("scene install");
        let mut game = Game::new(world, live, hero, self.options.border_scroll);
        install_lap.done("game");
        // The camera the save's map dump recorded (chunk 0xFA1, CAM-01-10): the view the player
        // left. A save from before the live view was written carries the default block; a dump
        // without the chunk, or with one of the engine's other camera modes, keeps the new
        // game's default view.
        //
        // A session's checkpoint is the host's save loaded by every peer (MP-01-21), so its block
        // is the host's view. The view is per window (MP-01-20a: "where it picks the hero, the
        // camera and the selection"), and a peer that took the host's target looked at the host's
        // area behind its own fog with its next order off screen (mpfix26). Every peer keeps the
        // view on its own avatar; a single game's load still restores its own block (camera_save).
        if let Some(block) = session
            .as_ref()
            .and_then(|session| session.camera_block())
            .filter(|_| self.mp_resume_me.is_none())
        {
            match sf_gamesave::camera::CameraSave::decode(block) {
                Some(view) => game.restore_camera(&view),
                None => self.note(format!(
                    "note: the save's camera mode {} is not restored",
                    block.first().copied().unwrap_or(0)
                )),
            }
        }
        for seat in computers {
            let profile = profiles.for_race(seat.race);
            game.add_computer_with_profile(seat, profile);
        }
        // The computer seats' decision state the save carries (SAVE-01-T19, AI-LOAD): the seats
        // above are the world's own records with empty brains, which is all an older save has;
        // this puts the saved plans, memory and clocks back. A record that does not read is said
        // on the load, and the seats start as they did before the record existed.
        if let Some(saved) = session
            .as_ref()
            .map(sf_gamesave::SaveSession::saved_seats)
            .filter(|s| !s.is_empty())
        {
            match game.restore_computers(saved) {
                Ok(n) => self.note(format!("the save's computer seats: {n} restored")),
                Err(e) => self.note(format!("note: {e}; the seats start over")),
            }
        }
        // The player's control groups (SAVE-01-T50, ours): a save from before extras version 16
        // has none and the groups start empty.
        if let Some(lists) = session
            .as_ref()
            .map(sf_gamesave::SaveSession::saved_groups)
            .and_then(super::saving::decode_control_groups)
        {
            game.restore_control_groups(lists);
        }
        game.set_map(map.clone());
        install_lap.done("computers and saved seats");
        // The map's terrain category and its one-shot row count (the world-ambience placement,
        // SOUND-01-9).
        let ambience = self.map_ambience(doc.as_ref(), game.world_ref());
        game.set_tile_grounds(super::audio::tile_grounds(doc.as_ref(), game.world_ref()));
        game.set_map_ambience(
            ambience.as_ref().map(|a| a.category.clone()),
            ambience.as_ref().map_or(0, |a| a.rows),
            ambience
                .as_ref()
                .map(|a| a.weights.clone())
                .unwrap_or_default(),
            ambience
                .as_ref()
                .map(|a| a.nodes.clone())
                .unwrap_or_default(),
            ambience
                .as_ref()
                .map(|a| a.sounds.clone())
                .unwrap_or_default(),
            ambience
                .as_ref()
                .map(|a| a.slots.clone())
                .unwrap_or_default(),
        );
        install_lap.done("ambience");
        game.set_campaign(true);
        game.set_dev_maps(self.dev_map_picks(&boot.catalogs.campaign));
        self.load_bind_labels(&mut game, boot);
        install_lap.done("bind labels and titles");
        // Figures the scripts spawn later are dressed from the same art (SCRIPT-01-T4).
        game.attach_art(art, look);
        game.attach_effects(effects);
        if let Some(texts) = rts_texts {
            game.set_rts_texts(texts);
        }
        if let Some(script) = script {
            game.attach_script(script);
        }
        if let Some(ui) = ui {
            game.attach_ui(ui);
            game.set_chests(chests);
        }
        // The avatar is selected when a map starts (owner finding 11-06): the bottom-left detail
        // view shows its bust (`Screenshots/start_original.png` is the original's own Greyfell
        // start) and the order senders walk the selection (INPUT-01-22). The original keeps the
        // selection in the player object and writes it into a save (0x006A4720 saves each
        // player's ten category lists; 0x006A2D00/0x006A2210 read them); OpenForce's saves do
        // not carry it yet, so the avatar takes the place on every map start and load, as at a
        // fresh start. Selected *after* the art and the HUD are attached: the detail view's bust
        // is built from the scene's nodes at the selection change.
        install_lap.done("attach art, effects, ui");
        game.select(Some(hero));
        // The selection and the six control groups of a save of the original (SAVE-01-T61): a
        // retail save keeps them in the engine's own chunks 0x1388 v2 and 0x1389 v1 slots 2..=7,
        // for the current map (the session) and for a map the player had left (the dump the
        // travel overlaid). A save of ours keeps its groups in the trailer record, restored
        // above, and selects the avatar. The avatar's owner is the local player the engine
        // filters the lists by (0x00A29640, 0x00A2A140).
        let player = game
            .world_ref()
            .figure(hero)
            .map_or(play::HERO_OWNER, |f| f.owner);
        let picked = {
            let world = game.world_ref();
            match (applied.as_ref(), session.as_ref()) {
                (Some(dump), _) => dump.picked_selection(world, player),
                (None, Some(s)) => s.saved_selection(world, player),
                (None, None) => None,
            }
        };
        if let Some(selected) = picked {
            game.restore_selection(selected);
        }
        let groups = {
            let world = game.world_ref();
            match (applied.as_ref(), session.as_ref()) {
                (Some(dump), _) => dump.picked_groups(world, player),
                (None, Some(s)) => s.saved_control_groups(world, player),
                (None, None) => None,
            }
        };
        if let Some(lists) = groups {
            game.restore_control_groups(lists);
        }
        game.refresh_view();
        install_lap.done("select and refresh view");
        game.warm_first_buildings();
        install_lap.done("warm first buildings");
        if std::env::var_os("OPENFORCE_NO_SYNC_WARM").is_none() {
            game.warm_first_sync();
        }
        // The window's first scene, snapshotted after the buildings and the first sync grew
        // it (hitch-final): what they added reaches the GPU with the first upload, behind the
        // loading screen, not as a 250-300 ms frame a few ticks into the game.
        install_lap.done("warm first sync");
        let scene = game.first_scene();
        install_lap.done("first scene");
        // The decoded textures the models shared while the load ran (up to 256 MiB) are a second
        // copy of what the scene owns: dropped now. A model the game loads later reads its files.
        if let Some(art) = game.figure_art() {
            art.forget_figure_textures();
        }
        // PERF-01-R27-perf240-1: the HUD's reading of the world (the hero's inventory page, the
        // hero buttons, the command row, the strip, the RTS view and the race slots, the minimap's
        // fog and marks), the pictures made off the frame and the fog veil's light plane, then the
        // warm paint - the kept picture is the one the first frame wants. Done before the join
        // below, while the options thread still samples the in-game menu's dialog: the wait for
        // it passed with this thread idle, and the repaint the first frame then needed took
        // 300-450 ms at 4K.
        if std::env::var_os("OPENFORCE_NO_HUD_WARM").is_none() {
            if let (Some(text), Some(ui)) = (load_notice, game.ui_mut()) {
                ui.set_notice(text);
            }
            game.warm_first_hud(self.last_viewport);
        }
        install_lap.done("forget textures, warm hud");
        // The in-game menu's dialog comes back from its prewarm thread, if the load has not
        // outlasted it already. A warm process' reset does not wait for it: the game it replaces
        // had its own prewarm running (12.6 s measured in the reset), and the dialog is not a
        // scenario's subject - the previous scenario's thread is let go of
        // (`crate::scenario::warm::resetting`).
        if crate::scenario::warm::take_resetting() {
            drop(menu_warm);
        } else if let Some(job) = menu_warm {
            let window = job
                .join()
                .map_err(|_| err(ErrorKind::Internal, "the menu prewarm stopped"))?;
            if let Some(ui) = game.ui_mut() {
                ui.set_options_window(Some(window));
            }
        }
        install_lap.done("menu prewarm join");
        // The building portraits that came back while the dialog was sampled: taken here, so the
        // first tick does not take them (PERF-01-R27-perf240-1).
        game.poll_portraits();
        phases.done("scene install");
        let PhaseTimer { phases, .. } = phases;
        self.note(format!(
            "loaded {}: {placed} figures placed, hero is figure {hero}",
            map.display(),
        ));
        Ok(Built {
            game,
            session,
            map,
            hero_name,
            phases,
            look,
            scene,
            lost_state,
            mods_hash,
        })
    }

    /// The background read of which scripts solve which quest (HINTS-01-04): one per mounted
    /// file set (install, campaign payload, mod set), kept over map changes. The thread mounts
    /// that set for itself.
    fn read_quest_maps(&mut self, mods_hash: String) -> sf_scriptapi::questmaps::Solved {
        let install = self.options.install.clone();
        let payload = self.custom.as_ref().map(|c| c.payload_root.clone());
        let key = (install.clone(), payload.clone(), mods_hash);
        self.quest_scan.get(key, move || {
            let pack = payload.clone().filter(|p| sf_mod::is_pack_path(p));
            let overlay = payload.as_deref().filter(|p| !sf_mod::is_pack_path(p));
            let mod_set = sf_mod::ModSet::resolve(&sf_mod::mods_root(&install));
            let mount = |vfs: &mut sf_io::vfs::Vfs| {
                // The load has already said what did not mount.
                let _ = mod_set.mount_scripts(vfs);
                if let Some(pack) = pack.as_deref() {
                    let _ = sf_mod::mount_payload(vfs, pack);
                }
            };
            sf_scriptapi::files::ScriptFiles::open_mounted(&install, &mount, overlay)
                .map(|files| sf_scriptapi::questmaps::solve_maps(&files))
        })
    }

    /// Make a game the loading worker built the running one (a menu load, a new game, a portal's
    /// map): its save is the one `--load` named, if any.
    pub(super) fn install_game(&mut self, built: Built) {
        let load = self.options.load.clone();
        self.install_built(built, load.as_deref());
    }

    /// Everything that makes a built game the running one, whichever path built it: the loading
    /// worker's [`Shell::install_game`] and the two in-game loads, the load window's row
    /// ([`Shell::load_save_in_game`]) and F9 ([`Shell::try_quickload`]). `load` is the save the
    /// world was read from - it names the player - and `None` for a new game or a portal's map.
    ///
    /// The steps: the prologue hero a save carries, the player's name from the file, the
    /// free-game flag a lobby's save leaves on a campaign map, the lost-state notice, the plans,
    /// the fog, the settings and the allied-auras/order rules. The in-game two ran only some of
    /// them (settingsload20: the settings; its finish: all of them).
    pub(super) fn install_built(&mut self, built: Built, load: Option<&Path>) {
        let Built {
            mut game,
            session,
            phases,
            look,
            scene,
            hero_name,
            lost_state,
            mods_hash,
            ..
        } = built;
        self.hero_name = hero_name;
        // A loaded save brings its own kit words (UI-01-305); a new game and a map
        // change keep the session's.
        if let Some(path) = load {
            self.hero_kit = saving::saved_game_kit(path).unwrap_or_default();
        }
        if let Some(ui) = game.ui_mut() {
            ui.set_autoset_build(self.hero_kit.kit);
        }
        // The player database's hero name (SAVE-01-T17): the next map change carries it in the
        // player carry, so the name the player typed survives the travel (pt-bow3 Y6).
        game.world_for_script()
            .set_player_name(self.hero_name.clone());
        // A save written on the prologue's map carries the hero the creation screen made
        // (SAVE-01-T17): the campaign's hand-over (PLAY-01-17) still owes the player that hero,
        // so the record comes back and the next map change hands it over. A save from before the
        // record carries none, and the campaign arrives as it did (the prologue's own avatar).
        if let Some(hero) = session
            .as_ref()
            .and_then(|s| saving::decode_prologue_hero(s.prologue_hero()))
        {
            self.prologue_avatar = Some(hero);
            self.tutorial = true;
        }
        self.hero_look = look;
        if let Some(text) = self.movie_notice.take() {
            game.notice(&text);
        }
        // A multiplayer free game runs as one peer of the lobby's session (MP-01-20b).
        self.attach_mp_session(&mut game);
        // A world that runs no scripts has no dialog marks - no host registers them - while a
        // fresh save's flag byte carries the map's own registration for every scripted object of
        // a dialog type (`fresh::objects`). The world takes the same marks, so the save says what
        // the world knows and a save/load of this game equals the world that never left
        // (SAVE-01-T18). A loaded save keeps the marks it came with.
        if self.options.no_scripts && session.is_none() {
            let scripted: std::collections::BTreeSet<u32> = game
                .world_ref()
                .map_objects
                .iter()
                .filter(|o| o.script_id != 0)
                .map(|o| o.script_id)
                .collect();
            if !scripted.is_empty() {
                game.world_for_script().map_objects.mark_dialogs(&scripted);
            }
        }
        // The load's phases the probes and the log read.
        self.last_load_phases = phases;
        // The campaign is always the conventional AI (AI-01-27): a campaign map (a platform the
        // campaign tables know) cannot run a true AI player, even when a save carries one. A free
        // game's own map (the free game's platform 6666) keeps the session's seats: turning them
        // off here cleared the world's seat record at every load, so a loaded free game got no
        // computer player at all (AI-LOAD; before, the seats survived only in the running game's
        // `sf_ai` match, and the next save carried none).
        // A lobby's game on a versus map (its own platform row) stays the free game (MP-01-20b).
        let lobby_game = game.mp().is_some()
            || self
                .free_start
                .as_ref()
                .is_some_and(|s| s.mp.is_some() && self.game_type == GameType::FreeGame);
        // So does a versus map played alone (RESTORE-02-33), fresh or loaded from
        // its save: no campaign map lies in `map\lan`, and only a free game's world is flagged.
        let versus_game = game.world_ref().is_free_game() && saves::is_versus_map(game.map_path());
        if game.world_ref().is_campaign_platform() && !lobby_game && !versus_game {
            game.world_for_script().set_free_game(false);
        }
        // The game's clock starts when it becomes the running one: the time the loader spent
        // after building it is not play time (a stall there ran an extra tick).
        game.restart_clock();
        if let Some(path) = load.filter(|_| session.is_some()) {
            match saves::player_of(path) {
                Some(player) => self.player = player,
                // A file with no <player>~ in its name (a copied or renamed save): the
                // hero the save carries names the player, not the default (SAVE-01-T12).
                None if !self.hero_name.is_empty() => self.player = self.hero_name.clone(),
                None => {}
            }
        }
        // The allied-auras rule this world keeps when the player leaves the row alone (docs/PARITY.md
        // "Allied auras"): a loaded save's value (set from its tuning record above), or, on a map
        // change, the rule the running game already had - a travel must not reset the switch. A
        // fresh game starts on the row.
        let from_save = session.is_some();
        let traveling = self.travel.is_some();
        // State the save could not restore (REVISIT-001): shown on the HUD below, not only logged.
        let mut lost: Vec<String> = session
            .as_ref()
            .map(|s| s.load_issues().to_vec())
            .unwrap_or_default();
        lost.extend(lost_state);
        self.session = session;
        self.loaded_tick = self.session.as_ref().map(|_| game.tick());
        self.adopt_session_dumps(traveling);
        // The maps the quest book and the travel window may name (HINTS-01-04).
        if let Some(boot) = self.boot.as_ref() {
            game.set_known_maps(
                &boot.catalogs.campaign,
                boot.catalogs.database.clone(),
                self.dumps.values().map(|d| d.platform),
            );
        }
        if !self.options.no_scripts {
            game.set_quest_scan(self.read_quest_maps(mods_hash));
        }
        // The scene the window uploads first (campload-r46): built here on the loading thread,
        // so the window thread never clones the whole scene at the install.
        game.note_handed(&scene);
        self.pending_scene = Some(scene);
        self.tie_settings_to_game(&mut game, from_save);
        // FREEGAME-01-03: the world's session kind decides (a free game's savegame picked from
        // the campaign's list is a free game).
        self.game_type = game_type_of_world(self.game_type, game.world_ref());
        let only = creation::autoset_only(self.hero_kit, self.game_type, self.tutorial);
        if let Some(ui) = game.ui_mut() {
            ui.set_autoset_only(only);
            ui.set_tutorial(self.tutorial);
        }
        self.game = Some(Box::new(game));
        self.restore_current_fog();
        self.restore_current_plans(traveling);
        self.report_lost_state(&lost);
    }

    /// The player's settings and the world's own rules on a game a load just built: the
    /// allied-auras rule the world keeps (a save's stored value, or on a map change the rule the
    /// running game already had - a travel must not reset the switch), the order-stagger switch
    /// it plays, and every row [`Game::apply_settings`] carries (facial animation, the avatar's
    /// auto-attack, cloth physics, the HUD's flags, the key bindings, the campaign's difficulty,
    /// the AI knowledge...).
    ///
    /// **Every path that installs a game calls this.** The loading worker's install and the
    /// in-game loads (the load window and F9) build their world the same way; the in-game two
    /// skipped it and ran the defaults - facial animation back to full, the avatar no longer
    /// attacking on its own - and the options dialog, filled from the game's copy of the
    /// settings, showed those defaults and wrote them to the file on Accept (settingsload20).
    /// `from_save` is a session the build read from a save (the allied auras come from it),
    /// `false` a fresh game or a portal's map.
    pub(super) fn tie_settings_to_game(&mut self, game: &mut Game, from_save: bool) {
        let kept = if from_save {
            Some(game.world_ref().rules.allied_auras)
        } else {
            self.game.as_deref().map(|old| {
                let value = old.world_ref().rules.allied_auras;
                game.world_for_script().rules.allied_auras = value;
                value
            })
        };
        if let Some(value) = kept {
            game.keep_allied_auras(self.settings.int("Game", "AlliedAuras", 0), value);
        }
        // The order-stagger option (ours, PERF-01-STAGGER-18; owner 11-24). A single game takes
        // the player's row (apply_settings sets it); a multiplayer game takes the HOST's value,
        // which the lobby's setup carried to every peer, and a checkpoint keeps the save's own
        // value - the host's when it saved. A save taken while figures waited finishes its queue
        // either way: the switch goes on and the queue drains over the next ticks.
        let saved_stagger = game.world_ref().order_stagger();
        let refreshing = self.mp_resume_me.is_some();
        let host_stagger = self
            .free_start
            .as_ref()
            .and_then(|s| s.mp.as_ref())
            .map(|mp| mp.order_stagger);
        let stagger = if refreshing {
            saved_stagger
        } else {
            host_stagger.unwrap_or_else(|| self.settings.int("Game", "OrderStagger", 0) != 0)
        };
        let draining = !game.world_ref().plan_queue().is_empty();
        let session = refreshing || host_stagger.is_some();
        game.keep_order_stagger(session.then_some(stagger || draining));
        // "Formations fight on the way" (FORMATION-01-11): the same rule - the host's value in a
        // session, the save's own at a checkpoint.
        let fight = if refreshing {
            game.world_ref().formation_fight()
        } else {
            self.free_start
                .as_ref()
                .and_then(|s| s.mp.as_ref())
                .is_some_and(|mp| mp.formation_fight)
        };
        game.keep_formation_fight(session.then_some(fight));
        // Whether this world is one peer of a session at all: a free game the lobby started as a
        // network game, even when no socket attached ("the game has no lobby socket; it runs
        // alone"), or a checkpoint resumed into one (`game.mp()`). Read by the rules that must not
        // differ by a peer's row (owner 2026-11-28: the avatar's auto-attack).
        let networked =
            game.mp().is_some() || self.free_start.as_ref().is_some_and(|s| s.mp.is_some());
        game.keep_session(networked);
        // A network game's world runs the session's rules: its fog fades on the LAN timer
        // (NET-03, `0x0089A3B1`: `SetLANMode` sets +0x18 to 0x1E), a single game keeps 0x96.
        // Every peer takes it from the same lobby value at the install, before the first fog
        // pass (session setup, like the auto-attack pin below).
        game.world_for_script().set_lan_mode(networked);
        // The owner's rule (2026-11-28): a networked session plays the avatar's auto-attack OFF,
        // whatever this player's row says - the byte is hashed world state, so a session must not
        // differ by a peer's row. Pinned here, at the install, so the first tick already runs on
        // it (a checkpoint from before the rule carried 1); `apply_settings` below clamps the row
        // the same way and sends the value as a command. Session setup, every peer alike.
        if networked {
            let hero = game.world_ref().auto_attack.hero;
            let world = game.world_for_script();
            world.set_auto_attack(0, hero);
            world.set_avatar_chase(false);
        }
        // WORLD-01-6 / MP-01-28: every platform start writes the session word
        // (CAppSession::StartPlatform 0x005BB650 -> 0x006AD540), over what a save carried: a
        // network session turns the bindstone bullet on, single player turns it off.
        game.world_for_script().set_monument_bullets(networked);
        game.apply_settings(&self.settings, &self.tuning_rules);
        game.world_for_script()
            .set_order_stagger(stagger || draining);
    }

    /// The line the HUD shows when saved state could not be restored (REVISIT-001): the count and
    /// the first reason follow it. The load's test reads the same text, so the player's wording is
    /// stated once.
    pub(super) const LOST_STATE_NOTICE: &str = "Some saved map state could not be restored";

    /// Tell the player that saved state was lost (a dump that did not decode, a restore that
    /// failed): a line on the HUD and one in the log per item, never a log line alone.
    pub(super) fn report_lost_state(&mut self, lost: &[String]) {
        if lost.is_empty() {
            return;
        }
        for line in lost {
            self.note(format!("save: {line}"));
        }
        let text = format!(
            "{} ({} problem(s), see the log): {}",
            Self::LOST_STATE_NOTICE,
            lost.len(),
            lost.first().map(String::as_str).unwrap_or_default()
        );
        if let Some(game) = self.game.as_deref_mut() {
            game.notice(&text);
        }
    }

    /// The session's platform dumps become the shell's (a save carries every visited map's
    /// dump, CAMPAIGN-01-09). A fresh new game starts with none; a map change keeps the set it
    /// has and adds the map just left.
    pub(super) fn adopt_session_dumps(&mut self, traveling: bool) {
        match self.session.as_ref() {
            Some(session) => {
                self.dumps = session
                    .dumps()
                    .iter()
                    .map(|d| (d.stem.clone(), d.clone()))
                    .collect();
            }
            None if !traveling => self.dumps.clear(),
            None => {}
        }
    }

    /// The global build queue of the map just installed (bqueue21, ours): a loaded save's record
    /// gives the running map's queue and the stash of the maps the save's player had left; a map
    /// change takes back the queue its destination kept when the player left it; a fresh game
    /// starts with none and forgets the old stash.
    pub(super) fn restore_current_plans(&mut self, traveling: bool) {
        let Some(stem) = self.game.as_deref().map(|game| {
            game.map_path()
                .file_stem()
                .map_or_else(String::new, |s| s.to_string_lossy().into_owned())
        }) else {
            return;
        };
        let record = match self.session.as_ref() {
            Some(session) if !traveling => {
                let (current, stash) =
                    super::saving::decode_plan_records(session.saved_groups()).unwrap_or_default();
                self.plan_stash = stash;
                current
            }
            _ if traveling => self.plan_stash.remove(&stem).unwrap_or_default(),
            _ => {
                self.plan_stash.clear();
                crate::play::PlanRecord::default()
            }
        };
        if !record.is_empty() {
            if let Some(game) = self.game.as_deref_mut() {
                game.restore_plan_record(record);
            }
        }
    }

    /// The running map's fog: the save's own per-seat grid when it restored one (version 12,
    /// SAVE-01-T18), else the map's dump (CAMPAIGN-01-09). The grid is what the player explored,
    /// so a load shows that map and not the dump's; a first visit has no save grid and takes the
    /// dump's.
    pub(super) fn restore_current_fog(&mut self) {
        let Some(stem) = self.game.as_deref().map(|game| {
            game.map_path()
                .file_stem()
                .map_or_else(String::new, |s| s.to_string_lossy().into_owned())
        }) else {
            return;
        };
        let Some((seat, side, saved)) = self.game.as_deref().map(|game| {
            let seat = game.world_ref().figure(game.hero()).map_or(1, |f| f.owner);
            let side = game.world_ref().grid.size();
            let saved = game
                .world_ref()
                .visibility
                .seat(seat)
                .filter(|f| f.side() == side)
                .cloned();
            (seat, side, saved)
        }) else {
            return;
        };
        let from_save = saved.is_some();
        // Last, the engine's own fog chunk: a retail save has no trailer of ours, and its map's
        // explored ground is in `0x0FA2` (REVISIT-009, SAVE-01-T40). The player's figures say
        // whether the planes are live.
        let own_cells: Vec<(u16, u16)> = self
            .game
            .as_deref()
            .map(|game| {
                game.world_ref()
                    .figures()
                    .filter(|(_, f)| f.owner == seat && !f.is_free())
                    .map(|(_, f)| (f.cell.x, f.cell.y))
                    .collect()
            })
            .unwrap_or_default();
        let Some(fog) = saved
            .or_else(|| {
                self.dumps
                    .get(&stem)
                    .and_then(|d| d.fog.clone())
                    .filter(|f| f.side() == side)
            })
            .or_else(|| {
                self.session
                    .as_ref()
                    .and_then(|session| session.engine_fog(side, &own_cells))
            })
        else {
            return;
        };
        let restored = self.game.as_deref_mut().is_some_and(|game| {
            let tick = game.tick();
            // A world without a saved grid takes the dump's as its own tracked seat (FOG-01,
            // `sf_game::visibility`); a loaded one keeps the save's.
            if !from_save {
                game.world_for_script()
                    .visibility
                    .set_seat(seat, fog.clone());
            }
            game.ui_mut().is_some_and(|ui| {
                ui.set_fog(fog, tick);
                true
            })
        });
        if restored {
            self.note(format!("fog: {stem}'s explored map restored"));
        }
    }

    /// The map a fresh start builds: the menu's slot decides (`initFirstMap`, PLAY-01-06) —
    /// Greyfell or the tutorial for slot 0, `P101_Mirraw_Thur` for slot 1, and for slot 2 the
    /// side's map (`P201_Blackwater_Coast` for the Phoenix Gem, `P202_City_Of_Souls` for the
    /// Shadow Blade, PLAY-01-09). `--map` and a map change name their own.
    pub(super) fn map_path(&self) -> PathBuf {
        if let Some(map) = &self.options.map {
            return map.clone();
        }
        let root = self
            .options
            .corpus
            .as_deref()
            .unwrap_or(&self.options.install);
        let rel = if self.tutorial && self.options.load.is_none() {
            TUTORIAL
        } else {
            match self.game_type {
                GameType::OrderOfDawn => GREYFELL,
                GameType::BreathOfWinter => "map/campaign2/P101_Mirraw_Thur.map",
                GameType::ShadowOfThePhoenix if self.sotp_side => {
                    "map/campaign3/P202_City_Of_Souls.map"
                }
                GameType::ShadowOfThePhoenix => "map/campaign3/P201_Blackwater_Coast.map",
                // A free game is not a slot: its map is named, never chosen here (the panel is
                // PP-5a); the fallback is the base campaign's first map.
                GameType::FreeGame => GREYFELL,
            }
        };
        let direct = root.join(rel);
        if direct.is_file() {
            return direct;
        }
        // Not loose under the usual root: the map by name from the roots' folders and packs.
        MapSources::new(&self.map_roots())
            .find(rel)
            .unwrap_or(direct)
    }

    /// A multiplayer player says goodbye before its game goes (orders26), so the others post the
    /// engine's `0x1B90` at once instead of waiting out the silence watch. Every deliberate end comes
    /// here: the way back to the menu ([`Shell::leave_game`]), and the closed window or the quit from
    /// the menu, which both end the window loop. A crash does not: that player may come back.
    pub(super) fn say_goodbye(&mut self) {
        if let Some(mp) = self.game.as_deref_mut().and_then(|g| g.mp_mut()) {
            mp.leave();
        }
    }

    /// Esc: back to the main menu; the game is dropped.
    pub(super) fn leave_game(&mut self) {
        self.say_goodbye();
        self.game = None;
        // A menu return ends any checkpoint load that was pending (mpresume26).
        self.abandon_mp_resume();
        self.pending_scene = Some(Scene::empty());
        // The map's scene wait belongs to the game being left (PERF-01-SCENE-47): the menu's next
        // load starts clean (its own `start_loading` clears these too).
        self.awaiting_scene = false;
        self.scene_handed_for_wait = false;
        self.cloak = None;
        // The frames of the map being left hold whole window images; the menu needs none.
        self.last_game_frame = None;
        self.last_camera = None;
        self.frozen_frame = None;
        self.saveload_request = None;
        self.saveload_armed = false;
        // A map change made the map it arrived on the start map (for the quicksave); a new game
        // starts where the command line said, not on the last map travelled to.
        self.options.map = self.initial_map.clone();
        // The save that started this game, or the unattended start, is spent: left in place the
        // main menu would start the campaign from it again at once (the owner's "Main Menu
        // reloads the game"). The menu waits for the player.
        self.options.load = None;
        self.options.autostart = false;
        if let Err(e) = self.open_menu() {
            self.note(format!("cannot reopen the menu: {e}"));
            self.exit = true;
        }
    }

    /// Leave the game and start `map` as its own run (the scenario's `set map map PATH`, a review
    /// that walks a snow map and then a lava map in one take): the same path a free game's start
    /// takes, without the lobby.
    pub(crate) fn start_map(&mut self, map: &std::path::Path) {
        self.game = None;
        self.pending_scene = Some(Scene::empty());
        self.cloak = None;
        self.last_game_frame = None;
        self.last_camera = None;
        self.frozen_frame = None;
        self.saveload_request = None;
        self.saveload_armed = false;
        // A review's map change is a fresh game, never the `--load` save (which would bring the
        // old map back), and never a portal travel's map.
        self.options.load = None;
        self.travel = None;
        // A relative path resolves under the corpus (the unpacked tree), then the install; a
        // path that is already there (a travel's absolute one) stands.
        let map = if map.is_file() {
            map.to_path_buf()
        } else {
            MapSources::new(&self.map_roots())
                .find(&map.to_string_lossy())
                .unwrap_or_else(|| map.to_path_buf())
        };
        self.options.map = Some(map);
        self.start_loading();
        self.enter(Phase::Loading);
        // `start_loading` enters Loading only when the phase changes; a second review map starts
        // from Loading already, so the state is entered again (the screen rebuilds).
        self.enter(Phase::Loading);
        // The load's first step shows the screen and only the next one builds: the phase must
        // advance from here, or a second review map would never load.
        self.loading_shown = false;
        // The load worker is spawned from the first step; a second map must not find the last
        // map's finished job waiting (it would install the old map again).
        self.load_job = None;
    }

    /// Start the full game on `map` at once (`--start-map`, the editor's Play): the same load a
    /// campaign or free-game start runs - the loading screen, the world, the map's Lua scripts
    /// bound to the script API, the HUD and the in-game menu - with the engine's default avatar
    /// (the creation screen's opening state) when no character is chosen; a free-game map takes
    /// the free game's ready-made hero instead. The game kind comes from the map's folder
    /// ([`GameType::from_map_path`]). `openforce play --map` stays the developer's minimal live
    /// view (no script host, no HUD).
    pub(crate) fn start_full_game(&mut self, map: &std::path::Path) -> Result<(), String> {
        if !map.is_file() {
            return Err(format!("{}: no such map", map.display()));
        }
        let game_type = GameType::from_map_path(map);
        self.game_type = game_type;
        self.tutorial = false;
        self.sotp_side = false;
        self.sotp_template = None;
        self.imported = false;
        self.import_carry = None;
        self.free_start = None;
        self.free_ui = None;
        self.prologue_avatar = None;
        self.avatar = match game_type {
            GameType::FreeGame => None,
            _ => Some(AvatarChoice::engine_start()),
        };
        self.note(format!(
            "start-map: {} ({game_type:?}{})",
            map.display(),
            if self.avatar.is_some() {
                ", the default avatar"
            } else {
                ", the free game's ready-made hero"
            }
        ));
        self.start_map(map);
        Ok(())
    }

    /// The Loading state's two steps: show the screen once, then load.
    pub(super) fn loading_step(&mut self) {
        if self.awaiting_scene {
            // The map is built and its scene is uploading in the window's slices; the loading
            // screen stays until `scene_uploaded` (PERF-01-SCENE-47).
            return;
        }
        if !self.loading_shown {
            self.loading_shown = true;
            self.profile_campaign_start("loading screen shown");
        } else if self.async_load {
            if self.load_job.is_none() {
                self.spawn_load();
                return;
            }
            match self.poll_load() {
                None => {}
                Some(Ok(built)) => self.finish_load(built),
                Some(Err(e)) => self.loading_failed(&e),
            }
        } else if let Err(e) = self.load_game() {
            self.loading_failed(&e);
        }
    }

    pub(super) fn loading_failed(&mut self, e: &sf_render::Error) {
        self.note(format!("loading failed: {e}"));
        // A checkpoint that did not load leaves no session to resume (mpresume26): its state is
        // cleared here, or the next load of any kind would take the session's hero and camera
        // path and `attach_mp_session` would hand the old session to the new game.
        self.abandon_mp_resume();
        self.travel_bar = None;
        self.frozen_frame = None;
        self.cloak = None;
        self.cloak_since = None;
        // A failed map change must not leave its travel behind: the next new game would build
        // the destination with the old carry instead of its own start.
        self.travel = None;
        if let Err(e) = self.open_menu() {
            self.note(format!("cannot reopen the menu: {e}"));
            self.exit = true;
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod revisit_tests {
    use super::*;
    use sf_game::{JobTable, MapGrid, World};

    fn world() -> World {
        World::new(MapGrid::flat(16), JobTable::from_millis(&[]))
    }

    fn dump(scripts: bool) -> PlatformDump {
        PlatformDump {
            version: sf_gamesave::platform::PLATFORM_DUMP_VERSION,
            stem: "001_liannon".into(),
            platform: 1,
            map_path: "map\\Campaign\\001_liannon.map".into(),
            // No engine chunks: `platform::apply` refuses it by name.
            chunks: Vec::new(),
            scripts: scripts.then(|| {
                std::sync::Arc::new(sf_gamesave::scripts::ScriptChunks {
                    machines: sf_save::gdstates::GdStateMachineTable {
                        version: sf_save::gdstates::GD_STATE_MACHINES_VERSION,
                        entries: Vec::new(),
                    },
                    vars: sf_save::scriptvars::ScriptVarTable::decode(&[0, 0, 0, 0]).unwrap(),
                    quests: sf_gamesave::scripts::QuestBook::default(),
                })
            }),
            fog: None,
            chests: Vec::new(),
            corpses: Vec::new(),
        }
    }

    #[test]
    fn a_dump_without_script_state_is_not_applied_and_the_map_starts_over() {
        let mut w = world();
        let mut rebuilt = 0;
        let out = overlay_dump(&mut w, Some(&dump(false)), true, &mut || {
            rebuilt += 1;
            Ok(world())
        })
        .unwrap();
        assert!(out.applied.is_none(), "the world is not overlaid");
        assert_eq!(rebuilt, 0, "nothing was changed, so nothing is rebuilt");
        assert_eq!(out.lost.len(), 1);
        assert!(
            out.lost[0].contains("script state was not saved"),
            "{:?}",
            out.lost
        );
        // A host that runs no scripts (the option) has none to wait for: the dump goes on.
        let out = overlay_dump(&mut w, Some(&dump(false)), false, &mut || Ok(world())).unwrap();
        assert!(
            out.applied.is_none() && out.lost[0].contains("could not be applied"),
            "this dump has no chunks and is refused by apply: {:?}",
            out.lost
        );
    }

    #[test]
    fn a_dump_that_cannot_be_applied_gives_a_whole_fresh_world() {
        let mut w = world();
        w.tick = 777;
        let mut rebuilt = 0;
        let out = overlay_dump(&mut w, Some(&dump(true)), true, &mut || {
            rebuilt += 1;
            let mut fresh = world();
            fresh.tick = 1;
            Ok(fresh)
        })
        .unwrap();
        assert_eq!(rebuilt, 1);
        assert_eq!(w.tick, 1, "the half-changed world was replaced");
        assert!(out.applied.is_none());
        assert!(
            out.lost[0].contains("starts over as a first visit"),
            "{:?}",
            out.lost
        );
        // No dump: nothing happens and nothing is reported.
        let out = overlay_dump(&mut w, None, true, &mut || Ok(world())).unwrap();
        assert!(out.applied.is_none() && out.lost.is_empty());
    }

    fn api() -> Option<sf_scriptapi::ScriptApi> {
        let install = std::env::var_os("SPELLFORCE_INSTALL")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard")
            });
        install
            .join("pak")
            .is_dir()
            .then(|| sf_scriptapi::ScriptApi::new(&install, 1).ok())
            .flatten()
    }

    #[test]
    fn scripts_that_existed_and_do_not_restore_start_empty_never_with_their_init() {
        let Some(mut host) = api() else {
            eprintln!("skipped: no install");
            return;
        };
        let empty = host.export_player_state();
        // No state ever existed: the caller loads the map's scripts, the host is untouched.
        assert!(matches!(
            restore_scripts(&mut host, None, &empty),
            ScriptRestore::Fresh
        ));
        assert!(!host.is_loaded());
        // State existed but could not be read (the export failed at leave, the chunk is damaged):
        // an empty, loaded host - no machines, and `load_with` is not left to run over the world.
        let why = "the dump holds no script state".to_string();
        match restore_scripts(&mut host, Some(Err(why.clone())), &empty) {
            ScriptRestore::Empty(got) => assert_eq!(got, why),
            _ => panic!("an unreadable state is reported as lost"),
        }
        assert!(host.is_loaded());
        assert!(host.model().machines.is_empty(), "no machine, no init");
        // A state that reads restores.
        let mut host = api().unwrap();
        assert!(matches!(
            restore_scripts(&mut host, Some(Ok(empty.clone())), &empty),
            ScriptRestore::Restored
        ));
        assert!(host.is_loaded());
    }
}

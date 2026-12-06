// SPDX-License-Identifier: GPL-3.0-or-later
//! The screens the main menu can open, built and rendered ahead on a worker thread.
//!
//! `J6`: a Campaign click froze the menu for a third of a second. The click's work is
//! `sf-ui`'s build (the pre-game screen loads the frame's art from disk, ~200 ms) plus the
//! first full-window render of the new screen (~140 ms at 1280x720; the CPU renderer samples
//! every pixel bilinearly, so a screen with the background, the frame and its alpha pass costs
//! about three times the main menu's one). Both ran on the window thread, which is why the whole
//! menu stopped.
//!
//! This module moves them off it. One worker thread owns the asset loader; the shell asks it for
//! a screen (`WarmRequest`) and installs the result when it arrives. While the main menu is up
//! the worker builds the pre-game screen for every installed campaign slot and the creation
//! screen for every slot (and the free game), so a click usually finds its screen ready. If it
//! does not, the shell *stays on the current screen* and switches when the worker is done: the
//! click itself never blocks the window thread (`Shell::pending_pregame` / `pending_creator`).
//!
//! The hero preview (`CreatorPreview`: its own `Art` and GPU view) is built on a thread of its
//! own and handed to the window thread when done (perf3-r68, PERF-01-68 round 6).

use super::*;

/// One warmed screen: what was built and the viewport it was rendered at (its widget tree keeps
/// the picture, UI-TREE-08: the window thread adopts it with its own fonts).
pub(super) struct WarmScreen<T> {
    pub(super) screen: T,
    pub(super) view: Viewport,
}

/// The pre-game screens built ahead, by campaign slot.
pub(super) type WarmScreens = BTreeMap<Option<u8>, WarmScreen<sf_ui::Pregame>>;
/// The creation screens built ahead, by (campaign, free game).
pub(super) type WarmCreators =
    std::collections::HashMap<(sf_ui::Campaign, bool), WarmScreen<CharCreate>>;

/// What the shell asks the worker for.
pub(super) enum WarmRequest {
    Pregame(Option<u8>),
    Creator(sf_ui::Campaign, bool),
    SaveLoad(SaveLoadMode),
    /// Parse the save rows of these folders (J6: `rows_from_dirs` reads and parses every save,
    /// ~1.5 s for the retail install, and ran on the window thread). The `u64` is the request's
    /// generation: a reply whose generation is stale (a save or a delete wrote the folders while
    /// it was parsed) is dropped.
    SaveRows(Vec<PathBuf>, u64),
    /// The pre-game screen's inline saved-games list (round 47, item 13: the click that opened
    /// the screen built it and its fonts on the window thread, ~180 ms).
    PregameList,
    /// The Custom Campaigns list: its discovery and its screen (MOD-02-16).
    Custom,
    /// Draw the pre-game picture for a screen the shell already set up (its inline save list and
    /// its hero panel are in it): the picture is a full-window draw of 550+ ms and must not run
    /// on the window thread. The screen and its list are lent for the round trip and come back
    /// with the frame (`perf-r48`).
    PregamePicture(Box<PregameLend>),
    /// Put the saved hero's name and arrows on a warm pre-game screen and repaint those areas in
    /// its picture, before anybody clicks (pregame-r59): the click then finds a picture that
    /// already shows the hero.
    PregameHero(Box<HeroPrep>),
    /// Build the main menu's options screen and draw its picture (the first Options click of a
    /// session paid ~1.5 s of art and first render on the window thread at 4K): the settings it
    /// opens with, whether the Mods button shows, and the window size.
    Options(Box<(sf_ui::Settings, bool, Viewport)>),
}

/// What a [`WarmRequest::PregameHero`] carries: the warm screen with its picture and the hero
/// to show on it.
pub(super) struct HeroPrep {
    pub(super) slot: Option<u8>,
    pub(super) screen: WarmScreen<sf_ui::Pregame>,
    pub(super) name: String,
    pub(super) index: usize,
    pub(super) count: usize,
}

impl WarmRequest {
    /// The job's name for the profile lines.
    fn name(&self) -> &'static str {
        match self {
            WarmRequest::Pregame(_) => "pregame screen",
            WarmRequest::Creator(..) => "creator screen",
            WarmRequest::SaveLoad(_) => "save/load window",
            WarmRequest::SaveRows(..) => "save rows",
            WarmRequest::PregameList => "pregame list",
            WarmRequest::Custom => "custom list",
            WarmRequest::PregamePicture(_) => "pregame picture",
            WarmRequest::PregameHero(_) => "pregame hero",
            WarmRequest::Options(_) => "options screen",
        }
    }
}

/// What a [`WarmRequest::PregamePicture`] carries: the screen, its list and the size to draw at.
/// The screen's kept picture is the bare screen; the damage the window thread measured with
/// [`sf_ui::Pregame::prepare`] (the hero's name and arrows, the list coming in) is what the worker
/// repaints in it before it hands the screen back.
pub(super) struct PregameLend {
    pub(super) slot: Option<u8>,
    /// The save list's header the screen was built with (`MOD-02-43`).
    pub(super) title: sf_ui::PreTitle,
    pub(super) screen: sf_ui::Pregame,
    pub(super) list: SaveLoadUi,
    pub(super) view: Viewport,
}

/// What the worker finished. The screens are boxed: a `CharCreate` is much larger than a
/// `Pregame` (clippy's `large_enum_variant`).
pub(super) enum Warmed {
    Pregame(Option<u8>, Box<WarmScreen<sf_ui::Pregame>>),
    Creator(sf_ui::Campaign, bool, Box<WarmScreen<CharCreate>>),
    SaveLoad(SaveLoadMode, Box<(SaveLoadWindow, FontSet)>),
    PregameList(Box<(SaveLoadWindow, FontSet)>),
    SaveRows(Vec<PathBuf>, u64, Vec<sf_ui::SaveRow>),
    /// `None` when the list could not be built (a click then builds it in line).
    Custom(Option<Box<super::custom::WarmCustom>>),
    /// The pre-game screen with its picture drawn, and the list the shell lent for it. `false`
    /// when the draw failed: the shell that lent them draws in line then.
    PregamePicture(Box<(PregameLend, bool)>),
    /// The warm screen back with the hero on it and its picture repainted (`false`: the repaint
    /// could not be made; the shell then builds the screen again).
    PregameHero(Option<u8>, Box<(sf_ui::Pregame, Viewport, bool)>),
    /// The options screen built and drawn: its window, the canvas faces, the picture, the
    /// settings it opened with and the size it was drawn for.
    Options(Box<WarmOptions>),
}

/// What a [`Warmed::Options`] carries.
pub(super) struct WarmOptions {
    pub(super) window: sf_ui::OptionsWindow,
    pub(super) layout: FontSet,
    pub(super) picture: sf_ui::OptionsPicture,
    pub(super) settings: sf_ui::Settings,
}

/// The shell's end of the worker: what it finished, and the requests it takes.
pub(super) struct Warmer {
    rx: std::sync::mpsc::Receiver<Warmed>,
    pub(super) tx: std::sync::mpsc::Sender<WarmRequest>,
    /// The click worker's queue (menuperf-r59): the jobs a click waits for. The main worker runs
    /// long warm-up jobs (a creation screen is ~1 s); a click's picture must not queue behind
    /// one, so these go to a second thread that does nothing else.
    pub(super) fast: std::sync::mpsc::Sender<WarmRequest>,
}

#[cfg(test)]
impl Warmer {
    /// A warmer whose worker is gone (the ends it would talk to are dropped): a test only needs
    /// to know whether the shell still holds one.
    pub(super) fn idle() -> Warmer {
        let (_done, rx) = std::sync::mpsc::channel::<Warmed>();
        let (tx, _requests) = std::sync::mpsc::channel::<WarmRequest>();
        let (fast, _fast_requests) = std::sync::mpsc::channel::<WarmRequest>();
        Warmer { rx, tx, fast }
    }
}

/// Draw the pre-game picture for a lent screen: the damage the window thread measured (the
/// hero's name and arrows, the list that comes in with its frame and rows) is repainted in the
/// screen's kept picture (UI-TREE-14), or the whole window is drawn when there is none. The
/// full-window draw is 550-600 ms at 720p and ~5 s at 4K; the list's area is a fraction of it.
fn draw_pregame_picture(lend: PregameLend, fonts: &FontSet) -> Warmed {
    let PregameLend {
        slot,
        title,
        mut screen,
        list,
        view,
    } = lend;
    let began = std::time::Instant::now();
    let shown = Some(&list.window).filter(|w| w.style() == sf_ui::ListStyle::Pregame);
    let drawn = screen.image(fonts, view, shown).is_ok();
    if crate::perf_probe::profiling() {
        eprintln!(
            "profile: pregame picture ({:?}), drawn in {:.0} ms",
            screen.last_painted(),
            began.elapsed().as_secs_f64() * 1000.0
        );
    }
    Warmed::PregamePicture(Box::new((
        PregameLend {
            slot,
            title,
            screen,
            list,
            view,
        },
        drawn,
    )))
}

/// Show the hero on a warm screen and repaint the changed areas in its picture.
fn apply_hero_to_warm(prep: HeroPrep, fonts: &FontSet) -> Warmed {
    let HeroPrep {
        slot,
        screen: warm,
        name,
        index,
        count,
    } = prep;
    let WarmScreen { mut screen, view } = warm;
    // The nodes are measured with this thread's fonts, the picture stays the kept one.
    screen.adopt(fonts, view);
    screen.set_hero_name(&name);
    screen.set_hero_nav(index, count);
    let repainted = screen.image(fonts, view, None).is_ok();
    Warmed::PregameHero(slot, Box::new((screen, view, repainted)))
}
/// The click worker: its own loader and fonts, and only the jobs a click waits for.
fn spawn_click_worker(
    install: PathBuf,
    corpus: Option<PathBuf>,
    view: Viewport,
    tx_out: std::sync::mpsc::Sender<Warmed>,
) -> std::sync::mpsc::Sender<WarmRequest> {
    let (tx, rx) = std::sync::mpsc::channel::<WarmRequest>();
    let _ = std::thread::Builder::new()
        .name("openforce-warm-click".to_string())
        .spawn(move || {
            let mut loader = ui_loader(&install, corpus.as_deref());
            let Ok(fonts) = FontSet::load(&mut loader, view.height, FONTS) else {
                return;
            };
            while let Ok(req) = rx.recv() {
                let began = std::time::Instant::now();
                let (name, done) = match req {
                    WarmRequest::PregamePicture(lend) => {
                        ("pregame picture", draw_pregame_picture(*lend, &fonts))
                    }
                    WarmRequest::PregameHero(prep) => {
                        ("pregame hero", apply_hero_to_warm(*prep, &fonts))
                    }
                    _ => continue,
                };
                let sent = tx_out.send(done);
                if crate::perf_probe::profiling() {
                    eprintln!(
                        "profile: warm job {name} (click worker) took {:.0} ms",
                        began.elapsed().as_secs_f64() * 1000.0
                    );
                }
                if sent.is_err() {
                    return;
                }
            }
        });
    tx
}

impl Shell {
    /// Let go of the screens before the game (PERF-01-96): the campaign and creation
    /// screens and the lists built ahead hold their window-sized pictures and the sheets they
    /// draw. A new warm worker builds them again when the menu is next opened, off the window
    /// thread. The main menu stays (its picture is repainted on the window thread, about
    /// 230 ms at 3840x2160), and so does the warm worker while the game runs: the game's own
    /// save windows ask it for their rows.
    pub(super) fn release_menu_art(&mut self) {
        // A click still waiting for one of them keeps them (it is about to be shown).
        if self.pending_pregame.is_some() || self.pending_creator.is_some() || self.pending_custom {
            return;
        }
        self.pregame = None;
        self.options_ui = None;
        self.warm_screens = WarmScreens::new();
        self.warm_creators = WarmCreators::new();
        self.warm_pregame_list = None;
        self.warm_custom = None;
        self.menu_art_released = true;
    }

    /// Start the warmer for `viewport`, once, and ask it for the screens the menu can open. The
    /// windowed run only: the headless smoke builds its screens in line so its steps stay
    /// exactly as they were.
    pub(super) fn warm_screens(&mut self, viewport: (u32, u32)) {
        if self.warmer.is_some() || !self.async_load {
            return;
        }
        let Some(boot) = self.boot.as_ref() else {
            return;
        };
        let strings = boot.strings.clone();
        let addons = boot.addons;
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let setup_began = std::time::Instant::now();
        let mut slots: Vec<Option<u8>> = vec![Some(0)];
        if addons.addon1 || addons.addon2 {
            slots.push(Some(1));
        }
        if addons.addon2 {
            slots.push(Some(2));
        }
        // The creation screen's inputs that need the database, built here and moved in.
        let (abilities, cap, entries) = match boot.catalogs.database.as_deref() {
            Some(db) => (
                AbilityNames::from_database(db, sf_data::language::text_language()),
                boot.catalogs
                    .units
                    .as_ref()
                    .map_or(40, |u| u.start_stat_cap()),
                saves::list_characters(
                    &self.options.install,
                    saves::portable_save_dir().as_deref(),
                ),
            ),
            None => (AbilityNames::default(), 40, Vec::new()),
        };
        let campaigns: Vec<(sf_ui::Campaign, bool)> = slots
            .iter()
            .map(|slot| match slot {
                Some(1) => (sf_ui::Campaign::BreathOfWinter, false),
                Some(2) => (sf_ui::Campaign::ShadowOfThePhoenix, false),
                _ => (sf_ui::Campaign::OrderOfDawn, false),
            })
            .chain(std::iter::once((sf_ui::Campaign::OrderOfDawn, true)))
            .collect();
        let (install, corpus) = (self.options.install.clone(), self.options.corpus.clone());
        let custom_src = self.custom_sources();
        if crate::perf_probe::profiling() {
            eprintln!(
                "profile: warm setup on the window thread {:.1} ms (ability names, character saves, custom sources)",
                setup_began.elapsed().as_secs_f64() * 1000.0
            );
        }
        let (install_fast, corpus_fast) = (install.clone(), corpus.clone());
        let (tx_out, rx) = std::sync::mpsc::channel::<Warmed>();
        let tx_fast = tx_out.clone();
        let (tx, rx_req) = std::sync::mpsc::channel::<WarmRequest>();
        let spawned = std::thread::Builder::new()
            .name("openforce-warm".to_string())
            .spawn(move || {
                // The loader lives on this thread: `AssetLoader` is not `Send` (its source is a
                // trait object), so the textures are read here.
                let mut loader = ui_loader(&install, corpus.as_deref());
                let Ok(fonts) = FontSet::load(&mut loader, view.height, FONTS) else {
                    return;
                };
                // The boot warm-up, then whatever the shell asks for. `queue.pop()` takes the
                // last entry first, so the list is written from the least urgent to the most: the
                // campaign screens a first click opens come before the creators, the save lists
                // and the custom list (uiperf-r45: the first campaign's screen was built last).
                let mut queue: Vec<WarmRequest> = [
                    WarmRequest::Custom,
                    WarmRequest::SaveLoad(SaveLoadMode::Save),
                    WarmRequest::SaveLoad(SaveLoadMode::Load),
                    WarmRequest::PregameList,
                ]
                .into_iter()
                .chain(
                    campaigns
                        .iter()
                        .filter(|(_, free)| !free)
                        .rev()
                        .map(|(campaign, free)| WarmRequest::Creator(*campaign, *free)),
                )
                // The free game's creator (owner 2026-12-02, UI-01-R26-netui29): Free Game no
                // longer shows the pre-load screen, so this is the screen its button opens on a
                // machine without a character save (a save opens the free-game screen at once).
                // It is popped before the campaigns' creators: the free-game click no longer has
                // the old load screen's build time as headroom.
                .chain(
                    campaigns
                        .iter()
                        .filter(|(_, free)| *free)
                        .map(|(campaign, free)| WarmRequest::Creator(*campaign, *free)),
                )
                // The other slots' pre-game screens (the free game's own, slot `None`, is not
                // reached any more: no click opens it, UI-01-R26-netui29).
                .chain(slots.iter().rev().map(|slot| WarmRequest::Pregame(*slot)))
                // The first Campaign click needs the pre-game screen AND its inline saved-games
                // list: the list goes last in the vector, so the worker pops it first.
                .chain(std::iter::once(WarmRequest::PregameList))
                .collect();
                loop {
                    while let Ok(req) = rx_req.try_recv() {
                        queue.push(req);
                    }
                    let Some(req) = queue.pop() else {
                        // Nothing to do: wait for a request, then keep draining.
                        match rx_req.recv() {
                            Ok(req) => {
                                queue.push(req);
                                continue;
                            }
                            Err(_) => return,
                        }
                    };
                    let job_name = req.name();
                    let job_began = std::time::Instant::now();
                    let queued = queue.len();
                    let sent = match req {
                        WarmRequest::Pregame(slot) => {
                            let Ok(mut screen) =
                                sf_ui::Pregame::new(&mut loader, &strings, addons, slot)
                            else {
                                continue;
                            };
                            // The picture is the bare screen, kept in its tree (UI-TREE-14): the
                            // click lends it back, and the worker repaints the hero's name and
                            // the saved-games list's area in it (menuperf-r59).
                            if screen.image(&fonts, view, None).is_err() {
                                continue;
                            }
                            tx_out
                                .send(Warmed::Pregame(slot, Box::new(WarmScreen { screen, view })))
                        }
                        WarmRequest::Creator(campaign, free_game) => {
                            let Ok(mut screen) = CharCreate::new(
                                &mut loader,
                                &strings,
                                abilities.clone(),
                                addons,
                                cap,
                                entries.clone(),
                                campaign,
                            ) else {
                                continue;
                            };
                            if free_game {
                                screen.set_free_game(&strings);
                            }
                            // The picture is kept in the screen's tree; its layout is fitted to
                            // the fonts first, as the window thread's draw does (UI-TREE-14).
                            if screen.image(&fonts, view).is_err() {
                                continue;
                            }
                            tx_out.send(Warmed::Creator(
                                campaign,
                                free_game,
                                Box::new(WarmScreen { screen, view }),
                            ))
                        }
                        WarmRequest::Options(boxed) => {
                            let (settings, mods_button, view) = *boxed;
                            let Ok(mut window) = sf_ui::OptionsWindow::new(
                                &mut loader,
                                &strings,
                                super::settings::pregame_background(addons),
                            ) else {
                                continue;
                            };
                            window.set_mods_button(mods_button);
                            window.open(sf_ui::OptionsContext::MainMenu, &settings);
                            let Ok(layout) = FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS)
                            else {
                                continue;
                            };
                            // The first picture is the kept one's whole draw; the window thread
                            // adopts it and repaints only what changes (UI-TREE-17).
                            let mut picture = sf_ui::OptionsPicture::default();
                            if picture.image(&window, &layout, &fonts, view).is_err() {
                                continue;
                            }
                            picture.lend();
                            tx_out.send(Warmed::Options(Box::new(WarmOptions {
                                window,
                                layout,
                                picture,
                                settings,
                            })))
                        }
                        WarmRequest::SaveLoad(mode) => {
                            let Ok(window) = SaveLoadWindow::new(&mut loader, &strings, mode)
                            else {
                                continue;
                            };
                            let Ok(layout) = FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS)
                            else {
                                continue;
                            };
                            // The popup's art is sampled now, on this thread, into the shared
                            // skin cache: its first open then only blends.
                            if let Ok(mut surface) =
                                sf_render::hud::Surface::new(view.width, view.height)
                            {
                                let mut paint =
                                    sf_ui::Paint::filling(&mut surface, &layout, &fonts);
                                window.draw(&mut paint);
                            }
                            tx_out.send(Warmed::SaveLoad(mode, Box::new((window, layout))))
                        }
                        WarmRequest::PregameList => {
                            let Ok(window) = SaveLoadWindow::new_pregame(&mut loader, &strings)
                            else {
                                continue;
                            };
                            let Ok(layout) = FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS)
                            else {
                                continue;
                            };
                            tx_out.send(Warmed::PregameList(Box::new((window, layout))))
                        }
                        WarmRequest::SaveRows(dirs, stamp) => {
                            let rows = crate::saves::rows_from_dirs(&dirs);
                            tx_out.send(Warmed::SaveRows(dirs, stamp, rows))
                        }
                        WarmRequest::PregamePicture(boxed) => {
                            // Normally served by the click worker; kept for a request that
                            // reaches this queue anyway.
                            tx_out.send(draw_pregame_picture(*boxed, &fonts))
                        }
                        WarmRequest::PregameHero(prep) => {
                            tx_out.send(apply_hero_to_warm(*prep, &fonts))
                        }
                        WarmRequest::Custom => {
                            match super::custom::build_custom(&mut loader, &custom_src) {
                                Ok(built) => {
                                    // The picture is drawn here and kept inside the screen's
                                    // tree; the window thread adopts it (`install_warm_custom`).
                                    let mut screen = built.screen;
                                    let _ = screen.image(&fonts, view);
                                    tx_out.send(Warmed::Custom(Some(Box::new(
                                        super::custom::WarmCustom {
                                            entries: built.entries,
                                            variants: built.variants,
                                            rejected: built.rejected,
                                            screen,
                                            view,
                                        },
                                    ))))
                                }
                                Err(_) => tx_out.send(Warmed::Custom(None)),
                            }
                        }
                    };
                    if crate::perf_probe::profiling() {
                        eprintln!(
                            "profile: warm job {job_name} took {:.0} ms ({queued} more queued)",
                            job_began.elapsed().as_secs_f64() * 1000.0
                        );
                    }
                    if sent.is_err() {
                        return;
                    }
                }
            });
        match spawned {
            Ok(_) => {
                self.warmer = Some(Warmer {
                    rx,
                    tx,
                    fast: spawn_click_worker(install_fast, corpus_fast, view, tx_fast),
                });
            }
            Err(e) => self.note(format!("no screen warmer: {e}")),
        }
    }

    /// Build the hero preview, its art and its pipelines (J6). The preview is `Rc<Art>` and
    /// cannot move to the worker; without this the first creation screen paid `Art::open`
    /// (~200 ms) and the preview's first render (~125 ms) on the window thread. The preview is
    /// kept for later creation screens (`Shell::preview_cache`).
    pub(super) fn warm_preview(&mut self, viewport: (u32, u32)) {
        if self.preview_cache.is_some() || self.preview_job.is_some() || !self.options.art {
            return;
        }
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let Some(boot) = self.boot.as_ref() else {
            return;
        };
        // A handle (a copy of the database was 74 ms here).
        let Some(db) = boot.catalogs.database.clone() else {
            return;
        };
        // The look the campaign screen's saved-hero preview shows (campload-r46): the saves
        // carry no appearance, so every hero previews in the default look - warming that
        // model here means the first Campaign click shows the avatar at once, instead of
        // loading and uploading it on the window thread (~650 ms) at the first draw. The
        // creation screen's opening state (engine_start, another school) loads its own
        // model at its first frame, as the campaign screen did before.
        let choice = sf_game::AvatarChoice::default();
        let key = super::creation::preview_key(&choice, None);
        let figure = super::creation::dressed_figure(&choice, &boot.catalogs, None);
        let install = self.options.install.clone();
        // Everything else runs on a worker (perf3-r68): the art (~260 ms), the preview's own
        // renderer, its sky and pipelines (~330 ms) were the menu's second frame, ~770 ms at 4K.
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("openforce-warm-preview".to_string())
            .spawn(move || {
                let began = std::time::Instant::now();
                let built = super::creation::build_preview(&install, &db).map(|mut preview| {
                    let _ = preview.show(key, figure, &choice);
                    let mut frame = sf_render::gpu::Frame {
                        width: view.width,
                        height: view.height,
                        rgba8: vec![0; (view.width as usize) * (view.height as usize) * 4],
                    };
                    let _ = preview.draw_in(&mut frame, view, sf_ui::charcreate::preview_rect());
                    // The campaign screen's own preview rectangle: the first draw there compiles
                    // the draw's pipelines (the first PreGame frame's ~1 s stall, round 47 item 13).
                    let _ = preview.draw_in(&mut frame, view, sf_ui::pregame::hero_preview_rect());
                    Box::new(preview)
                });
                if crate::perf_probe::profiling() {
                    eprintln!(
                        "profile: hero preview warmed on its worker in {:.0} ms",
                        began.elapsed().as_secs_f64() * 1000.0
                    );
                }
                let _ = tx.send(built);
            });
        match spawned {
            Ok(_) => self.preview_job = Some(rx),
            Err(e) => self.note(format!("no preview warmer: {e}")),
        }
    }

    /// Ask the worker for a screen (a no-op without a worker).
    pub(super) fn request_screen(&self, req: WarmRequest) {
        if let Some(w) = self.warmer.as_ref() {
            let _ = w.tx.send(req);
        }
    }

    /// Ask the worker to parse this slot's save rows, once per folder set (J6).
    pub(super) fn request_save_rows(&mut self) {
        if self.warmer.is_none() {
            return;
        }
        let dirs = self.save_list_dirs();
        if self.warm_rows.contains_key(&dirs) || !self.rows_requested.insert(dirs.clone()) {
            return;
        }
        let stamp = self.rows_stamp.get(&dirs).copied().unwrap_or(0);
        self.request_screen(WarmRequest::SaveRows(dirs, stamp));
    }

    /// The save folders changed (a save or a delete): the parsed rows are stale, and a reply the
    /// worker is still parsing for these folders is dropped when it arrives
    /// ([`Warmed::SaveRows`]'s generation).
    pub(super) fn invalidate_save_rows(&mut self) {
        // The import panel's list reads the same files (SAVE-01-78).
        for dirs in [self.save_list_dirs(), self.import_panel_dirs()] {
            *self.rows_stamp.entry(dirs.clone()).or_insert(0) += 1;
            self.warm_rows.remove(&dirs);
            self.rows_requested.remove(&dirs);
        }
    }

    /// Whether a pre-game picture the warm worker drew may be installed now (perf-r48): only
    /// while the shell still shows the main menu. A click that left it while the picture was
    /// drawn (the save/load panel, a load) has given `self.saveload` to that screen, and the
    /// returned pre-game list must not be installed over it; a `false` here drops the lend.
    pub(super) fn pregame_picture_wanted(&self) -> bool {
        self.phase == Phase::MainMenu
    }

    /// Take whatever the warmer finished (called once per frame; the maps are small).
    pub(super) fn poll_warmer(&mut self) {
        // The hero preview's worker (perf3-r68): kept as soon as it is done, so no screen waits.
        if let Some(job) = self.preview_job.as_ref() {
            match job.try_recv() {
                Ok(Ok(preview)) => {
                    self.preview_job = None;
                    if self.preview_cache.is_none() {
                        self.preview_cache = Some(preview);
                    }
                }
                Ok(Err(e)) => {
                    self.preview_job = None;
                    self.preview_failed = true;
                    self.note(e);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.preview_job = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let mut done: Vec<Warmed> = Vec::new();
        let mut gone = false;
        if let Some(w) = self.warmer.as_ref() {
            // Nothing more right now; a disconnected channel stays quiet (the flags below are the
            // one place that has to hear about it: a screen lent for its picture would be lost).
            loop {
                match w.rx.try_recv() {
                    Ok(item) => done.push(item),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        gone = true;
                        break;
                    }
                }
            }
        }
        if gone && self.pending_pregame_picture {
            self.pregame_picture_lost();
        }
        for item in done {
            // A screen the worker finishes after a game took over is let go too: the next
            // visit to the menu warms them afresh ([`Shell::release_menu_art`]).
            let for_the_menu = matches!(
                item,
                Warmed::Pregame(..)
                    | Warmed::PregameHero(..)
                    | Warmed::Creator(..)
                    | Warmed::Options(_)
                    | Warmed::PregameList(_)
                    | Warmed::Custom(Some(_))
            );
            if self.menu_art_released && for_the_menu {
                continue;
            }
            match item {
                Warmed::Pregame(slot, s) => {
                    self.warm_screens.insert(slot, *s);
                    self.hero_prep.remove(&slot);
                }
                Warmed::PregameHero(slot, boxed) => {
                    let (screen, view, repainted) = *boxed;
                    if repainted {
                        self.hero_prep.insert(slot, true);
                        self.warm_screens.insert(slot, WarmScreen { screen, view });
                    } else {
                        // The repaint could not be made: build the screen again.
                        self.hero_prep.remove(&slot);
                        self.request_screen(WarmRequest::Pregame(slot));
                    }
                }
                Warmed::PregamePicture(boxed) => {
                    let (lend, _drawn) = *boxed;
                    self.pending_pregame_picture = false;
                    // Only while the shell still shows the main menu. A click that left it while
                    // the picture was drawn (the save/load panel, a load) has given `self.saveload`
                    // to that screen: installing the pre-game list would overwrite it and the
                    // other screen would draw the wrong list (perf-r48). The screen came back to
                    // a shell that no longer shows it, so it is dropped.
                    if self.pregame_picture_wanted() {
                        // A draw that failed leaves the screen without a picture: the window
                        // thread draws it, as it did before the worker had this job.
                        self.pregame = Some(PregameUi {
                            screen: lend.screen,
                            slot: lend.slot,
                            title: lend.title,
                        });
                        self.saveload = Some(lend.list);
                        self.pregame_up = true;
                        self.enter(Phase::PreGame);
                    }
                }
                Warmed::Creator(campaign, free_game, s) => {
                    self.warm_creators.insert((campaign, free_game), *s);
                }
                Warmed::SaveLoad(mode, s) => {
                    self.warm_saveload.insert(mode, *s);
                }
                Warmed::Options(warm) => {
                    // Only while nobody opened the screen the slow way meanwhile.
                    if self.options_ui.is_none() {
                        let WarmOptions {
                            window,
                            layout,
                            picture,
                            settings,
                        } = *warm;
                        self.options_ui = Some(super::settings::OptionsUi {
                            window,
                            layout,
                            picture,
                            warm_settings: Some(settings),
                        });
                    }
                }
                Warmed::PregameList(boxed) => {
                    self.warm_pregame_list = Some(boxed);
                }
                Warmed::SaveRows(dirs, stamp, rows) => {
                    // A reply from before a save or a delete is stale: the folders changed while
                    // it was parsed.
                    if self.rows_stamp.get(&dirs).copied().unwrap_or(0) == stamp {
                        self.warm_rows.insert(dirs, rows);
                    }
                }
                Warmed::Custom(Some(warm)) => {
                    self.warm_custom = Some(*warm);
                }
                Warmed::Custom(None) => {
                    // The worker could not build it: a click waiting for it builds it in line.
                    if std::mem::take(&mut self.pending_custom) {
                        self.open_custom_in_line();
                    }
                }
            }
        }
        self.prepare_warm_hero();
    }

    /// While the menu is up: once a warm pre-game screen and its save rows are both there, put
    /// the hero on the screen and repaint the name and arrows in its picture on the click worker
    /// (pregame-r59). The click then lends a picture that already shows the hero; before this the
    /// click paid the name label's repaint (~190 ms at 4K). The hero is the one
    /// [`Shell::apply_pregame_heroes`] will pick from the same rows (it keeps the shown name).
    fn prepare_warm_hero(&mut self) {
        if self.phase != Phase::MainMenu {
            return;
        }
        let current = self.game_type.campaign_slot();
        self.prepare_warm_hero_for(current);
        // The free game used to open the pre-load screen `None` from its button (r60), sharing
        // slot 0's folders (PLAY-01-01). Since owner 2026-12-02 (UI-01-R26-netui29) no click opens
        // it: Free Game goes to the free-game screen or the creator, so only the current slot's
        // screen is prepared.
    }

    /// [`Shell::prepare_warm_hero`] for one pre-game slot whose rows are the current folder set's.
    fn prepare_warm_hero_for(&mut self, slot: Option<u8>) {
        if self.hero_prep.contains_key(&slot) {
            return;
        }
        let Some(fast) = self.warmer.as_ref().map(|w| w.fast.clone()) else {
            return;
        };
        let view = Viewport::new(self.last_viewport.0.max(1), self.last_viewport.1.max(1));
        if !self.warm_screens.get(&slot).is_some_and(|w| w.view == view) {
            return;
        }
        let Some(rows) = self.warm_rows.get(&self.save_list_dirs()) else {
            return;
        };
        let (first, then) = self.hero_preference();
        let heroes =
            super::heroes::Heroes::from_rows(rows.clone(), first.as_deref(), then.as_deref());
        let (name, index, count) = (
            heroes.current().unwrap_or("").to_string(),
            heroes.index(),
            heroes.count(),
        );
        let Some(screen) = self.warm_screens.remove(&slot) else {
            return;
        };
        self.hero_prep.insert(slot, false);
        let prep = HeroPrep {
            slot,
            screen,
            name,
            index,
            count,
        };
        if let Err(std::sync::mpsc::SendError(WarmRequest::PregameHero(prep))) =
            fast.send(WarmRequest::PregameHero(Box::new(prep)))
        {
            // The click worker is gone: keep the screen as it was.
            self.hero_prep.remove(&slot);
            self.warm_screens.insert(slot, prep.screen);
        }
    }

    /// The warm worker took the pre-game screen for its picture and then stopped: nothing will
    /// come back. The screen went with it, so it is built again in line (a rare path - the worker
    /// only stops on a panic).
    pub(super) fn pregame_picture_lost(&mut self) {
        self.pending_pregame_picture = false;
        self.warmer = None;
        self.pregame = None;
        self.saveload = None;
        self.pending_pregame = None;
        self.pending_pregame_rows = false;
        if self.phase == Phase::MainMenu {
            let _ = self.open_pregame();
        }
    }

    /// Switch to a screen the worker has finished building (a click asked for it while it was
    /// not ready; see [`Shell::pending_pregame`]). A no-op while nothing is pending.
    pub(super) fn resolve_pending_screens(&mut self, viewport: (u32, u32)) {
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        if let Some(slot) = self.pending_pregame {
            if self.take_warm_pregame(slot, view) {
                self.pending_pregame = None;
                // The screen is up; the phase switches when its rows are (the same rule as a
                // direct click, see [`Shell::finish_pregame_open`]).
                self.finish_pregame_open();
            }
        }
        // The pre-game screen waits on its save rows: switch once the worker has them (a click
        // that moved elsewhere meanwhile drops the wait).
        if self.pending_pregame_rows {
            if self.phase != Phase::MainMenu {
                self.pending_pregame_rows = false;
            } else if self.warm_rows.contains_key(&self.save_list_dirs()) {
                self.pending_pregame_rows = false;
                self.pending_pregame_ready = true;
            }
        }
        // The screen, its list and its rows are ready: install them and hand the picture to the
        // worker, here on a frame (not in the click's event handler, perf-r48).
        if self.pending_pregame_ready {
            self.pending_pregame_ready = false;
            if self.phase == Phase::MainMenu {
                self.open_pregame_ready(view);
            }
        }
        if let Some((campaign, free_game)) = self.pending_creator {
            if let Some(screen) = self.take_warm_creator(campaign, free_game, view) {
                self.pending_creator = None;
                self.stash_preview();
                let preview = self.make_preview();
                self.creator = Some(Box::new(CreatorUi {
                    screen,
                    preview,
                    campaign,
                    free_game,
                }));
                self.enter(Phase::CharCreate);
                if self.pending_predefined {
                    self.apply_predefined_panel();
                }
            }
        }
        if self.pending_custom && self.install_warm_custom() {
            self.pending_custom = false;
        }
        if let Some(mode) = self.pending_saveload {
            let dirs = self.save_list_dirs();
            if self.warm_rows.contains_key(&dirs) {
                self.pending_saveload = None;
                self.open_save_load(mode);
            }
        }
    }

    /// The warmed pre-game screen for `slot` and the window's `view`: install it (moving the
    /// screen out of the map) and return whether one was ready.
    pub(super) fn take_warm_pregame(&mut self, slot: Option<u8>, view: Viewport) -> bool {
        let Some(warm) = self.warm_screens.remove(&slot) else {
            return false;
        };
        if warm.view != view && crate::perf_probe::profiling() {
            eprintln!(
                "profile: warm pregame screen at {:?} vs window {:?}: picture stale",
                (warm.view.width, warm.view.height),
                (view.width, view.height)
            );
        }
        // The warm picture is the bare screen (no list); the lend to the click worker adds the
        // list's area to it (menuperf-r59). The nodes are measured with the window's fonts and
        // the picture stays the kept one when it is for a window of this font height.
        let _ = self.fonts_for(view.height);
        let mut screen = warm.screen;
        if let Some((_, fonts)) = self
            .ui_fonts
            .as_ref()
            .filter(|(height, _)| *height == warm.view.height)
        {
            screen.adopt(fonts, warm.view);
        }
        self.pregame = Some(PregameUi {
            screen,
            slot,
            // The warmed screen is the slot's own (a custom campaign's is built on the click,
            // `MOD-02-43`).
            title: sf_ui::PreTitle::Slot(slot),
        });
        true
    }

    /// The warmed creation screen for `(campaign, free_game)`: install it and return it, its
    /// picture kept in its tree (adopted with the window's fonts).
    pub(super) fn take_warm_creator(
        &mut self,
        campaign: sf_ui::Campaign,
        free_game: bool,
        view: Viewport,
    ) -> Option<CharCreate> {
        let warm = self.warm_creators.remove(&(campaign, free_game))?;
        let _ = self.fonts_for(view.height);
        let mut screen = warm.screen;
        if let Some((_, fonts)) = self
            .ui_fonts
            .as_ref()
            .filter(|(height, _)| *height == warm.view.height)
        {
            screen.adopt(fonts, warm.view);
        }
        Some(screen)
    }
}

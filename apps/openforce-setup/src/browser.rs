// SPDX-License-Identifier: GPL-3.0-or-later
//! The setup window's two extra pages: **Mods** (the mod browser) and **Downloads** (the game
//! update and the owner's HD assets). Their logic is in `mods`, `modconv`, `modinfo`, `update` and
//! `hdassets`; this file holds the state and the panels, and runs the network, the unpacking and
//! the conversions on worker threads so the window keeps drawing.
//!
//! # The Mods page (lane mods19)
//!
//! One list, the load order (`mods.json`): every mod is one converted `.ofpak` in `mods/`
//! (`crate::modconv`), shown with a compatibility badge and the one-line reason (details on
//! expanding it), a switch, arrows and Remove. A switch or an arrow only edits the list - no
//! reconversion; a mod the compatibility check calls incompatible asks before it is switched on.
//! Under it, the Steam Workshop section lists the subscribed items; **Import** converts one into a
//! mod (progress, estimate and Stop in the strip at the top) and offers **Re-import** when Steam
//! changed the item since.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use sf_mod::compat::{Kind as ModKind, Verdict};

use crate::hdassets;
use crate::icons::{self, Icon};
use crate::included::{self, Included, State as IncludedState};
use crate::modconv::{self, Built, Source};
use crate::modinfo::{self, FileConflict, Info, Stale};
use crate::mods::{self, Library, ModRow};
use crate::platform::{self, PickKind};
use crate::queue::{ItemState, Queue};
use crate::repo::{self, Repo};
use crate::sources::{self, Asset};
use crate::update::{self, Check, Release, UreqHttp};
use crate::workshop::{self, Item, ItemKind, Scan};

/// The section the window opens at (`--mods`, `--downloads`): the window is one scrolling page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    /// The top: the two folders and the asset rows' start.
    #[default]
    Install,
    /// The Mods section.
    Mods,
    /// The Assets section (the sources and the downloads).
    Downloads,
}

/// What a download or a pick hands to the asset rows: where the file is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// A downloaded file (a `.7z`, `.zip` or `.ofpak`): the rows take it by what it holds.
    File(PathBuf),
}

/// The Update button's state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateState {
    /// Not asked yet (or nothing to say): the button shows the installed version.
    #[default]
    Idle,
    Checking,
    UpToDate {
        latest: String,
    },
    Available {
        tag: String,
    },
    Downloading {
        done: u64,
        total: u64,
    },
    /// Installed; the setup restarts into the new one.
    Updated {
        programs: Vec<String>,
    },
    Failed(String),
}

impl UpdateState {
    /// The text on the button.
    pub fn button(&self, installed: &str) -> String {
        match self {
            UpdateState::Idle | UpdateState::UpToDate { .. } => format!("Update   v{installed}"),
            UpdateState::Checking => "Checking...".to_string(),
            UpdateState::Available { tag } => format!("Update to {tag}"),
            UpdateState::Downloading { done, total } => {
                if *total > 0 {
                    format!(
                        "Updating... {:.0}%",
                        *done as f64 * 100.0 / (*total).max(1) as f64
                    )
                } else {
                    format!("Updating... {:.0} MiB", *done as f64 / 1_048_576.0)
                }
            }
            UpdateState::Updated { .. } => "Restarting...".to_string(),
            UpdateState::Failed(_) => "Update failed - retry".to_string(),
        }
    }

    /// The hover text.
    pub fn tip(&self, installed: &str) -> String {
        match self {
            UpdateState::Idle => format!(
                "Installed: v{installed}. Press to look for a newer OpenForce release on GitHub \
                 (the game, the editor and this installer are updated together)."
            ),
            UpdateState::Checking => "Asking GitHub for the newest release...".to_string(),
            UpdateState::UpToDate { latest } => {
                format!(
                    "Up to date (installed v{installed}, newest {latest}). Press to check again."
                )
            }
            UpdateState::Available { tag } => format!(
                "{tag} is available (installed v{installed}). Press to download it, check its \
                 checksum and replace the game, the editor and this installer; the setup then \
                 restarts. Your saves, settings and mods are kept."
            ),
            UpdateState::Downloading { .. } => "Downloading the release...".to_string(),
            UpdateState::Updated { programs } => format!("Replaced: {}", programs.join(", ")),
            UpdateState::Failed(e) => format!("Nothing was replaced: {e}"),
        }
    }

    /// Whether a click does anything now.
    pub fn clickable(&self) -> bool {
        !matches!(
            self,
            UpdateState::Checking | UpdateState::Downloading { .. } | UpdateState::Updated { .. }
        )
    }

    /// What a press asks for (`SETUP-01-18-4`: one press installs). With a release already
    /// offered the press downloads and installs it; in any other state the press asks the feed
    /// and takes what the answer finds, in the same press - the button never needs a second one.
    pub fn press(&self) -> UpdatePress {
        match self {
            UpdateState::Available { .. } => UpdatePress::Install,
            _ => UpdatePress::CheckThenInstall,
        }
    }

    /// The highlighted state: a newer release can be installed.
    pub fn available(&self) -> bool {
        matches!(self, UpdateState::Available { .. })
    }
}

/// What the Update button's press does (see [`UpdateState::press`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdatePress {
    /// A release is known: download, check and install it.
    Install,
    /// Ask the feed, and install the release the answer names.
    CheckThenInstall,
}

/// Whether a check's answer installs at once: the player's own press asked for the install, so a
/// newer release it names is taken in the same press; the start's own check only offers it.
pub fn a_press_installs(pressed: bool, answer: &Check) -> bool {
    pressed && matches!(answer, Check::Available(_))
}

enum Net {
    Checked(Result<Check, String>),
    Progress(u64, u64),
    Updated(Result<update::Replaced, String>),
    Titles(Result<BTreeMap<String, String>, String>),
}

/// A running mod conversion (an import).
struct Conv {
    rx: Receiver<ConvMsg>,
    cancel: Arc<AtomicBool>,
    label: String,
    started: Instant,
    fraction: f64,
    line: String,
    stopping: bool,
    /// The queue item being converted.
    item: u64,
}

enum ConvMsg {
    Progress(f64, String),
    Done(Result<Built, String>),
}

/// The pages' state.
#[derive(Default)]
pub struct Extras {
    library: Option<Library>,
    /// The mods that ship with the program, with what Add would do for each (modship27).
    included: Vec<(Included, IncludedState)>,
    /// The included mod whose Update the player pressed once: asked again before it replaces.
    confirm_update: Option<String>,
    loaded_for: String,
    problems: Vec<String>,
    conflicts: Vec<String>,
    file_conflicts: Vec<FileConflict>,
    show_conflicts: bool,
    import_pick: Option<Receiver<Option<PathBuf>>>,
    net: Option<Receiver<Net>>,
    available: Option<Release>,
    /// The Update button's state.
    pub update: UpdateState,
    /// The release feed this run's checks read (`--feed`, else OPENFORCE_UPDATE_FEED, else the
    /// GitHub latest release).
    feed: String,
    /// The folder the pending marker waits in when it is not the install (`--updates`): an
    /// install whose converted game folder is the older `<install>\gamedata` layout writes and
    /// reads the marker there (`SETUP-01-18-2`).
    updates: Option<PathBuf>,
    /// The Update button's press asked for an install: the answer to its check is taken at once.
    press_wants_install: bool,
    /// The first check of the newest release was made (or is not wanted: a capture, a test).
    update_checked: bool,
    /// The update replaced the programs: the setup restarts into the new one.
    restart: bool,
    /// One line for the mods section.
    pub mods_line: String,
    /// One line for the Textures row's Download / 7z (what was found or unpacked).
    pub textures_line: String,
    /// The Nexus page was opened at this time: a `.7z` newer than it in Downloads is the file.
    watch_since: Option<SystemTime>,
    last_watch: Option<Instant>,
    request: Option<Request>,
    /// The mods the installer works through (single imports join it).
    pub queue: Queue,
    /// What the Workshop scan found for the asset rows.
    found: sources::Found,
    /// A capture run pretends these Workshop items are present.
    found_override: sources::Found,
    /// The reload button asked for every title again.
    refetch_titles: bool,
    /// The Steam Workshop section.
    scan: Scan,
    titles: BTreeMap<String, String>,
    /// The ids this session has asked Steam about: an item is asked once, and the button is the
    /// refresh (an id Steam did not answer is not asked again by itself).
    titles_asked: BTreeSet<String>,
    scanned: bool,
    workshop_loaded_for: String,
    workshop_line: String,
    scan_rx: Option<Receiver<Scan>>,
    /// A row waits for Steam: its items are looked at again every few seconds.
    steam_wait: bool,
    steam_looked: Option<Instant>,
    steam_rx: Option<Receiver<SteamItems>>,
    steam_watch: crate::steampacks::Watch,
    /// The install's Steam app id (the Workshop folder is named after it).
    app_id: u32,
    /// What the page knows about each mod, by id (read on a worker).
    infos: BTreeMap<String, Info>,
    info_rx: Option<Receiver<BTreeMap<String, Info>>>,
    conv: Option<Conv>,
    /// Rows whose details are open.
    expanded: BTreeSet<String>,
    /// The mod the player asked to remove (asked again before it goes).
    confirm_remove: Option<String>,
    /// The row index the player asked to switch on although it is incompatible.
    confirm_enable: Option<usize>,
    /// The conversion settings now (the Install page's upscale and figure detail).
    settings: Option<modconv::Settings>,
    /// Working notes for a capture run: open every detail view.
    expand_all: bool,
    /// A capture run asked to scroll the page to its end.
    scroll_bottom: bool,
    /// The section the window opens at: scrolled to once.
    scroll_to: Option<Page>,
    /// A capture run asked to run the queue as soon as the page is up.
    script_run: bool,
    /// The mod browser's repository pages (MODREPO L4): the Mods section's tabs.
    pub repo: Repo,
}

/// The OpenForce packs' Workshop items by row.
type SteamItems = BTreeMap<Asset, Vec<crate::steampacks::Item>>;

/// How often a waiting row looks at Steam's record.
const STEAM_LOOK: Duration = Duration::from_secs(3);

impl Extras {
    /// A row waits for Steam to load its items (or none does any more).
    pub fn wait_for_steam(&mut self, wait: bool) {
        self.steam_wait = wait;
    }

    /// What was read of Steam's items may not hold any more (a pack from them was not placed): the
    /// rows wait again until the next look, which is due at once.
    pub fn steam_again(&mut self) {
        use crate::steampacks::State;
        let shown = self.found_override.steam.values_mut();
        for item in self.found.steam.values_mut().chain(shown).flatten() {
            if matches!(item.state, State::Ready { .. }) {
                item.state = State::Loading { seen: 0 };
            }
        }
        self.steam_looked = None;
    }

    /// Look at Steam's record again while a row waits. Only the packs' own items are read, on a
    /// worker: the whole Workshop is the reload button's.
    fn poll_steam(&mut self) {
        if let Some(rx) = &self.steam_rx {
            match rx.try_recv() {
                Ok(mut items) => {
                    self.steam_rx = None;
                    self.steam_watch.mark(&mut items, Instant::now());
                    self.found.steam = items;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.steam_rx = None,
            }
        }
        let due = self.steam_looked.is_none_or(|t| t.elapsed() >= STEAM_LOOK);
        if !self.steam_wait || !due || self.scan_rx.is_some() {
            return;
        }
        self.steam_looked = Some(Instant::now());
        let app = self.app_id.max(1);
        let (tx, rx) = channel();
        self.steam_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::steampacks::read_machine(app));
        });
    }

    /// The pages' state, the window opening at `page`. `check_update`: ask the release feed once
    /// (not in a capture or a test run). `feed`: the release feed (`--feed`, else the
    /// environment, else the GitHub latest release). `updates`: the folder the marker waits in
    /// when it is not the install folder.
    pub fn on(
        page: Page,
        check_update: bool,
        feed: Option<String>,
        updates: Option<PathBuf>,
        repo_options: repo::OpenOptions,
    ) -> Extras {
        let mut repo = Repo::new();
        repo.open(&repo_options);
        Extras {
            scroll_to: (page != Page::Install).then_some(page),
            update_checked: !check_update,
            feed: feed.unwrap_or_else(|| update::feed(None)),
            updates,
            repo,
            ..Extras::default()
        }
    }

    /// The folder the pending marker waits in for `install` (the install itself unless
    /// `--updates` names another one).
    fn updates_folder(&self, install: &Path) -> PathBuf {
        self.updates
            .clone()
            .unwrap_or_else(|| install.to_path_buf())
    }

    /// What the Workshop scan found for the asset rows (a capture's pretended items included).
    pub fn found(&self) -> sources::Found {
        let mut found = self.found.clone();
        let over = &self.found_override;
        found.textures_part1 = found.textures_part1.or_else(|| over.textures_part1.clone());
        found.textures_part2 = found.textures_part2.or_else(|| over.textures_part2.clone());
        found.models = found.models.or_else(|| over.models.clone());
        found.soundtrack = found.soundtrack.or_else(|| over.soundtrack.clone());
        found
            .steam
            .extend(over.steam.iter().map(|(a, i)| (*a, i.clone())));
        found
    }

    /// A test's Workshop items for a row.
    #[cfg(test)]
    pub fn pretend_steam(&mut self, asset: Asset, items: Vec<crate::steampacks::Item>) {
        self.found_override.steam.insert(asset, items);
    }

    /// The import queue runs, or a mod is converting.
    pub fn queue_busy(&self) -> bool {
        self.queue.running() || self.conv.is_some()
    }

    /// The window opened at this section: `true` once, for the section to scroll itself in view.
    pub fn take_scroll_to(&mut self, page: Page) -> bool {
        if self.scroll_to == Some(page) {
            self.scroll_to = None;
            true
        } else {
            false
        }
    }

    /// The installer restarts into the updated setup: once, then `false`.
    pub fn take_restart(&mut self) -> bool {
        std::mem::take(&mut self.restart)
    }

    /// A capture run asked to scroll to the page's end: once.
    pub fn take_scroll_bottom(&mut self) -> bool {
        std::mem::take(&mut self.scroll_bottom)
    }

    /// A request the Downloads page made, for the install page to take.
    pub fn take_request(&mut self) -> Option<Request> {
        self.request.take()
    }

    /// Whether a worker or a picker is waiting (the window keeps repainting).
    pub fn busy(&self) -> bool {
        self.net.is_some()
            || self.import_pick.is_some()
            || self.watch_since.is_some()
            || self.scan_rx.is_some()
            || self.steam_wait
            || self.info_rx.is_some()
            || self.conv.is_some()
            || self.queue.running()
            || self.repo.busy()
            || !self.update_checked
    }

    /// A mod is being converted.
    pub fn converting(&self) -> bool {
        self.conv.is_some()
    }

    /// A scripted step for the window (a capture run): `expand`, `conflicts`, `bottom`,
    /// `queue:PATH` (add to the queue), `import:PATH` (add and run), `run` (run the queue),
    /// `update:available` (show the Update button as if a release were found),
    /// `found:part1` / `found:part2` (pretend a Workshop texture part is subscribed).
    pub fn script(&mut self, text: &str) {
        match text.trim() {
            "expand" => self.expand_all = true,
            "conflicts" => self.show_conflicts = true,
            // A capture of the page's end: the footer lines and the Workshop section sit below
            // an open details view (the page scrolls to them).
            "bottom" => self.scroll_bottom = true,
            "run" => self.script_run = true,
            "update:available" => {
                self.update = UpdateState::Available {
                    tag: "v9.9.9".to_string(),
                };
                self.update_checked = true;
            }
            "found:part1" => {
                self.found_override.textures_part1 = Some(PathBuf::from("capture/2687895448"));
            }
            "found:part2" => {
                self.found_override.textures_part2 = Some(PathBuf::from("capture/2686959980"));
            }
            other => {
                if let Some(id) = other.strip_prefix("expand:") {
                    self.expanded.insert(id.trim().to_string());
                } else if let Some(path) = other.strip_prefix("import:") {
                    self.queue_path(PathBuf::from(path.trim()));
                    self.script_run = true;
                } else if let Some(path) = other.strip_prefix("queue:") {
                    self.queue_path(PathBuf::from(path.trim()));
                }
            }
        }
    }

    /// Put a mod (a folder, an archive, a package) at the end of the queue.
    pub fn queue_path(&mut self, path: PathBuf) {
        let hint = match modpack_origin_item(&path) {
            Some(item) => format!("workshop-{item}"),
            None => mods::sanitize_id(
                &path
                    .file_stem()
                    .or_else(|| path.file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
        };
        let label = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.queue_add(path, hint, label);
    }

    /// Put a mod at the end of the queue (it is imported when the queue runs).
    pub fn queue_add(&mut self, path: PathBuf, hint: String, label: String) {
        self.queue.push(path, hint, label.clone());
        self.mods_line = format!("{label} is in the import queue");
    }

    /// Run the queue (Import mods, or the end of an Install). `false`: nothing is waiting.
    pub fn run_queue(&mut self) -> bool {
        if self.conv.is_some() {
            return false;
        }
        let started = self.queue.run();
        self.mods_line = if started {
            format!("importing {} mod(s)...", self.queue.pending())
        } else {
            "the import queue is empty: add mods with Import or from the Workshop list".to_string()
        };
        started
    }

    /// Stop the queue: the converting item ends cleanly and no other starts.
    pub fn stop_queue(&mut self) {
        self.queue.stop();
        if let Some(conv) = &mut self.conv {
            conv.cancel.store(true, Ordering::Relaxed);
            conv.stopping = true;
        }
    }

    /// The Update button was pressed: look for a release, or install the one found. One press
    /// installs (`SETUP-01-18-4`): a press in any state but "a release is offered" asks the feed
    /// and takes the release its answer names, so the player never has to press twice.
    pub fn update_click(&mut self, root: &Path) {
        if self.net.is_some() {
            return;
        }
        // The press is this session's check: the start's own (gated) one must not follow it.
        self.update_checked = true;
        let offered = if self.update.press() == UpdatePress::Install {
            self.available.clone()
        } else {
            None
        };
        if let Some(release) = offered {
            self.install_update(release, root);
            return;
        }
        self.press_wants_install = true;
        self.check_updates(root);
    }

    /// The reload button: look through the Steam libraries and the mods folder again and ask
    /// Steam for the item titles again.
    pub fn refresh_all(&mut self, location: &str) {
        self.reload_library(location);
        self.refetch_titles = true;
        self.start_scan(location);
    }

    /// Whether the Workshop scan has reported once (the asset rows' Workshop items are known).
    pub fn workshop_ready(&self) -> bool {
        self.scanned
    }

    /// Start the Workshop scan once for this location (the asset rows need it).
    pub fn ensure_scan(&mut self, location: &str) {
        if self.workshop_loaded_for != location && self.scan_rx.is_none() {
            self.start_scan(location);
        }
    }

    /// The conversion settings the next import uses.
    pub fn use_settings(&mut self, settings: modconv::Settings) {
        self.settings = Some(settings);
    }

    fn settings(&self) -> modconv::Settings {
        self.settings.clone().unwrap_or_default()
    }

    /// Take what the pickers and workers reported; watch the Downloads folder.
    pub fn poll(&mut self, location: &str, app_id: Option<u32>) {
        let root = PathBuf::from(location.trim());
        self.app_id = app_id.unwrap_or(hdassets::DEFAULT_APP_ID);
        if let Some(rx) = &self.scan_rx {
            if let Ok(scan) = rx.try_recv() {
                self.scan_rx = None;
                self.workshop_scanned(&root, scan);
            }
        }
        self.poll_steam();
        if let Some(rx) = &self.info_rx {
            if let Ok(infos) = rx.try_recv() {
                self.info_rx = None;
                self.infos = infos;
            }
        }
        self.poll_conversion(location);
        // A title the cache held no answer for (the first scan happened while another request
        // was running) is asked now; `titles_asked` keeps this from repeating.
        self.fetch_missing_titles();
        if std::mem::take(&mut self.script_run) {
            self.run_queue();
        }
        self.drive_queue(&root);
        if !self.update_checked && self.net.is_none() {
            self.update_checked = true;
            // The start's own check is the install's, once per 12 h (`SETUP-01-18-2`): a game
            // start minutes ago already asked the feed, and the launcher's press is the way to
            // ask again.
            if sf_install::check_due(&root, sf_install::unix_now()) {
                self.check_updates(&root);
            }
        }
        if let Some(rx) = &self.import_pick {
            if let Ok(answer) = rx.try_recv() {
                self.import_pick = None;
                if let Some(path) = answer {
                    self.queue_path(path);
                }
            }
        }
        // The Nexus download: a new finished .7z in Downloads is the file.
        if let Some(since) = self.watch_since {
            let due = self
                .last_watch
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
            if due && self.net.is_none() {
                self.last_watch = Some(Instant::now());
                if let Some(file) = hdassets::downloads_dir()
                    .and_then(|dir| hdassets::newest_pack_since(&dir, since))
                {
                    self.watch_since = None;
                    self.textures_line = format!("found {}", file.display());
                    // The stage unpacks the .7z itself.
                    self.request = Some(Request::File(file));
                }
            }
        }
        let mut finished = false;
        let mut install = None;
        let mut messages = Vec::new();
        if let Some(rx) = &self.net {
            while let Ok(m) = rx.try_recv() {
                messages.push(m);
            }
        }
        for message in messages {
            match message {
                Net::Checked(answer) => {
                    finished = true;
                    let pressed = std::mem::take(&mut self.press_wants_install);
                    match answer {
                        Ok(Check::UpToDate { latest }) => {
                            self.update = UpdateState::UpToDate { latest };
                        }
                        Ok(Check::Available(release)) => {
                            self.update = UpdateState::Available {
                                tag: release.tag.clone(),
                            };
                            self.available = Some(release.clone());
                            let found = Check::Available(release.clone());
                            // A press asked for the install: the answer it found is taken now.
                            if a_press_installs(pressed, &found) {
                                install = Some(release);
                            }
                        }
                        Err(e) => {
                            // A machine without a network is not an error worth a red button at
                            // start: the button says so on hover and a press tries again.
                            self.update = UpdateState::Failed(format!("could not check: {e}"));
                        }
                    }
                }
                Net::Progress(done, total) => {
                    self.update = UpdateState::Downloading { done, total };
                }
                Net::Updated(Ok(done)) => {
                    self.update = UpdateState::Updated {
                        programs: done.programs,
                    };
                    self.available = None;
                    self.restart = true;
                    finished = true;
                }
                Net::Updated(Err(e)) => {
                    self.update = UpdateState::Failed(format!("update failed: {e}"));
                    finished = true;
                }
                Net::Titles(Ok(found)) => {
                    let n = found.len();
                    self.titles.extend(found);
                    let _ = workshop::save_titles(&root, &self.titles);
                    for item in &mut self.scan.items {
                        item.title = self.titles.get(&item.id).cloned();
                    }
                    self.workshop_line = format!("{n} title(s) from Steam");
                    finished = true;
                }
                Net::Titles(Err(e)) => {
                    self.workshop_line = format!("could not look up titles: {e}");
                    finished = true;
                }
            }
        }
        if finished {
            self.net = None;
        }
        // The press that found the release also installs it (set after the check's own channel
        // is closed, so the download's messages are not dropped with it).
        if let Some(release) = install {
            self.install_update(release, &root);
        }
    }

    /// Take the running conversion's messages; on its end, list the mod and reload.
    fn poll_conversion(&mut self, location: &str) {
        let root = PathBuf::from(location.trim());
        let mut done: Option<Result<Built, String>> = None;
        if let Some(conv) = &mut self.conv {
            while let Ok(message) = conv.rx.try_recv() {
                match message {
                    ConvMsg::Progress(f, line) => {
                        conv.fraction = f;
                        conv.line = line;
                    }
                    ConvMsg::Done(result) => done = Some(result),
                }
            }
        }
        let Some(result) = done else {
            return;
        };
        let (label, item) = self
            .conv
            .take()
            .map(|c| (c.label, Some(c.item)))
            .unwrap_or_default();
        if let Some(item) = item {
            let stopped = matches!(&result, Err(e) if e.contains("stopped"));
            self.queue.finish(
                item,
                match &result {
                    Ok(built) => Ok(format!("{} ({})", built.id, built.verdict.label())),
                    Err(e) => Err(e.clone()),
                },
                stopped,
            );
        }
        self.mods_line = match result {
            Ok(built) => {
                let reason = built
                    .reasons
                    .first()
                    .map(|r| format!(" - {r}"))
                    .unwrap_or_default();
                format!(
                    "imported \"{}\" ({}, {}){reason}; switched off - tick it in the list",
                    built.id,
                    built.kind.label(),
                    built.verdict.label()
                )
            }
            Err(e) if e.contains("stopped") => format!(
                "{label}: stopped; the converted part is kept and the next run continues with it"
            ),
            Err(e) => format!("{label}: not imported: {e}"),
        };
        self.workshop_line = self.mods_line.clone();
        self.reload_library(location);
        let _ = root;
    }

    /// Start the next queue item when none is converting.
    fn drive_queue(&mut self, root: &Path) {
        if self.conv.is_some() {
            return;
        }
        let Some(item) = self.queue.next() else {
            return;
        };
        if let Err(e) = self.start_import(
            root,
            item.path.clone(),
            item.hint.clone(),
            item.label.clone(),
            &item.label,
            item.id,
        ) {
            self.mods_line = format!("{}: not imported: {e}", item.label);
            self.queue.finish(item.id, Err(e), false);
        }
    }

    /// Convert the mod at `path` into a package on a worker (the queue's current item).
    fn start_import(
        &mut self,
        root: &Path,
        path: PathBuf,
        hint: String,
        label: String,
        title: &str,
        item: u64,
    ) -> Result<(), String> {
        if self.conv.is_some() {
            return Err("one conversion at a time".to_string());
        }
        let source = Source::of(&path).map_err(|e| e.to_string())?;
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.conv = Some(Conv {
            rx,
            cancel: Arc::clone(&cancel),
            label: label.clone(),
            started: Instant::now(),
            fraction: 0.0,
            line: "starting".to_string(),
            stopping: false,
            item,
        });
        self.mods_line = format!("importing {label}...");
        let settings = self.settings();
        let root = root.to_path_buf();
        let label2 = title.to_string();
        std::thread::spawn(move || {
            let sink: Mutex<Sender<ConvMsg>> = Mutex::new(tx.clone());
            let report: modconv::Report = Arc::new(move |f, line| {
                if let Ok(tx) = sink.lock() {
                    let _ = tx.send(ConvMsg::Progress(f, line.to_string()));
                }
            });
            let result =
                modconv::import(&root, &source, &hint, &label2, &settings, &cancel, &report)
                    .and_then(|built| {
                        mods::register(&root, &built.id, &built.path)?;
                        Ok(built)
                    })
                    .map_err(|e| e.to_string());
            let _ = tx.send(ConvMsg::Done(result));
        });
        Ok(())
    }

    fn check_updates(&mut self, root: &Path) {
        self.update = UpdateState::Checking;
        let (tx, rx) = channel();
        self.net = Some(rx);
        let feed = self.feed.clone();
        let root = root.to_path_buf();
        let updates = self.updates_folder(&root);
        std::thread::spawn(move || {
            // The check writes the marker, so the setup page's notice and the game's banner
            // see the same pending release this run found; the 12 h record goes into the install
            // and the marker into the game folder (SETUP-01-18-2).
            let result = update::check_pending(
                &UreqHttp,
                &feed,
                &updates,
                &root,
                env!("CARGO_PKG_VERSION"),
                sf_install::unix_now(),
            );
            let _ = tx.send(Net::Checked(result));
        });
    }

    fn install_update(&mut self, release: Release, root: &Path) {
        self.update = UpdateState::Downloading { done: 0, total: 0 };
        let (tx, rx) = channel();
        self.net = Some(rx);
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            // One updater at a time: the manual button takes the same lock the background apply
            // does, so a click during an apply replaces nothing.
            let result = match update::ApplyLock::take(&root) {
                Ok(Some(_lock)) => {
                    let work = root.join(".update");
                    let progress_tx = tx.clone();
                    let fetched = update::fetch(&UreqHttp, &release, &work, &move |d, t| {
                        let _ = progress_tx.send(Net::Progress(d, t));
                    })
                    .and_then(|zip| update::install(&zip, &root));
                    let _ = std::fs::remove_dir_all(&work);
                    if fetched.is_ok() {
                        sf_install::remove_pending(&root);
                    }
                    fetched
                }
                Ok(None) => Err("another updater is running; try again in a moment".to_string()),
                Err(e) => Err(e),
            };
            let _ = tx.send(Net::Updated(result));
        });
    }

    fn reload_library(&mut self, location: &str) {
        let root = PathBuf::from(location.trim());
        let library = Library::load(&root);
        self.problems = library.problems();
        self.conflicts.clear();
        self.file_conflicts.clear();
        // The details are read on a worker: a package is opened, a database may be parsed.
        let rows = library.rows.clone();
        self.library = Some(library);
        self.included = included::embedded()
            .into_iter()
            .map(|item| {
                let state = included::state(&root, &item);
                (item, state)
            })
            .collect();
        self.loaded_for = location.to_string();
        let (tx, rx) = channel();
        self.info_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(modinfo::read_all(&root, &rows));
        });
    }

    /// Look through the Steam libraries on a worker (an item's pak directory is read, and a
    /// Workshop pak is gigabytes).
    fn start_scan(&mut self, location: &str) {
        if self.scan_rx.is_some() {
            return;
        }
        self.workshop_loaded_for = location.to_string();
        self.workshop_line = "looking through the Steam libraries...".to_string();
        let app = self.app_id.max(1);
        let (tx, rx) = channel();
        self.scan_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(workshop::scan_machine(app));
        });
    }

    fn workshop_scanned(&mut self, root: &Path, mut scan: Scan) {
        self.titles = workshop::load_titles(root);
        for item in &mut scan.items {
            item.title = self.titles.get(&item.id).cloned();
        }
        self.scanned = true;
        if self.workshop_line.starts_with("looking") {
            self.workshop_line = if scan.items.is_empty() {
                "no subscribed Workshop items found".to_string()
            } else {
                format!("{} subscribed item(s)", scan.items.len())
            };
        }
        self.steam_watch.mark(&mut scan.packs, Instant::now());
        self.scan = scan;
        self.found = self.found_from_scan();
        // The reload button asks Steam for every title again; otherwise a title the cache does
        // not hold is looked up at once: the page shows the item's name, not its numeric id.
        if std::mem::take(&mut self.refetch_titles) && !self.scan.items.is_empty() {
            let ids: Vec<String> = self.scan.items.iter().map(|i| i.id.clone()).collect();
            self.fetch_titles(ids);
        }
        self.fetch_missing_titles();
    }

    /// The items the asset rows use: the two HD texture parts by id, the first model pack, the
    /// soundtrack by id. An empty item or one that cannot be read does not count.
    fn found_from_scan(&self) -> sources::Found {
        let usable = |i: &&Item| i.problem.is_none() && !i.is_empty();
        let by_id = |id: &str| {
            self.scan
                .items
                .iter()
                .filter(usable)
                .find(|i| i.id == id)
                .map(|i| i.dir.clone())
        };
        sources::Found {
            // The packs are read from the rows' files, not from the Workshop.
            textures_part1: by_id(sources::TEXTURES_PART1),
            textures_part2: by_id(sources::TEXTURES_PART2),
            models: self
                .scan
                .items
                .iter()
                .filter(usable)
                .find(|i| i.kind == ItemKind::Models)
                .map(|i| i.dir.clone()),
            soundtrack: by_id(hdassets::WORKSHOP_ITEM)
                .or_else(|| hdassets::find_soundtrack(Some(self.app_id))),
            steam: self.scan.packs.clone(),
            ..sources::Found::default()
        }
    }

    /// Ask Steam for the titles the cache does not hold, once per item and session (`titles_asked`).
    /// The release ships no title list: the Workshop holds none in any local file, so this one
    /// public API call (`GetPublishedFileDetails`, the ids only) is what names the items.
    fn fetch_missing_titles(&mut self) {
        if self.net.is_some() {
            return;
        }
        let ids = workshop::missing_titles(&self.scan.items, &self.titles, &self.titles_asked);
        if ids.is_empty() {
            return;
        }
        self.titles_asked.extend(ids.iter().cloned());
        self.fetch_titles(ids);
    }

    fn fetch_titles(&mut self, ids: Vec<String>) {
        if ids.is_empty() || self.net.is_some() {
            return;
        }
        let app = self.app_id.max(1);
        self.titles_asked.extend(ids.iter().cloned());
        self.workshop_line = if ids.len() == 1 {
            "looking up 1 title on Steam...".to_string()
        } else {
            format!("looking up {} titles on Steam...", ids.len())
        };
        let (tx, rx) = channel();
        self.net = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(Net::Titles(workshop::fetch_titles(&ids, app)));
        });
    }

    // ---- drawing -------------------------------------------------------------------------

    /// The strip with the running conversion: the mod, bar, estimate. Nothing when none runs.
    pub fn conversion_strip(&self, ui: &mut egui::Ui) {
        let Some(conv) = &self.conv else {
            return;
        };
        let elapsed = conv.started.elapsed().as_secs_f64();
        let left = (conv.fraction > 0.02).then(|| elapsed / conv.fraction - elapsed);
        let text = match left {
            Some(s) => format!(
                "{:.0} %  -  about {} left",
                conv.fraction * 100.0,
                crate::timing::words(s)
            ),
            None => format!("{:.0} %", conv.fraction * 100.0),
        };
        ui.label(egui::RichText::new(format!("Converting {}", conv.label)).strong());
        ui.add(
            egui::ProgressBar::new(conv.fraction as f32)
                .desired_height(18.0)
                .text(text),
        );
        ui.label(egui::RichText::new(&conv.line).small().weak());
    }

    /// The import queue, item by item with its state (nothing when empty).
    fn queue_ui(&mut self, ui: &mut egui::Ui) {
        if self.queue.is_empty() {
            return;
        }
        let mut remove: Option<u64> = None;
        let mut clear = false;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Import queue").strong());
                ui.label(egui::RichText::new(self.queue.summary()).small().weak());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("Clear finished")
                        .on_hover_text("Takes the finished and failed items off the list")
                        .clicked()
                    {
                        clear = true;
                    }
                });
            });
            for (at, item) in self.queue.items().iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("{}.", at + 1)).weak());
                    ui.allocate_ui_with_layout(
                        egui::vec2(170.0, 18.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add(
                                egui::Label::new(egui::RichText::new(&item.label).strong())
                                    .truncate(),
                            );
                        },
                    );
                    let (color, extra) = match &item.state {
                        ItemState::Waiting => (ui.visuals().weak_text_color(), String::new()),
                        ItemState::Running => {
                            (egui::Color32::from_rgb(110, 170, 235), String::new())
                        }
                        ItemState::Done(text) => {
                            (egui::Color32::from_rgb(110, 190, 120), format!(" - {text}"))
                        }
                        ItemState::Failed(text) => {
                            (ui.visuals().error_fg_color, format!(" - {text}"))
                        }
                        ItemState::Stopped => (ui.visuals().warn_fg_color, String::new()),
                    };
                    ui.label(
                        egui::RichText::new(format!("{}{extra}", item.state.word()))
                            .small()
                            .color(color),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let running = item.state == ItemState::Running;
                        if ui
                            .add_enabled(!running, egui::Button::new("x").small())
                            .on_hover_text("Take it out of the queue")
                            .on_disabled_hover_text("It is being converted: press Stop first")
                            .clicked()
                        {
                            remove = Some(item.id);
                        }
                    });
                });
            }
        });
        if let Some(id) = remove {
            self.queue.remove(id);
        }
        if clear {
            self.queue.clear_ended();
        }
    }

    /// The Mods section: the button bar, the queue, the load order, the Workshop list.
    pub fn mods_ui(&mut self, ui: &mut egui::Ui, location: &str) {
        if self.library.is_none() || self.loaded_for != location {
            self.reload_library(location);
        }
        let root = PathBuf::from(location.trim());
        // The repository pages' tab row (MODREPO L4): Installed is today's list below.
        self.repo.ensure_loaded(location);
        self.repo.tabs_ui(ui);
        let _ = self.repo.body_ui(ui, location);
        if self.repo.tab != repo::Tab::Installed {
            return;
        }
        let busy = self.queue.running();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(self.import_pick.is_none(), egui::Button::new("Import"))
                .on_hover_text(
                    "Add a mod to the import queue: a Workshop item folder, a Nexus .zip or .7z, \
                     an .ofpak, a .pak or a mod folder. \"Import mods\" (below) converts the \
                     queue into packages in the mods folder; the game's own files are not changed.",
                )
                .clicked()
            {
                self.import_pick = Some(platform::pick(
                    PickKind::FolderOrFile,
                    "A mod: a Workshop item folder, a Nexus .zip/.7z, an .ofpak, a .pak or a folder",
                    None,
                ));
            }
            if ui.button("Enable all").on_hover_text("Switches on every mod the check does not call incompatible").clicked() {
                if let Some(lib) = &mut self.library {
                    let infos = &self.infos;
                    let n = mods::set_all(lib, true, &|r| {
                        infos
                            .get(&r.id)
                            .is_none_or(|i| i.verdict != Verdict::Incompatible && i.kind != ModKind::Overhaul)
                    });
                    self.mods_line = match lib.save() {
                        Ok(()) => format!("{n} mod(s) switched on (incompatible ones and overhauls are left off)"),
                        Err(e) => e,
                    };
                    self.problems = lib.problems();
                }
            }
            if ui.button("Disable all").clicked() {
                if let Some(lib) = &mut self.library {
                    let n = mods::set_all(lib, false, &|_| true);
                    self.mods_line = match lib.save() {
                        Ok(()) => format!("{n} mod(s) switched off"),
                        Err(e) => e,
                    };
                    self.problems = lib.problems();
                }
            }
            if ui
                .selectable_label(self.show_conflicts, "Show conflicts")
                .clicked()
            {
                self.show_conflicts = !self.show_conflicts;
            }
            let reload_idle = self.scan_rx.is_none() && self.net.is_none();
            if icons::button(
                ui,
                Icon::Reload,
                reload_idle,
                "Reload: look through the Steam Workshop and the mods folder again, and ask \
                 Steam for the item titles again",
            )
            .clicked()
            {
                self.refresh_all(location);
            }
        });
        if !self.mods_line.is_empty() {
            ui.label(egui::RichText::new(&self.mods_line).small());
        }
        if self.show_conflicts {
            self.compute_conflicts(&root);
        }
        ui.add_space(2.0);
        self.included_ui(ui, location);
        self.queue_ui(ui);
        let mut action: Option<(usize, RowAction)> = None;
        let rows: Vec<ModRow> = self
            .library
            .as_ref()
            .map(|l| l.rows.clone())
            .unwrap_or_default();
        // The window is one scrolling page: the list has no height cap of its own, so an open
        // details view (a long description, the compatibility reasons, the file) is never cut
        // off, and the Workshop list under it is reachable.
        if rows.is_empty() {
            ui.label(
                egui::RichText::new(
                    "No mods yet. Import one (or a Workshop item below): it joins the queue, and \
                     Install / Apply changes converts it into its own package in the mods folder, \
                     listed switched off.",
                )
                .small()
                .weak(),
            );
        }
        for (i, row) in rows.iter().enumerate() {
            self.mod_row(ui, &root, i, row, rows.len(), &mut action);
        }
        if let Some((i, a)) = action.take() {
            self.apply_row_action(&root, location, i, a);
        }
        ui.label(egui::RichText::new("Later mods override earlier ones; a mod's files are used instead of the game's for the paths it contains.").small().weak());
        if self.problems.is_empty() {
            ui.label(egui::RichText::new("No dependency or order problems.").small());
        }
        for problem in &self.problems {
            ui.label(
                egui::RichText::new(problem)
                    .small()
                    .color(ui.visuals().warn_fg_color),
            );
        }
        if self.show_conflicts {
            self.conflict_view(ui);
        }
        self.workshop_ui(ui, location, busy);
    }

    /// The "Included with OpenForce" group: the mods that come with the program, switched off
    /// until the player adds and ticks them. Add copies one into the mods folder; a newer
    /// included version offers Update (asked once more first).
    fn included_ui(&mut self, ui: &mut egui::Ui, location: &str) {
        if self.included.is_empty() {
            return;
        }
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Included with OpenForce").strong());
        ui.label(
            egui::RichText::new(
                "This comes with the program: an install adds it to your mods folder, switched on \
                 with every option off, so nothing changes until you switch a part on in the \
                 game's Options > Mods. Add puts it back if you removed it; Update replaces the \
                 file with a newer one.",
            )
            .small()
            .weak(),
        );
        let mut pressed: Option<(Included, bool)> = None;
        let items = self.included.clone();
        for (item, state) in &items {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 150.0).max(240.0));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(&item.name).strong());
                        ui.label(egui::RichText::new(&item.version).weak());
                    });
                    ui.label(egui::RichText::new(&item.description).small());
                });
                match state {
                    IncludedState::NotAdded => {
                        if ui
                            .button("Add")
                            .on_hover_text(
                                "Write it into your mods folder, switched on (every option off)",
                            )
                            .clicked()
                        {
                            pressed = Some((item.clone(), true));
                        }
                    }
                    IncludedState::Added { .. } => {
                        ui.label(egui::RichText::new("Added").weak());
                    }
                    IncludedState::Newer { installed } => {
                        if self.confirm_update.as_deref() == Some(item.id.as_str()) {
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Replace your copy ({installed}) with {}? Its place and \
                                         switch stay.",
                                        item.version
                                    ))
                                    .small(),
                                );
                                ui.horizontal(|ui| {
                                    if ui.button("Update").clicked() {
                                        pressed = Some((item.clone(), true));
                                    }
                                    if ui.button("Cancel").clicked() {
                                        self.confirm_update = None;
                                    }
                                });
                            });
                        } else if ui
                            .button("Update")
                            .on_hover_text(
                                "A newer version is included than the one in your mods folder",
                            )
                            .clicked()
                        {
                            self.confirm_update = Some(item.id.clone());
                        }
                    }
                }
            });
        }
        if let Some((item, _)) = pressed {
            let root = PathBuf::from(location.trim());
            self.confirm_update = None;
            self.mods_line = match included::add(&root, &item) {
                Ok(said) => said,
                Err(e) => format!("could not add \"{}\": {e}", item.id),
            };
            self.reload_library(location);
        }
    }

    fn compute_conflicts(&mut self, root: &Path) {
        if !self.file_conflicts.is_empty() || !self.conflicts.is_empty() {
            return;
        }
        let Some(lib) = &self.library else {
            return;
        };
        let enabled: Vec<(String, &[String])> = lib
            .rows
            .iter()
            .filter(|r| r.enabled)
            .filter_map(|r| {
                self.infos
                    .get(&r.id)
                    .map(|i| (r.id.clone(), i.files.as_slice()))
            })
            .collect();
        self.file_conflicts = modinfo::file_conflicts(&enabled);
        // The database the install reads: its own `data/`, or the original's when the install
        // leaves that folder out (SETUP-01-1).
        let base = sf_install::game_files(root).data().join("GameData.cff");
        self.conflicts = lib.conflicts(&base);
    }

    fn conflict_view(&self, ui: &mut egui::Ui) {
        ui.add_space(2.0);
        if self.file_conflicts.is_empty() && self.conflicts.is_empty() {
            ui.label("No file and no database row is in two switched-on mods.");
            return;
        }
        if !self.file_conflicts.is_empty() {
            ui.label(
                egui::RichText::new(format!(
                    "{} file(s) are in more than one switched-on mod (the last in the list wins)",
                    self.file_conflicts.len()
                ))
                .strong(),
            );
            egui::ScrollArea::vertical()
                .id_salt("fileconflicts")
                .max_height(110.0)
                .show(ui, |ui| {
                    for c in self.file_conflicts.iter().take(200) {
                        ui.label(
                            egui::RichText::new(format!(
                                "{} - wins: {} (also: {})",
                                c.path,
                                c.winner(),
                                c.mods
                                    .iter()
                                    .take(c.mods.len().saturating_sub(1))
                                    .cloned()
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ))
                            .small(),
                        );
                    }
                });
            if self.file_conflicts.len() > 200 {
                ui.label(format!("... and {} more", self.file_conflicts.len() - 200));
            }
        }
        if !self.conflicts.is_empty() {
            ui.label(egui::RichText::new("Database rows two mods write").strong());
            for line in self.conflicts.iter().take(20) {
                ui.label(egui::RichText::new(line).small());
            }
        }
    }

    /// One row of the load order.
    fn mod_row(
        &mut self,
        ui: &mut egui::Ui,
        root: &Path,
        i: usize,
        row: &ModRow,
        count: usize,
        action: &mut Option<(usize, RowAction)>,
    ) {
        let info = self.infos.get(&row.id).cloned();
        let open = self.expand_all || self.expanded.contains(&row.id);
        ui.horizontal(|ui| {
            let mut on = row.enabled;
            if ui.checkbox(&mut on, "").changed() {
                *action = Some((i, RowAction::Enable(on)));
            }
            ui.vertical(|ui| {
                // The arrows and Details sit at the right: the text wraps before them.
                ui.set_max_width((ui.available_width() - 250.0).max(200.0));
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(format!("{}.", i + 1)).weak());
                    let title = info
                        .as_ref()
                        .and_then(|i| i.workshop_item.as_ref())
                        .and_then(|w| self.titles.get(w).cloned())
                        .or_else(|| info.as_ref().map(|i| i.title.clone()))
                        .unwrap_or_else(|| row.name.clone());
                    let label = if row.version.is_empty() || row.version == "0" {
                        title
                    } else {
                        format!("{title} {}", row.version)
                    };
                    ui.label(egui::RichText::new(label).strong());
                    if row.legacy {
                        ui.label(
                            egui::RichText::new("not converted")
                                .small()
                                .color(egui::Color32::from_rgb(214, 160, 60)),
                        );
                    }
                    if let Some(info) = &info {
                        ui.label(egui::RichText::new(info.kind.label()).weak());
                        badge(ui, info);
                    }
                    if row.auto && row.enabled {
                        ui.label(egui::RichText::new("loads automatically").weak());
                    } else if !row.listed {
                        ui.label(egui::RichText::new("not on the list").weak());
                    }
                    for shadowed in &row.shadowed {
                        ui.label(
                            egui::RichText::new(format!("{shadowed} is not used"))
                                .small()
                                .weak(),
                        );
                    }
                    if let Some(problem) = &row.problem {
                        ui.label(egui::RichText::new(problem).color(ui.visuals().warn_fg_color));
                    }
                });
                if let Some(info) = &info {
                    let line = reason_line(info);
                    ui.label(egui::RichText::new(line).small().weak());
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(
                    ui,
                    Icon::Trash,
                    true,
                    "Delete this mod (its package or folder inside the mods folder)",
                )
                .clicked()
                {
                    *action = Some((i, RowAction::Remove));
                }
                if row.legacy
                    && ui
                        .button("Convert")
                        .on_hover_text(
                            "Import this folder into a package (HD textures, faster loading); \
                             the folder itself is left as it is",
                        )
                        .clicked()
                {
                    *action = Some((i, RowAction::Convert));
                }
                if ui
                    .add_enabled(i + 1 < count, egui::Button::new("v"))
                    .on_hover_text("Load later (overrides more)")
                    .clicked()
                {
                    *action = Some((i, RowAction::Down));
                }
                if ui
                    .add_enabled(i > 0, egui::Button::new("^"))
                    .on_hover_text("Load earlier")
                    .clicked()
                {
                    *action = Some((i, RowAction::Up));
                }
                let toggle = if open { "Hide" } else { "Details" };
                if ui.button(toggle).clicked() {
                    *action = Some((i, RowAction::Details));
                }
            });
        });
        if self.confirm_enable == Some(i) {
            let reason = info
                .as_ref()
                .map(reason_line)
                .unwrap_or_else(|| "this mod is flagged incompatible".to_string());
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    egui::Color32::from_rgb(214, 90, 90),
                    format!("Incompatible: {reason}. Switch it on anyway?"),
                );
                if ui.button("Switch on anyway").clicked() {
                    *action = Some((i, RowAction::EnableAnyway));
                }
                if ui.button("Cancel").clicked() {
                    *action = Some((i, RowAction::CancelEnable));
                }
            });
        }
        if self.confirm_remove.as_deref() == Some(row.id.as_str()) {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    egui::Color32::from_rgb(214, 90, 90),
                    mods::remove_description(root, row),
                );
                if ui.button("Delete").clicked() {
                    *action = Some((i, RowAction::Remove));
                }
                if ui.button("Keep it").clicked() {
                    *action = Some((i, RowAction::KeepIt));
                }
            });
        }
        if open {
            if let Some(info) = &info {
                self.details(ui, i, row, info, action);
            }
        }
        ui.separator();
    }

    /// The expanded view of a mod.
    fn details(
        &self,
        ui: &mut egui::Ui,
        i: usize,
        _row: &ModRow,
        info: &Info,
        action: &mut Option<(usize, RowAction)>,
    ) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let line = |ui: &mut egui::Ui, key: &str, value: String| {
                if !value.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(format!("{key}:")).weak());
                        ui.label(value);
                    });
                }
            };
            line(ui, "Title", info.title.clone());
            line(ui, "Author", info.author.clone());
            line(ui, "Version", info.version.clone());
            line(ui, "Id", info.id.clone());
            line(ui, "Kind", info.kind.label().to_string());
            line(ui, "Description", info.description.clone());
            line(
                ui,
                "Size",
                format!("{} ({} files)", size_text(info.size), info.files.len()),
            );
            line(ui, "File", info.path.display().to_string());
            if let Some(item) = &info.workshop_item {
                line(ui, "Steam Workshop item", item.clone());
            }
            if let Some(source) = &info.source {
                line(ui, "Imported from", source.clone());
            }
            ui.label(
                egui::RichText::new(format!("Compatibility: {}", info.verdict.label())).strong(),
            );
            for reason in &info.reasons {
                ui.label(egui::RichText::new(format!("- {reason}")).small());
            }
            if info.kind == ModKind::Overhaul || info.kind == ModKind::Campaign {
                ui.label(
                    egui::RichText::new(
                        "An overhaul or a custom campaign is meant to be played on its own: it is \
                         imported as a normal package for now, and the game mounts it only for \
                         that variant once the campaign loader lands.",
                    )
                    .small()
                    .weak(),
                );
            }
            ui.horizontal(|ui| {
                if ui.button("Open folder").clicked() {
                    *action = Some((i, RowAction::OpenFolder));
                }
            });
        });
    }

    fn apply_row_action(&mut self, root: &Path, location: &str, index: usize, action: RowAction) {
        // Convert is the existing import of that folder: the queue converts it into a package of
        // the same id (MOD-02-51), which then beats the legacy folder. Handled before the
        // library borrow, because queueing touches the browser too.
        if let RowAction::Convert = action {
            if let Some(row) = self
                .library
                .as_ref()
                .and_then(|l| l.rows.get(index))
                .cloned()
            {
                let path = if Path::new(&row.path).is_absolute() {
                    PathBuf::from(&row.path)
                } else {
                    root.join(&row.path)
                };
                // The folder's own name is the hint: it carries the version, so the package
                // gets the same id and version as the legacy folder (MOD-02-51).
                let hint = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| row.id.clone());
                self.queue_add(path, hint.clone(), hint);
            }
            return;
        }
        let Some(lib) = &mut self.library else {
            return;
        };
        let Some(row) = lib.rows.get(index).cloned() else {
            return;
        };
        let mut save = false;
        match action {
            RowAction::Enable(on) => {
                let incompatible = on
                    && self
                        .infos
                        .get(&row.id)
                        .is_some_and(|i| i.verdict == Verdict::Incompatible);
                if incompatible {
                    self.confirm_enable = Some(index);
                } else {
                    lib.set_enabled(index, on);
                    save = true;
                }
            }
            RowAction::EnableAnyway => {
                self.confirm_enable = None;
                lib.set_enabled(index, true);
                save = true;
            }
            RowAction::CancelEnable => self.confirm_enable = None,
            RowAction::Up => save = lib.move_up(index),
            RowAction::Down => save = lib.move_down(index),
            RowAction::Details => {
                self.expand_all = false;
                if !self.expanded.remove(&row.id) {
                    self.expanded.insert(row.id.clone());
                }
            }
            RowAction::OpenFolder => {
                let path = self
                    .infos
                    .get(&row.id)
                    .map(|i| i.path.clone())
                    .unwrap_or_else(|| root.join(mods::MODS_DIR));
                modinfo::open_folder(path.parent().filter(|_| path.is_file()).unwrap_or(&path));
            }
            RowAction::Remove => {
                if self.confirm_remove.as_deref() == Some(row.id.as_str()) {
                    self.confirm_remove = None;
                    self.mods_line = match mods::remove(root, &row) {
                        Ok(said) => said,
                        Err(e) => e.to_string(),
                    };
                    self.reload_library(location);
                    return;
                }
                self.confirm_remove = Some(row.id.clone());
            }
            RowAction::KeepIt => self.confirm_remove = None,
            RowAction::Convert => {}
        }
        if save {
            self.mods_line = match lib.save() {
                Ok(()) => "saved to mods.json".to_string(),
                Err(e) => e,
            };
            self.problems = lib.problems();
            self.conflicts.clear();
            self.file_conflicts.clear();
        }
    }

    /// The Steam Workshop section of the Mods page.
    fn workshop_ui(&mut self, ui: &mut egui::Ui, location: &str, busy: bool) {
        if self.workshop_loaded_for != location && self.scan_rx.is_none() {
            self.start_scan(location);
        }
        ui.add_space(6.0);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Steam Workshop").strong());
            ui.label(egui::RichText::new(&self.workshop_line).small());
        });
        if self.scanned && self.scan.items.is_empty() {
            ui.label(
                "No subscribed Workshop items: subscribe in Steam (SpellForce Platinum Edition's \
                 Workshop), then press the reload button above.",
            );
        }
        let settings = self.settings();
        let mut import: Option<(PathBuf, String, String)> = None;
        // No scroll box of its own: the page above is one scroll area, and a second one here
        // would trap the wheel. The item list is short (the player's subscriptions).
        ui.scope(|ui| {
                for item in &self.scan.items {
                    let mine = self.infos.values().find(|i| {
                        i.workshop_item.as_deref() == Some(item.id.as_str())
                            || i.id == format!("workshop-{}", item.id)
                    });
                    let now = modconv::stamp_of(item.pak.as_deref().unwrap_or(&item.dir));
                    let stale = mine.map(|m| modinfo::stale(m, Some(&now), &settings.key()));
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(egui::RichText::new(item.name()).strong());
                            ui.label(
                                egui::RichText::new(item_line(item)).small().weak(),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let usable = !item.is_empty()
                                && item.problem.is_none()
                                && item.kind != ItemKind::Unknown;
                            let hint_id = format!("workshop-{}", item.id);
                            let queued = self.queue.items().iter().find(|q| {
                                q.hint == hint_id
                                    && matches!(
                                        q.state,
                                        ItemState::Waiting
                                            | ItemState::Running
                                            | ItemState::Stopped
                                    )
                            });
                            let (label, hint) = match (queued, stale) {
                                (Some(q), _) if q.state == ItemState::Running => {
                                    ("Converting", "It is being converted now")
                                }
                                (Some(_), _) => (
                                    "Queued",
                                    "It is in the import queue: \"Import mods\" converts it",
                                ),
                                (None, None) => ("Import", "Add it to the import queue"),
                                (None, Some(Stale::Current)) => {
                                    ("Re-import", "Add it to the queue to convert it again")
                                }
                                (None, Some(Stale::SourceChanged)) => (
                                    "Update",
                                    "Steam changed this item since it was imported: queue it to convert it again",
                                ),
                                (None, Some(Stale::SettingsChanged)) => (
                                    "Reconvert",
                                    "It was converted with other upscale or detail settings than the Assets rows have now",
                                ),
                            };
                            let _ = busy;
                            if ui
                                .add_enabled(usable && queued.is_none(), egui::Button::new(label))
                                .on_hover_text(hint)
                                .clicked()
                            {
                                import = Some((
                                    item.dir.clone(),
                                    format!("workshop-{}", item.id),
                                    item.name(),
                                ));
                            }
                            match (mine, stale) {
                                (Some(m), Some(Stale::Current)) => {
                                    ui.label(
                                        egui::RichText::new(format!("in the list as \"{}\"", m.id))
                                            .small(),
                                    );
                                }
                                (Some(_), Some(Stale::SourceChanged)) => {
                                    ui.colored_label(
                                        egui::Color32::from_rgb(214, 160, 60),
                                        "changed on Steam",
                                    );
                                }
                                (Some(_), Some(Stale::SettingsChanged)) => {
                                    ui.colored_label(
                                        egui::Color32::from_rgb(214, 160, 60),
                                        "other settings",
                                    );
                                }
                                _ => {}
                            }
                        });
                    });
                }
            });
        if let Some((dir, hint, label)) = import {
            self.queue_add(dir, hint, label);
        }
        for note in &self.scan.notes {
            ui.label(
                egui::RichText::new(note)
                    .small()
                    .color(ui.visuals().warn_fg_color),
            );
        }
        ui.label(
            egui::RichText::new(
                "Import converts an item into its own package in the mods folder with the same \
                 conversion as the game (HD textures and models, Opus audio); the Steam files are \
                 only read and the game's own files are not changed.",
            )
            .small()
            .weak(),
        );
    }
}

/// The Workshop item id of a path inside a Workshop content folder.
fn modpack_origin_item(path: &Path) -> Option<String> {
    match crate::modpack::origin_of(path) {
        crate::modpack::Origin::Workshop { item, .. } => Some(item),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum RowAction {
    Enable(bool),
    EnableAnyway,
    CancelEnable,
    Up,
    Down,
    Details,
    OpenFolder,
    Remove,
    KeepIt,
    /// Convert a legacy folder into a package (the existing import).
    Convert,
}

fn verdict_color(verdict: Verdict) -> egui::Color32 {
    match verdict {
        Verdict::Compatible => egui::Color32::from_rgb(70, 150, 90),
        Verdict::NotNeeded => egui::Color32::from_rgb(70, 120, 190),
        Verdict::Partly => egui::Color32::from_rgb(200, 140, 40),
        Verdict::Incompatible => egui::Color32::from_rgb(190, 70, 70),
    }
}

/// The verdict as a coloured badge; the full reasons on hover.
fn badge(ui: &mut egui::Ui, info: &Info) {
    let text = egui::RichText::new(format!(" {} ", info.verdict.label()))
        .small()
        .strong()
        .color(egui::Color32::WHITE)
        .background_color(verdict_color(info.verdict));
    let response = ui.label(text);
    if !info.reasons.is_empty() {
        response.on_hover_text(info.reasons.join("\n"));
    }
}

/// The one line under a mod's name: the main reason.
fn reason_line(info: &Info) -> String {
    let main = match info.verdict {
        Verdict::Compatible => None,
        Verdict::NotNeeded => info.reasons.iter().find(|r| r.starts_with("adds ")),
        Verdict::Partly | Verdict::Incompatible => info.reasons.first(),
    };
    let text = main
        .or(info.reasons.first())
        .cloned()
        .unwrap_or_else(|| format!("a {} OpenForce can load", info.kind.label()));
    let mut text: String = text.chars().take(230).collect();
    if let Some(problem) = &info.problem {
        text = problem.clone();
    }
    text
}

/// What an item holds, in one line.
fn item_line(item: &Item) -> String {
    if let Some(problem) = &item.problem {
        return format!("{} - {problem}", item.id);
    }
    if item.is_empty() {
        return format!("{} - empty - nothing to install", item.id);
    }
    format!(
        "{} - {} - {} - {}",
        item.id,
        item.kind.label(),
        size_text(item.size),
        item.parts.describe()
    )
}

impl Extras {
    /// A Download choice: open the asset's pack page in the browser and watch the Downloads
    /// folder for the new file (a free account downloads in the browser; the file is picked up
    /// from there and recognised by what it holds). `host` is ModDB or Nexus; Steam hands the row
    /// to its Workshop source instead (owner 2026-12-05).
    pub fn open_pack_page(&mut self, asset: Asset, host: hdassets::PackHost) {
        let Some(url) = host.url(asset) else {
            return;
        };
        if host.watches_downloads() {
            self.watch_since = Some(SystemTime::now());
            self.textures_line = format!(
                "download the {} pack from {} in your browser; it is picked up from Downloads \
                 and read by its contents",
                asset.label(),
                host.label()
            );
        }
        hdassets::open_url(url);
    }

    /// The Downloads folder is being watched for the file.
    pub fn watching(&self) -> bool {
        self.watch_since.is_some()
    }

    /// Stop watching the Downloads folder (a file was picked instead).
    pub fn stop_watching(&mut self) {
        self.watch_since = None;
    }

    /// Open the Steam page of an item in the Steam client (the Subscribe button is there).
    pub fn open_steam_item(&self, id: &str) {
        if !id.is_empty() {
            hdassets::open_url(&format!("steam://url/CommunityFilePage/{id}"));
        }
    }
}

/// A size in the unit that reads best.
fn size_text(bytes: u64) -> String {
    const MIB: f64 = 1_048_576.0;
    let mib = bytes as f64 / MIB;
    if mib >= 1024.0 {
        format!("{:.2} GiB", mib / 1024.0)
    } else if mib >= 1.0 {
        format!("{mib:.0} MiB")
    } else {
        format!("{:.0} KiB", bytes as f64 / 1024.0)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::update::Asset;

    fn release(tag: &str) -> Release {
        Release {
            tag: tag.to_string(),
            assets: vec![Asset {
                name: format!("openforce-{tag}-windows-x86_64.zip"),
                url: "http://x/zip".to_string(),
                size: 1,
            }],
        }
    }

    /// SETUP-01-18-4: the Update button installs on one press. A release already offered is
    /// taken at once; every other state asks the feed and takes the release the answer names, so
    /// the press that finds an update also installs it. The start's own check only offers.
    #[test]
    fn one_press_of_the_update_button_installs() {
        assert_eq!(UpdateState::Idle.press(), UpdatePress::CheckThenInstall);
        assert_eq!(
            UpdateState::UpToDate {
                latest: "v0.1.9".to_string()
            }
            .press(),
            UpdatePress::CheckThenInstall
        );
        assert_eq!(
            UpdateState::Failed("offline".to_string()).press(),
            UpdatePress::CheckThenInstall
        );
        assert_eq!(
            UpdateState::Available {
                tag: "v0.2.0".to_string()
            }
            .press(),
            UpdatePress::Install
        );
        let found = Check::Available(release("v0.2.0"));
        let up_to_date = Check::UpToDate {
            latest: "v0.2.0".to_string(),
        };
        assert!(
            a_press_installs(true, &found),
            "the press takes what it found"
        );
        assert!(
            !a_press_installs(false, &found),
            "a start's check only offers"
        );
        assert!(!a_press_installs(true, &up_to_date));
    }
}
